use super::*;
use crate::claude_accounts::live_usage::LiveWindow;
use crate::codex_accounts::view::{LoginBinding, State};
use crate::config::codex_auth::AuthSource;
use crate::providers::codex::live_usage::LoginRecord;
use crate::providers::codex::sources::CredentialId;
use crate::providers::codex::translate::reasoning_signature::ReasoningAccount;
use std::sync::Mutex;
use std::sync::atomic::AtomicUsize;

const LONG_AGO: Duration = Duration::from_secs(40);
const RECENT: Duration = Duration::from_secs(10);

fn settle(live: &mut LiveUsage) {
    let deadline = Instant::now() + crate::test_watchdog::TEST_WATCHDOG;
    loop {
        live.tick(SystemTime::now());
        if live.active_workers() == 0 {
            return;
        }
        assert!(Instant::now() < deadline, "workers did not finish");
        std::thread::yield_now();
    }
}

fn until(live: &mut LiveUsage, ready: impl Fn(&LiveUsage) -> bool) {
    let deadline = Instant::now() + crate::test_watchdog::TEST_WATCHDOG;
    while !ready(live) {
        assert!(Instant::now() < deadline, "state not reached");
        live.poll(SystemTime::now());
        std::thread::yield_now();
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Login {
    First,
    Second,
    Out,
}

struct Claude {
    live: LiveUsage,
    checks: Arc<AtomicUsize>,
    login: Arc<Mutex<Login>>,
    failing: Arc<AtomicBool>,
    held: Arc<(AtomicBool, AtomicBool)>,
    names: Vec<String>,
    identities: BTreeMap<String, String>,
    details: Option<(Login, u64)>,
}

fn account(login: Login) -> Option<LiveAccount> {
    let email = match login {
        Login::First => "a@example.test",
        Login::Second => "b@example.test",
        Login::Out => return None,
    };
    Some(LiveAccount {
        email: email.into(),
        organization: "org".into(),
    })
}

impl Claude {
    fn new() -> Self {
        let checks = Arc::new(AtomicUsize::new(0));
        let login = Arc::new(Mutex::new(Login::First));
        let failing = Arc::new(AtomicBool::new(false));
        let held = Arc::new((AtomicBool::new(false), AtomicBool::new(false)));
        let (count, seen, gate) = (checks.clone(), login.clone(), held.clone());
        let (fails, read_gate) = (failing.clone(), held.clone());
        let live = LiveUsage::new(
            move |_, cancel| {
                count.fetch_add(1, Ordering::SeqCst);
                while gate.0.load(Ordering::SeqCst) && !cancel.load(Ordering::SeqCst) {
                    std::thread::yield_now();
                }
                account(*seen.lock().unwrap()).ok_or(LiveFailure::SignedOut)
            },
            move |_, _, cancel| {
                while read_gate.1.load(Ordering::SeqCst) && !cancel.load(Ordering::SeqCst) {
                    std::thread::yield_now();
                }
                if fails.load(Ordering::SeqCst) {
                    return Err(LiveFailure::TimedOut);
                }
                let now = jiff::Timestamp::now();
                Ok(LiveClaudeUsage {
                    observed: now,
                    five_hour: Some(LiveWindow {
                        used_percent: 5,
                        resets_at: Some(now + jiff::SignedDuration::from_hours(1)),
                    }),
                    seven_day: None,
                })
            },
            |_| Err(LiveChatGptFailure::NotConfigured.into()),
        )
        .with_chat_enabled(false);
        Self {
            live,
            checks,
            login,
            failing,
            held,
            names: vec!["one".into()],
            identities: [("one".into(), "first".into())].into(),
            details: None,
        }
    }

    fn row(&self) -> Row<LiveClaudeUsage, LiveAccount, LiveFailure> {
        self.live.fresh("one", SystemTime::now())
    }

    fn checks(&self) -> usize {
        self.checks.load(Ordering::SeqCst)
    }

    fn enter(&mut self, state: &str) {
        let now = SystemTime::now();
        if state == "never" {
            self.live.open(&[], &Default::default(), now);
            self.live.set_profiles(&self.names, &self.identities);
            return;
        }
        self.held.0.store(state == "waiting", Ordering::SeqCst);
        self.held.1.store(state == "running", Ordering::SeqCst);
        self.failing.store(state == "failed", Ordering::SeqCst);
        if state == "signed out" {
            *self.login.lock().unwrap() = Login::Out;
        }
        self.live.open(&self.names, &self.identities, now);
        match state {
            "waiting" => {
                let checks = self.checks.clone();
                return until(&mut self.live, |_| checks.load(Ordering::SeqCst) == 1);
            }
            "running" => return until(&mut self.live, |live| !live.active_reads.is_empty()),
            _ => settle(&mut self.live),
        }
        self.live.age_asks(if state == "discarded" {
            RECENT
        } else {
            LONG_AGO
        });
        match state {
            "stale" => {
                let profile = self.live.profiles.get_mut("one").unwrap();
                let Some(ResultState::Value(.., observed)) = &mut profile.state else {
                    panic!("no value");
                };
                *observed -= FRESH;
            }
            "discarded" => self.live.discard("one"),
            "kept" => {
                self.live.set_blocked_profile(Some("one"));
                self.press();
            }
            _ => {}
        }
    }

    fn press(&mut self) {
        self.live.refresh_as(
            Trigger::Key,
            &self.names,
            &self.identities,
            SystemTime::now(),
        );
    }

    fn resume(&mut self) {
        self.live
            .resume(None, &self.names, &self.identities, SystemTime::now());
    }

    fn reconcile(&mut self) {
        if let Some((login, sequence)) = self.details {
            self.live
                .reconcile_account("one", account(login).as_ref(), sequence);
        }
    }

    fn run(&mut self) {
        settle(&mut self.live);
        self.reconcile();
        settle(&mut self.live);
    }

    fn apply(&mut self, trigger: &str) {
        let details = match trigger {
            "details out" => Some(Login::Out),
            "details same" => Some(Login::First),
            "details other" => Some(Login::Second),
            _ => None,
        };
        if let Some(login) = details {
            *self.login.lock().unwrap() = login;
            self.details = Some((login, crate::tui::account_details::next_sequence()));
            return self.reconcile();
        }
        match trigger {
            "press" => self.press(),
            "sign-in" => {
                self.live.pause();
                *self.login.lock().unwrap() = Login::First;
                self.live.ask_signed_in("one");
                self.resume();
            }
            "handoff" => {
                self.live.pause();
                self.resume();
            }
            "action" => {
                self.live.stop_profile("one");
                self.live.set_blocked_profile(Some("one"));
                self.live.tick(SystemTime::now());
            }
            "directory" => {
                self.identities.insert("one".into(), "second".into());
                self.live.set_profiles(&self.names, &self.identities);
            }
            "reopen" => {
                self.live.close();
                self.live
                    .open(&self.names, &self.identities, SystemTime::now());
            }
            _ => {}
        }
    }

    fn finish(&mut self) {
        self.live.set_blocked_profile(None);
        self.held.0.store(false, Ordering::SeqCst);
        self.held.1.store(false, Ordering::SeqCst);
        self.run();
    }
}

#[test]
fn every_claude_state_has_one_next_event_for_each_trigger() {
    let triggers = [
        "press",
        "tick",
        "details out",
        "details same",
        "details other",
        "sign-in",
        "handoff",
        "action",
        "directory",
        "reopen",
    ];
    let table = [
        ("never", [1, 1, 1, 1, 1, 1, 1, 1, 1, 1]),
        ("waiting", [0, 0, 0, 0, 0, 1, 1, 1, 1, 1]),
        ("running", [0, 0, 0, 0, 1, 1, 1, 1, 1, 1]),
        ("value", [1, 0, 0, 0, 1, 1, 1, 0, 1, 1]),
        ("stale", [1, 0, 0, 0, 1, 1, 1, 0, 1, 1]),
        ("failed", [1, 0, 0, 0, 1, 1, 1, 0, 1, 1]),
        ("signed out", [1, 0, 0, 1, 1, 1, 1, 0, 1, 1]),
        ("discarded", [1, 0, 0, 0, 1, 1, 0, 0, 0, 1]),
        ("kept", [1, 1, 1, 1, 1, 1, 1, 1, 1, 1]),
    ];
    for (state, calls) in table {
        for (trigger, calls) in triggers.into_iter().zip(calls) {
            let at = format!("{state}, {trigger}");
            let mut claude = Claude::new();
            claude.enter(state);
            let before = claude.checks();
            claude.apply(trigger);
            claude.finish();
            assert_eq!(claude.checks() - before, calls, "calls: {at}");

            let asked = claude.checks();
            claude.run();
            assert_eq!(claude.checks(), asked, "loop: {at}");
            let out = matches!(claude.row(), Row::Failed(LiveFailure::SignedOut));
            assert!(out || trigger != "details out", "reason: {at}");
            let empty = matches!(claude.row(), Row::Unknown);
            claude.live.age_asks(COOLDOWN);
            claude.run();
            assert_eq!(claude.checks() - asked, usize::from(empty), "30s: {at}");
            assert!(
                !matches!(claude.row(), Row::Unknown | Row::Refreshing),
                "no result: {at}"
            );

            let asked = claude.checks();
            claude.live.age_asks(COOLDOWN);
            claude.live.shift_next(PERIOD - Duration::from_secs(5));
            claude.run();
            assert_eq!(claude.checks(), asked, "before 5m: {at}");
            claude.live.shift_next(Duration::from_secs(5));
            claude.run();
            assert_eq!(claude.checks(), asked + 1, "5m: {at}");
        }
    }
}

struct Chat {
    live: LiveUsage,
    calls: Arc<AtomicUsize>,
    answer: Arc<Mutex<Option<LiveChatGptFailure>>>,
    held: Arc<(AtomicBool, AtomicBool)>,
    login: Arc<Mutex<&'static str>>,
}

fn binding(account: &str) -> LoginBinding {
    LoginBinding {
        account: Some(account.into()),
        email: Some("a@x.example".into()),
        ..Default::default()
    }
}

fn credential(account: &str) -> CredentialId {
    CredentialId::new(AuthSource::ChatGpt, account.as_bytes())
}

impl Chat {
    fn new() -> Self {
        let calls = Arc::new(AtomicUsize::new(0));
        let answer = Arc::new(Mutex::new(None));
        let held = Arc::new((AtomicBool::new(false), AtomicBool::new(false)));
        let login = Arc::new(Mutex::new("one"));
        let (count, wanted, gate, sent) =
            (calls.clone(), answer.clone(), held.clone(), login.clone());
        let live = LiveUsage::new(
            |_, _| Err(LiveFailure::NotAvailable),
            |_, _, _| Err(LiveFailure::NotAvailable),
            |_| unreachable!(),
        )
        .with_chat_reader(move |ask, cancel| {
            let name = match ask {
                ChatAsk::InUse => "x".to_owned(),
                ChatAsk::Saved(name) => name,
            };
            let own = name == "row";
            let account = if own {
                *sent.lock().unwrap()
            } else {
                name.as_str()
            };
            let hold = if own { &gate.1 } else { &gate.0 };
            count.fetch_add(usize::from(own), Ordering::SeqCst);
            while hold.load(Ordering::SeqCst) && !*cancel.borrow() {
                std::thread::yield_now();
            }
            let failure = wanted.lock().unwrap().filter(|_| own);
            let unread = failure == Some(LiveChatGptFailure::NotAvailable);
            ChatReply {
                result: match failure {
                    Some(failure) => Err(failure.into()),
                    None => Ok(LiveChatGptUsage {
                        primary: None,
                        secondary: None,
                        observed_at: SystemTime::now(),
                        account_tag: ReasoningAccount::new(Some(account))
                            .tag()
                            .unwrap()
                            .to_owned(),
                    }),
                },
                login: (!unread).then(|| {
                    LoginRecord::new(None, Some(binding(account)), Some(credential(account)))
                }),
            }
        });
        Self {
            live,
            calls,
            answer,
            held,
            login,
        }
    }

    fn login(&self) -> &'static str {
        *self.login.lock().unwrap()
    }

    fn row(&self) -> Row<LiveChatGptUsage, String, LiveChatGptFailure> {
        self.live
            .chat_value(&binding(self.login()), SystemTime::now())
    }

    fn rejected(&self) -> bool {
        self.live.chat_rejected(Some(credential(self.login())))
    }

    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }

    fn targets(&mut self) {
        let target = |name: &str, account: &str, in_use| ChatTarget {
            name: name.into(),
            binding: binding(account),
            credential: Some(credential(account)),
            in_use,
            state: State::SignedIn,
        };
        let row = target("row", self.login(), false);
        let targets = vec![target("x", "x", true), target("y", "y", false), row];
        self.live.set_chat_targets(targets, true);
    }

    fn open(&mut self) {
        self.live.open(&[], &Default::default(), SystemTime::now());
    }

    fn enter(&mut self, state: &str) {
        *self.answer.lock().unwrap() = match state {
            "failed" => Some(LiveChatGptFailure::TimedOut),
            "rejected" => Some(LiveChatGptFailure::LoginRejected),
            _ => None,
        };
        if state == "never" {
            self.live.set_chat_targets(Vec::new(), true);
            self.open();
            return self.targets();
        }
        self.targets();
        self.held.1.store(state == "running", Ordering::SeqCst);
        self.open();
        if state == "running" {
            let calls = self.calls.clone();
            return until(&mut self.live, |_| calls.load(Ordering::SeqCst) == 1);
        }
        settle(&mut self.live);
        self.live.age_asks(if state == "discarded" {
            RECENT
        } else {
            LONG_AGO
        });
        match state {
            "waiting" => {
                self.held.0.store(true, Ordering::SeqCst);
                self.press(false);
            }
            "unread" => {
                *self.answer.lock().unwrap() = Some(LiveChatGptFailure::NotAvailable);
                self.press(false);
                settle(&mut self.live);
                self.live.age_asks(LONG_AGO);
            }
            "stale" => self.live.chats.age_value(&binding("one"), FRESH),
            "discarded" => self.live.forget_chat_login(&binding("one")),
            _ => {}
        }
    }

    fn press(&mut self, focused: bool) {
        let login = binding(self.login());
        self.live
            .ask_chat_from(Trigger::Key, focused.then_some(&login));
    }

    fn resume(&mut self) {
        self.live
            .resume(None, &[], &Default::default(), SystemTime::now());
    }

    fn apply(&mut self, trigger: &str) {
        match trigger {
            "press" => self.press(false),
            "focus press" => self.press(true),
            "sign-in" | "failed sign-in" => {
                self.live.pause();
                self.live.forget_chat_login(&binding(self.login()));
                self.targets();
                if trigger == "sign-in" {
                    *self.answer.lock().unwrap() = None;
                    self.live.ask_signed_in_chat("row");
                }
                self.resume();
            }
            "handoff" => {
                self.live.pause();
                self.resume();
            }
            "roster" => {
                *self.login.lock().unwrap() = "two";
                *self.answer.lock().unwrap() = None;
                self.targets();
            }
            "reopen" => {
                self.live.close();
                self.open();
            }
            _ => {}
        }
    }

    fn finish(&mut self) {
        self.held.0.store(false, Ordering::SeqCst);
        self.held.1.store(false, Ordering::SeqCst);
        settle(&mut self.live);
    }
}

