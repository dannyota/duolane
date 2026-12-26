use super::*;
use crate::claude_accounts::live_usage::LiveWindow;
use crate::codex_accounts::view::{LoginBinding, State};
use crate::providers::codex::live_usage::LoginRecord;
use crate::providers::codex::translate::reasoning_signature::ReasoningAccount;
use std::sync::Mutex;
use std::sync::atomic::AtomicUsize;

const PAST_JOIN: Duration = Duration::from_secs(6);

fn claude_usage(used_percent: usize) -> LiveClaudeUsage {
    let now = jiff::Timestamp::now();
    LiveClaudeUsage {
        observed: now,
        five_hour: Some(LiveWindow {
            used_percent: used_percent as u8,
            resets_at: Some(now + jiff::SignedDuration::from_hours(1)),
        }),
        seven_day: None,
    }
}

fn account() -> LiveAccount {
    LiveAccount {
        email: "a@example.test".into(),
        organization: "org".into(),
    }
}

fn ids(names: &[&str]) -> (Vec<String>, BTreeMap<String, String>) {
    (
        names.iter().map(|name| (*name).into()).collect(),
        names
            .iter()
            .map(|name| ((*name).into(), format!("id-{name}")))
            .collect(),
    )
}

fn settle(live: &mut LiveUsage) {
    let deadline = Instant::now() + crate::test_watchdog::TEST_WATCHDOG;
    loop {
        live.poll(SystemTime::now());
        if live.active_workers() == 0 {
            return;
        }
        assert!(Instant::now() < deadline, "workers did not finish");
        std::thread::yield_now();
    }
}

fn shown(live: &LiveUsage, name: &str) -> Option<u8> {
    match live.fresh(name, SystemTime::now()) {
        Row::Fresh(value, ..) => value.five_hour.map(|window| window.used_percent),
        _ => None,
    }
}

struct Claude {
    live: LiveUsage,
    reads: Arc<AtomicUsize>,
    open: Arc<AtomicBool>,
    names: Vec<String>,
    identities: BTreeMap<String, String>,
}

impl Claude {
    fn new(names: &[&str], failure: Option<LiveFailure>) -> Self {
        let reads = Arc::new(AtomicUsize::new(0));
        let open = Arc::new(AtomicBool::new(true));
        let (count, gate) = (reads.clone(), open.clone());
        let live = LiveUsage::new(
            |_, _| Ok(account()),
            move |_, _, cancel| {
                let call = count.fetch_add(1, Ordering::SeqCst) + 1;
                while !gate.load(Ordering::SeqCst) && !cancel.load(Ordering::SeqCst) {
                    std::thread::yield_now();
                }
                failure.map_or_else(|| Ok(claude_usage(call)), Err)
            },
            |_| Err(LiveChatGptFailure::NotConfigured.into()),
        )
        .with_chat_enabled(false);
        let (names, identities) = ids(names);
        Self {
            live,
            reads,
            open,
            names,
            identities,
        }
    }

    fn open(&mut self) {
        self.live
            .open(&self.names, &self.identities, SystemTime::now());
    }

    fn ask(&mut self, trigger: Trigger) {
        self.live
            .refresh_as(trigger, &self.names, &self.identities, SystemTime::now());
    }

    fn reads(&self) -> usize {
        self.reads.load(Ordering::SeqCst)
    }

    fn wait_reads(&mut self, reads: usize) {
        let deadline = Instant::now() + crate::test_watchdog::TEST_WATCHDOG;
        while self.reads() < reads {
            assert!(Instant::now() < deadline, "no read");
            self.live.poll(SystemTime::now());
            std::thread::yield_now();
        }
    }
}

#[test]
fn a_claude_request_after_five_seconds_shows_a_new_number() {
    let mut claude = Claude::new(&["one"], None);
    claude.open();
    settle(&mut claude.live);
    claude.live.age_asks(PAST_JOIN);
    claude.ask(Trigger::User);
    settle(&mut claude.live);
    assert_eq!(claude.reads(), 2);
    assert_eq!(shown(&claude.live, "one"), Some(2));
}

#[test]
fn a_claude_request_joins_a_recent_or_running_attempt() {
    let mut claude = Claude::new(&["one"], None);
    claude.open.store(false, Ordering::SeqCst);
    claude.open();
    claude.wait_reads(1);
    claude.live.age_asks(PAST_JOIN);
    claude.ask(Trigger::User);
    claude.open.store(true, Ordering::SeqCst);
    settle(&mut claude.live);
    assert_eq!(claude.reads(), 1);
    assert_eq!(shown(&claude.live, "one"), Some(1));

    claude.ask(Trigger::User);
    settle(&mut claude.live);
    assert_eq!(claude.reads(), 1);
    assert_eq!(shown(&claude.live, "one"), Some(1));
}

