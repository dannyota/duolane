use super::super::{CardRow, LiveUsage, Row};
use super::{ChatReply, ChatTarget};
use crate::claude_accounts::live_usage::LiveFailure;
use crate::codex_accounts::view::{LoginBinding, State};
use crate::config::codex_auth::AuthSource;
use crate::providers::codex::live_usage::{
    LiveChatGptFailure, LiveChatGptUsage, LiveChatGptWindow, LoginRecord,
};
use crate::providers::codex::sources::CredentialId;
use crate::providers::codex::translate::reasoning_signature::ReasoningAccount;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

fn binding(account: &str, email: &str) -> LoginBinding {
    LoginBinding {
        account: Some(account.into()),
        email: Some(email.into()),
        ..Default::default()
    }
}

fn value(account: &str) -> LiveChatGptUsage {
    let now = SystemTime::now();
    LiveChatGptUsage {
        primary: Some(LiveChatGptWindow {
            used_percent: Some(1.0),
            window_seconds: 18_000,
            reset_at: now.duration_since(UNIX_EPOCH).unwrap().as_secs() + 600,
        }),
        secondary: None,
        observed_at: now,
        account_tag: ReasoningAccount::new(Some(account)).tag().unwrap().into(),
    }
}

struct Chat {
    live: LiveUsage,
    release: mpsc::Sender<()>,
}

fn chat(account: &'static str, sent: Option<LoginBinding>) -> Chat {
    let (release, wait) = mpsc::channel::<()>();
    let wait = Arc::new(Mutex::new(wait));
    let live = LiveUsage::new(
        |_, _| Err(LiveFailure::NotAvailable),
        |_, _, _| Err(LiveFailure::NotAvailable),
        |_| unreachable!(),
    )
    .with_chat_reader(move |_, _| {
        let _ = wait.lock().unwrap().recv();
        let login = sent
            .clone()
            .unwrap_or_else(|| binding(account, "a@x.example"));
        ChatReply {
            result: Ok(value(account)),
            login: Some(LoginRecord::new(None, Some(login), None)),
        }
    });
    Chat { live, release }
}

impl Chat {
    fn open(&mut self) {
        self.live.open(&[], &Default::default(), SystemTime::now());
    }