#[test]
fn every_chatgpt_state_has_one_next_event_for_each_trigger() {
    let triggers = [
        "press",
        "focus press",
        "tick",
        "sign-in",
        "failed sign-in",
        "handoff",
        "roster",
        "reopen",
    ];
    let table = [
        ("never", [1, 1, 1, 1, 1, 1, 1, 1]),
        ("waiting", [1, 1, 1, 1, 1, 1, 1, 1]),
        ("running", [0, 0, 0, 1, 1, 1, 1, 1]),
        ("value", [1, 1, 0, 1, 1, 1, 1, 1]),
        ("stale", [1, 1, 0, 1, 1, 1, 1, 1]),
        ("failed", [1, 1, 0, 1, 1, 1, 1, 1]),
        ("unread", [1, 1, 1, 1, 1, 1, 1, 1]),
        ("rejected", [1, 1, 0, 1, 1, 0, 1, 0]),
        ("discarded", [1, 1, 0, 1, 0, 0, 1, 1]),
    ];
    for (state, calls) in table {
        for (trigger, calls) in triggers.into_iter().zip(calls) {
            let at = format!("{state}, {trigger}");
            let mut chat = Chat::new();
            chat.enter(state);
            let before = chat.calls();
            chat.apply(trigger);
            chat.finish();
            assert_eq!(chat.calls() - before, calls, "calls: {at}");

            let asked = chat.calls();
            settle(&mut chat.live);
            assert_eq!(chat.calls(), asked, "loop: {at}");
            if chat.rejected() {
                chat.live.age_asks(PERIOD);
                chat.live.shift_next(PERIOD);
                settle(&mut chat.live);
                assert_eq!(chat.calls(), asked, "rejected: {at}");
                *chat.answer.lock().unwrap() = None;
                chat.press(true);
                settle(&mut chat.live);
                assert!(!chat.rejected(), "way out: {at}");
                continue;
            }
            let unread = matches!(chat.row(), Row::Failed(LiveChatGptFailure::NotAvailable));
            let empty = unread || matches!(chat.row(), Row::Unknown);
            chat.live.age_asks(COOLDOWN);
            settle(&mut chat.live);
            assert_eq!(chat.calls() - asked, usize::from(empty), "30s: {at}");
            assert!(
                !matches!(chat.row(), Row::Unknown | Row::Refreshing),
                "no result: {at}"
            );
            if unread {
                continue;
            }

            let asked = chat.calls();
            chat.live.age_asks(COOLDOWN);
            chat.live.shift_next(PERIOD - Duration::from_secs(5));
            settle(&mut chat.live);
            assert_eq!(chat.calls(), asked, "before 5m: {at}");
            chat.live.shift_next(Duration::from_secs(5));
            settle(&mut chat.live);
            assert_eq!(chat.calls(), asked + 1, "5m: {at}");
        }
    }
}