#[test]
fn an_automatic_claude_refresh_keeps_the_thirty_second_limit() {
    let mut claude = Claude::new(&["one"], None);
    claude.open();
    settle(&mut claude.live);
    claude.live.age_asks(PAST_JOIN);
    claude.ask(Trigger::Auto);
    settle(&mut claude.live);
    assert_eq!(claude.reads(), 1);
}

#[test]
fn claude_profiles_on_one_account_share_one_call_for_each_request() {
    let mut claude = Claude::new(&["one", "two"], None);
    claude.open();
    settle(&mut claude.live);
    assert_eq!(claude.reads(), 1);

    claude.live.age_asks(PAST_JOIN);
    claude.ask(Trigger::User);
    settle(&mut claude.live);
    assert_eq!(claude.reads(), 2);
    assert_eq!(shown(&claude.live, "one"), Some(2));
    assert_eq!(shown(&claude.live, "two"), Some(2));
}

#[test]
fn a_profile_not_asked_before_shows_the_recent_attempt() {
    let mut claude = Claude::new(&["one", "two"], None);
    claude.open();
    settle(&mut claude.live);
    claude.live.age_asks(PAST_JOIN);
    let identities = claude.identities.clone();
    claude
        .live
        .refresh_profiles(&["one".into()], &identities, Trigger::User);
    settle(&mut claude.live);
    claude.ask(Trigger::User);
    settle(&mut claude.live);
    assert_eq!(claude.reads(), 2);
    assert_eq!(shown(&claude.live, "two"), Some(2));
}

#[test]
fn a_request_behind_a_slow_profile_check_still_shares_its_call() {
    let reads = Arc::new(AtomicUsize::new(0));
    let slow = Arc::new(AtomicBool::new(false));
    let (count, gate) = (reads.clone(), slow.clone());
    let mut live = LiveUsage::new(
        move |name, cancel| {
            while name == "two" && !gate.load(Ordering::SeqCst) && !cancel.load(Ordering::SeqCst) {
                std::thread::yield_now();
            }
            Ok(account())
        },
        move |_, _, _| Ok(claude_usage(count.fetch_add(1, Ordering::SeqCst) + 1)),
        |_| Err(LiveChatGptFailure::NotConfigured.into()),
    )
    .with_chat_enabled(false);
    let (names, identities) = ids(&["one", "two"]);
    live.open(&names, &identities, SystemTime::now());
    let deadline = Instant::now() + crate::test_watchdog::TEST_WATCHDOG;
    while shown(&live, "one").is_none() {
        assert!(Instant::now() < deadline, "no value");
        live.poll(SystemTime::now());
        std::thread::yield_now();
    }
    live.age_asks(PAST_JOIN);
    slow.store(true, Ordering::SeqCst);
    settle(&mut live);
    assert_eq!(reads.load(Ordering::SeqCst), 1);
    assert_eq!(shown(&live, "two"), Some(1));
}

#[test]
fn a_request_during_a_running_call_covers_a_profile_still_being_checked() {
    let reads = Arc::new(AtomicUsize::new(0));
    let answer = Arc::new(AtomicBool::new(false));
    let slow = Arc::new(AtomicBool::new(false));
    let (count, gate, checked) = (reads.clone(), answer.clone(), slow.clone());
    let mut live = LiveUsage::new(
        move |name, cancel| {
            while name == "two" && !checked.load(Ordering::SeqCst) && !cancel.load(Ordering::SeqCst)
            {
                std::thread::yield_now();
            }
            Ok(account())
        },
        move |_, _, cancel| {
            let call = count.fetch_add(1, Ordering::SeqCst) + 1;
            while !gate.load(Ordering::SeqCst) && !cancel.load(Ordering::SeqCst) {
                std::thread::yield_now();
            }
            Ok(claude_usage(call))
        },
        |_| Err(LiveChatGptFailure::NotConfigured.into()),
    )
    .with_chat_enabled(false);
    let (names, identities) = ids(&["one", "two"]);
    live.open(&names, &identities, SystemTime::now());
    let deadline = Instant::now() + crate::test_watchdog::TEST_WATCHDOG;
    while reads.load(Ordering::SeqCst) == 0 {
        assert!(Instant::now() < deadline, "no read");
        live.poll(SystemTime::now());
        std::thread::yield_now();
    }
    live.refresh_as(Trigger::User, &names, &identities, SystemTime::now());
    answer.store(true, Ordering::SeqCst);
    while shown(&live, "one").is_none() {
        assert!(Instant::now() < deadline, "no value");
        live.poll(SystemTime::now());
        std::thread::yield_now();
    }
    live.age_asks(PAST_JOIN);
    slow.store(true, Ordering::SeqCst);
    settle(&mut live);
    assert_eq!(reads.load(Ordering::SeqCst), 1);
    assert_eq!(shown(&live, "two"), Some(1));
}