    fn answer(&mut self) {
        self.release.send(()).unwrap();
        let deadline = Instant::now() + crate::test_watchdog::TEST_WATCHDOG;
        while self.live.chats.busy() > 0 {
            assert!(Instant::now() < deadline, "no reply");
            self.live.poll(SystemTime::now());
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn fresh(&self) -> bool {
        matches!(
            self.live.chatgpt_fresh(None, SystemTime::now()),
            Row::Fresh(..)
        )
    }
}

#[test]
fn value_needs_the_account_tag_of_its_binding() {
    for (account, shown) in [("one", true), ("two", false)] {
        let mut chat = chat(account, None);
        chat.live
            .set_chat_login(Some(binding("one", "a@x.example")));
        chat.open();
        chat.answer();
        assert!(chat.fresh() == shown, "{shown}");
    }
}

#[test]
fn previous_value_of_another_binding_stays_off_the_card() {
    let mut chat = chat("one", None);
    chat.live
        .set_chat_login(Some(binding("one", "a@x.example")));
    chat.open();
    chat.answer();
    chat.live
        .set_chat_login(Some(binding("one", "b@x.example")));
    chat.live.expire_chat_timers();
    chat.live.refresh_chat(SystemTime::now());

    assert!(matches!(
        chat.live.card_chatgpt(None, SystemTime::now()),
        CardRow::Refreshing
    ));
    chat.answer();
}

#[test]
fn refreshing_state_needs_the_binding() {
    let mut chat = chat("one", None);
    chat.live
        .set_chat_login(Some(binding("one", "a@x.example")));
    chat.open();
    let now = SystemTime::now();
    assert!(matches!(
        chat.live.chatgpt_fresh(None, now),
        Row::Refreshing
    ));

    chat.live
        .set_chat_login(Some(binding("one", "b@x.example")));

    assert!(matches!(chat.live.chatgpt_fresh(None, now), Row::Unknown));
    assert!(matches!(
        chat.live.card_chatgpt(None, now),
        CardRow::Unknown
    ));
    chat.release.send(()).unwrap();
    chat.answer();
}

#[test]
fn stored_binding_is_the_one_sent() {
    let sent = binding("one", "b@x.example");
    let mut chat = chat("one", Some(sent.clone()));
    chat.live
        .set_chat_login(Some(binding("one", "a@x.example")));
    chat.open();
    chat.answer();
    assert!(!chat.fresh());

    chat.live.set_chat_login(Some(sent));

    assert!(chat.fresh());
}

fn target(credential: Option<&[u8]>, state: State) -> ChatTarget {
    ChatTarget {
        name: "work".into(),
        binding: binding("one", "a@x.example"),
        credential: credential.map(|bytes| CredentialId::new(AuthSource::ChatGpt, bytes)),
        in_use: true,
        state,
    }
}

fn refused() -> Chat {
    let (release, wait) = mpsc::channel::<()>();
    let wait = Arc::new(Mutex::new(wait));
    let live = LiveUsage::new(
        |_, _| Err(LiveFailure::NotAvailable),
        |_, _, _| Err(LiveFailure::NotAvailable),
        |_| unreachable!(),
    )
    .with_chat_reader(move |_, _| {
        let _ = wait.lock().unwrap().recv();
        ChatReply {
            result: Err(LiveChatGptFailure::LoginRejected.into()),
            login: Some(LoginRecord::new(
                None,
                None,
                Some(CredentialId::new(AuthSource::ChatGpt, b"toy-first")),
            )),
        }
    });
    Chat { live, release }
}

fn marked(chat: &Chat, credential: &[u8]) -> bool {
    let credential = CredentialId::new(AuthSource::ChatGpt, credential);
    chat.live.chat_rejected(Some(credential))
}

#[test]
fn without_targets_a_rejected_login_waits_for_the_period() {
    let mut chat = refused();
    chat.open();
    chat.answer();
    chat.live.expire_chat_floors();
    chat.live.poll(SystemTime::now());

    assert!(chat.live.chats.busy() == 0);
    assert!(matches!(
        chat.live.chatgpt_fresh(None, SystemTime::now()),
        Row::Failed(LiveChatGptFailure::LoginRejected)
    ));
}

#[test]
fn mark_is_dropped_when_the_row_shows_another_credential() {
    let mut chat = refused();
    chat.live
        .set_chat_targets(vec![target(Some(b"toy-first"), State::SignedIn)], true);
    chat.open();
    chat.answer();
    assert!(marked(&chat, b"toy-first"));

    chat.live
        .set_chat_targets(vec![target(None, State::Unsafe)], true);
    assert!(marked(&chat, b"toy-first"));

    chat.live
        .set_chat_targets(vec![target(Some(b"toy-second"), State::SignedIn)], true);
    assert!(!marked(&chat, b"toy-first"));
}

#[test]
fn entries_without_a_row_are_dropped() {
    let mut chat = refused();
    chat.live
        .set_chat_targets(vec![target(Some(b"toy-first"), State::SignedIn)], true);
    chat.open();

    chat.live.set_chat_targets(Vec::new(), true);
    assert!(chat.live.chats.slots.len() == 1);
    chat.answer();
    assert!(chat.live.chats.slots.len() == 1 && marked(&chat, b"toy-first"));

    chat.live.expire_chat_floors();
    chat.live.set_chat_targets(Vec::new(), true);
    assert!(chat.live.chats.slots.is_empty());
    assert!(chat.live.chats.clocks.is_empty());
    assert!(chat.live.chats.rejected.is_empty());
}

#[test]
fn row_added_again_is_asked_after_its_floor() {
    let mut chat = chat("one", None);
    let row = || vec![target(None, State::SignedIn)];
    chat.live.set_chat_targets(row(), true);
    chat.open();
    chat.answer();

    chat.live.set_chat_targets(Vec::new(), true);
    chat.live.set_chat_targets(row(), true);
    chat.live.expire_chat_floors();
    chat.live.poll(SystemTime::now());

    assert!(chat.live.chats.busy() == 1);
    chat.answer();
}

fn pump(live: &mut LiveUsage) {
    for _ in 0..100 {
        live.poll(SystemTime::now());
        std::thread::sleep(Duration::from_millis(2));
    }
    let deadline = Instant::now() + crate::test_watchdog::TEST_WATCHDOG;
    while live.chats.busy() > 0 && Instant::now() < deadline {
        live.poll(SystemTime::now());
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn unread_login_shows_why_and_waits_for_the_floor() {
    let calls = Arc::new(AtomicUsize::new(0));
    let seen = calls.clone();
    let mut live = LiveUsage::new(
        |_, _| Err(LiveFailure::NotAvailable),
        |_, _, _| Err(LiveFailure::NotAvailable),
        |_| unreachable!(),
    )
    .with_chat_reader(move |_, _| {
        seen.fetch_add(1, Ordering::SeqCst);
        ChatReply {
            result: Err(LiveChatGptFailure::NotAvailable.into()),
            login: None,
        }
    });
    live.set_chat_targets(vec![target(None, State::SignedIn)], true);
    live.open(&[], &Default::default(), SystemTime::now());
    pump(&mut live);
    assert!(calls.load(Ordering::SeqCst) == 1);
    let row = binding("one", "a@x.example");
    assert!(matches!(
        live.chat_value(&row, SystemTime::now()),
        Row::Failed(LiveChatGptFailure::NotAvailable)
    ));

    live.expire_chat_floors();
    pump(&mut live);
    assert!(calls.load(Ordering::SeqCst) == 2);
}
