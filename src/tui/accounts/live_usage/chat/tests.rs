use super::super::{CardRow, LiveUsage, Row};
use super::ChatReply;
use crate::claude_accounts::live_usage::LiveFailure;
use crate::codex_accounts::view::LoginBinding;
use crate::providers::codex::live_usage::{LiveChatGptUsage, LiveChatGptWindow};
use crate::providers::codex::translate::reasoning_signature::ReasoningAccount;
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
        ChatReply {
            result: Ok(value(account)),
            sent: sent.clone(),
            rejected: None,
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
        let deadline = Instant::now() + Duration::from_secs(30);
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