#[test]
fn a_request_while_an_old_result_is_checked_again_makes_a_new_call() {
    let reads = Arc::new(AtomicUsize::new(0));
    let checks = Arc::new(AtomicUsize::new(0));
    let release = Arc::new(AtomicBool::new(false));
    let (count, seen, gate) = (reads.clone(), checks.clone(), release.clone());
    let led = reads.clone();
    let mut live = LiveUsage::new(
        move |name, cancel| {
            if name == "two" {
                let check = seen.fetch_add(1, Ordering::SeqCst);
                while !cancel.load(Ordering::SeqCst)
                    && ((check == 0 && led.load(Ordering::SeqCst) == 0)
                        || (check == 1 && !gate.load(Ordering::SeqCst)))
                {
                    std::thread::yield_now();
                }
            }
            Ok(account())
        },
        move |_, _, _| Ok(claude_usage(count.fetch_add(1, Ordering::SeqCst) + 1)),
        |_| Err(LiveChatGptFailure::NotConfigured.into()),
    )
    .with_chat_enabled(false);
    let (names, identities) = ids(&["one", "two"]);
    live.open(&names, &identities, SystemTime::now());
    let deadline = Instant::now() + crate::test_watchdog::TEST_WATCHDOG;
    while checks.load(Ordering::SeqCst) < 2 || shown(&live, "one").is_none() {
        assert!(Instant::now() < deadline, "no second check");
        live.poll(SystemTime::now());
        std::thread::yield_now();
    }
    live.age_asks(PAST_JOIN);
    live.refresh_as(Trigger::User, &names, &identities, SystemTime::now());
    release.store(true, Ordering::SeqCst);
    settle(&mut live);
    assert_eq!(reads.load(Ordering::SeqCst), 2);
    assert_eq!(shown(&live, "two"), Some(2));
}

#[test]
fn a_failed_or_signed_out_claude_source_is_asked_again_by_a_request() {
    let mut claude = Claude::new(&["one"], Some(LiveFailure::TimedOut));
    claude.open();
    settle(&mut claude.live);
    claude.live.age_asks(PAST_JOIN);
    claude.ask(Trigger::User);
    settle(&mut claude.live);
    assert_eq!(claude.reads(), 2);

    let checks = Arc::new(AtomicUsize::new(0));
    let count = checks.clone();
    let mut live = LiveUsage::new(
        move |_, _| {
            count.fetch_add(1, Ordering::SeqCst);
            Err(LiveFailure::SignedOut)
        },
        |_, _, _| Err(LiveFailure::NotAvailable),
        |_| Err(LiveChatGptFailure::NotConfigured.into()),
    )
    .with_chat_enabled(false);
    let (names, identities) = ids(&["one"]);
    live.open(&names, &identities, SystemTime::now());
    settle(&mut live);
    live.refresh_as(Trigger::User, &names, &identities, SystemTime::now());
    settle(&mut live);
    assert_eq!(checks.load(Ordering::SeqCst), 1);
    live.age_asks(PAST_JOIN);
    live.refresh_as(Trigger::Auto, &names, &identities, SystemTime::now());
    settle(&mut live);
    assert_eq!(checks.load(Ordering::SeqCst), 1);
    live.refresh_as(Trigger::User, &names, &identities, SystemTime::now());
    settle(&mut live);
    assert_eq!(checks.load(Ordering::SeqCst), 2);
}

fn tag() -> String {
    ReasoningAccount::new(Some("one")).tag().unwrap().to_owned()
}

struct Chat {
    live: LiveUsage,
    calls: Arc<AtomicUsize>,
    open: Arc<AtomicBool>,
}

fn binding(home: &str) -> LoginBinding {
    LoginBinding {
        subject: Some(home.into()),
        account: Some("one".into()),
        email: Some("a@x.example".into()),
        ..Default::default()
    }
}

impl Chat {
    fn new(failing: bool) -> Self {
        let calls = Arc::new(AtomicUsize::new(0));
        let open = Arc::new(AtomicBool::new(true));
        let (count, gate) = (calls.clone(), open.clone());
        let asked = Arc::new(Mutex::new(()));
        let mut live = LiveUsage::new(
            |_, _| Err(LiveFailure::NotAvailable),
            |_, _, _| Err(LiveFailure::NotAvailable),
            |_| unreachable!(),
        )
        .with_chat_reader(move |_, cancel| {
            let _one = asked.lock().unwrap();
            let call = count.fetch_add(1, Ordering::SeqCst) + 1;
            while !gate.load(Ordering::SeqCst) && !*cancel.borrow() {
                std::thread::yield_now();
            }
            ChatReply {
                result: if failing {
                    Err(LiveChatGptFailure::TimedOut.into())
                } else {
                    Ok(LiveChatGptUsage {
                        primary: None,
                        secondary: None,
                        observed_at: SystemTime::UNIX_EPOCH + Duration::from_secs(call as u64),
                        account_tag: tag(),
                    })
                },
                login: Some(LoginRecord::new(None, Some(binding("a")), None)),
            }
        });
        live.set_chat_targets(
            [("work", "a", true), ("alias", "b", false)]
                .map(|(name, home, in_use)| ChatTarget {
                    name: name.into(),
                    binding: binding(home),
                    credential: None,
                    in_use,
                    state: State::SignedIn,
                })
                .into(),
            true,
        );
        Self { live, calls, open }
    }

    fn open(&mut self) {
        self.live.open(&[], &Default::default(), SystemTime::now());
    }

    fn ask(&mut self, trigger: Trigger) {
        self.live
            .refresh_as(trigger, &[], &Default::default(), SystemTime::now());
    }

    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }

    fn number(&self, home: &str) -> Option<u64> {
        match self.live.chat_value(&binding(home), SystemTime::UNIX_EPOCH) {
            Row::Fresh(value, ..) => Some(
                value
                    .observed_at
                    .duration_since(SystemTime::UNIX_EPOCH)
                    .unwrap()
                    .as_secs(),
            ),
            _ => None,
        }
    }
}

#[test]
fn a_chatgpt_request_after_five_seconds_shows_a_new_number() {
    for trigger in [Trigger::User, Trigger::Key] {
        let mut chat = Chat::new(false);
        chat.open();
        settle(&mut chat.live);
        chat.live.age_asks(PAST_JOIN);
        chat.ask(trigger);
        settle(&mut chat.live);
        assert_eq!(chat.calls(), 2);
        assert_eq!(chat.number("a"), Some(2));
    }
}

#[test]
fn a_click_on_the_chatgpt_pane_after_five_seconds_asks_again() {
    let mut chat = Chat::new(false);
    chat.open();
    settle(&mut chat.live);
    chat.live.age_asks(PAST_JOIN);
    chat.live.refresh_chat(SystemTime::now());
    settle(&mut chat.live);
    assert_eq!(chat.calls(), 2);
}

#[test]
fn opening_usage_again_after_five_seconds_asks_chatgpt() {
    let mut chat = Chat::new(false);
    chat.open();
    settle(&mut chat.live);
    chat.live.close();
    chat.live.age_asks(PAST_JOIN);
    chat.open();
    settle(&mut chat.live);
    assert_eq!(chat.calls(), 2);
}

#[test]
fn a_chatgpt_request_joins_a_recent_or_running_attempt() {
    let mut chat = Chat::new(false);
    chat.open.store(false, Ordering::SeqCst);
    chat.open();
    chat.live.age_asks(PAST_JOIN);
    chat.ask(Trigger::Key);
    chat.open.store(true, Ordering::SeqCst);
    settle(&mut chat.live);
    chat.live.age_asks(COOLDOWN);
    settle(&mut chat.live);
    assert_eq!(chat.calls(), 1);

    let mut chat = Chat::new(false);
    chat.open();
    settle(&mut chat.live);
    chat.ask(Trigger::User);
    chat.ask(Trigger::Key);
    settle(&mut chat.live);
    chat.live.age_asks(COOLDOWN);
    chat.live.poll(SystemTime::now());
    settle(&mut chat.live);
    assert_eq!(chat.calls(), 1);
}

#[test]
fn an_automatic_chatgpt_refresh_keeps_the_thirty_second_limit() {
    let mut chat = Chat::new(false);
    chat.open();
    settle(&mut chat.live);
    chat.live.age_asks(PAST_JOIN);
    chat.ask(Trigger::Auto);
    settle(&mut chat.live);
    assert_eq!(chat.calls(), 1);
}

#[test]
fn chatgpt_rows_on_one_account_share_one_call_for_each_request() {
    let mut chat = Chat::new(false);
    chat.open();
    settle(&mut chat.live);
    assert_eq!(chat.calls(), 1);
    assert_eq!(chat.number("b"), Some(1));
    chat.live.age_asks(PAST_JOIN);
    chat.ask(Trigger::User);
    settle(&mut chat.live);
    assert_eq!(chat.calls(), 2);
    assert_eq!(chat.number("a"), Some(2));
    assert_eq!(chat.number("b"), Some(2));
}

#[test]
fn a_failed_chatgpt_source_is_asked_again_by_a_request() {
    let mut chat = Chat::new(true);
    chat.open();
    settle(&mut chat.live);
    chat.live.age_asks(PAST_JOIN);
    chat.ask(Trigger::User);
    settle(&mut chat.live);
    assert_eq!(chat.calls(), 2);
}
