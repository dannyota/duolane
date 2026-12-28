use super::*;
use std::sync::Mutex;
use std::sync::atomic::AtomicUsize;

const PAST_JOIN: Duration = Duration::from_secs(6);

#[derive(Clone)]
struct Call {
    name: String,
    holders: Vec<String>,
    permitted: bool,
}

struct Shared {
    email: Mutex<String>,
    outcomes: Mutex<VecDeque<LiveFailure>>,
    calls: Mutex<Vec<Call>>,
    held: Mutex<std::collections::BTreeSet<String>>,
    entered: AtomicUsize,
    decided: AtomicUsize,
    may_decide: AtomicUsize,
    may_finish: AtomicUsize,
}

struct Rig {
    live: LiveUsage,
    shared: Arc<Shared>,
    names: Vec<String>,
    identities: BTreeMap<String, String>,
}

fn account(email: &str) -> LiveAccount {
    LiveAccount {
        email: email.into(),
        organization: "org".into(),
    }
}

fn hold(limit: &AtomicUsize, call: usize, cancel: &AtomicBool) {
    while limit.load(Ordering::SeqCst) < call && !cancel.load(Ordering::SeqCst) {
        std::thread::yield_now();
    }
}

impl Rig {
    fn new(names: &[&str]) -> Self {
        let shared = Arc::new(Shared {
            email: Mutex::new("a@example.test".into()),
            outcomes: Mutex::default(),
            calls: Mutex::default(),
            held: Mutex::default(),
            entered: AtomicUsize::new(0),
            decided: AtomicUsize::new(0),
            may_decide: AtomicUsize::new(usize::MAX),
            may_finish: AtomicUsize::new(usize::MAX),
        });
        let (checked, read) = (shared.clone(), shared.clone());
        let live = LiveUsage::new_with_start(
            move |name, cancel| {
                while checked.held.lock().unwrap().contains(name) && !cancel.load(Ordering::SeqCst)
                {
                    std::thread::yield_now();
                }
                if name == "card" {
                    return Ok(account("card@example.test"));
                }
                Ok(account(&checked.email.lock().unwrap()))
            },
            move |name, _, cancel, started, permission, holders| {
                let call = read.entered.fetch_add(1, Ordering::SeqCst) + 1;
                hold(&read.may_decide, call, cancel);
                if cancel.load(Ordering::SeqCst) {
                    return Err(LiveFailure::NotAvailable);
                }
                let mut holders = holders.to_vec();
                holders.sort();
                read.calls.lock().unwrap().push(Call {
                    name: name.to_owned(),
                    holders,
                    permitted: permission.decide(),
                });
                started();
                read.decided.fetch_add(1, Ordering::SeqCst);
                hold(&read.may_finish, call, cancel);
                Err(read
                    .outcomes
                    .lock()
                    .unwrap()
                    .pop_front()
                    .unwrap_or(LiveFailure::CheckThrottled(None)))
            },
            |_| Err(LiveChatGptFailure::NotConfigured.into()),
        )
        .with_chat_enabled(false);
        let names: Vec<String> = names.iter().map(|name| (*name).into()).collect();
        let identities = names
            .iter()
            .map(|name: &String| (name.clone(), format!("id-{name}")))
            .collect();
        Self {
            live,
            shared,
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

    fn until(&mut self, done: impl Fn(&LiveUsage, &Shared) -> bool) {
        let deadline = Instant::now() + crate::test_watchdog::TEST_WATCHDOG;
        loop {
            self.live.poll(SystemTime::now());
            if done(&self.live, &self.shared) {
                return;
            }
            assert!(Instant::now() < deadline, "the scheduler did not get there");
            std::thread::yield_now();
        }
    }

    fn settle(&mut self) {
        self.until(|live, _| live.active_workers() == 0);
    }

    fn permitted(&self) -> Vec<bool> {
        self.shared
            .calls
            .lock()
            .unwrap()
            .iter()
            .map(|call| call.permitted)
            .collect()
    }

    fn row(&self, name: &str) -> Option<LiveFailure> {
        match self.live.fresh(name, SystemTime::now()) {
            Row::Failed(failure) => Some(failure),
            _ => None,
        }
    }
}

#[test]
fn a_key_request_carries_permission_and_opening_and_the_timer_do_not() {
    let mut rig = Rig::new(&["one"]);
    rig.open();
    rig.settle();
    rig.live.expire_cooldowns();
    rig.live.shift_next(PERIOD);
    rig.live.tick(SystemTime::now());
    rig.settle();
    rig.live.age_asks(PAST_JOIN);
    rig.ask(Trigger::Key);
    rig.settle();
    assert_eq!(rig.permitted(), [false, false, true]);
}

#[test]
fn a_key_after_opening_asks_again_and_a_held_key_joins() {
    let mut rig = Rig::new(&["one"]);
    rig.open();
    rig.settle();
    rig.ask(Trigger::User);
    rig.settle();
    assert_eq!(rig.permitted(), [false]);
    for _ in 0..2 {
        rig.ask(Trigger::Key);
        rig.settle();
        assert_eq!(rig.permitted(), [false, true]);
    }
}

#[test]
fn a_key_during_an_undecided_attempt_gives_it_permission() {
    let mut rig = Rig::new(&["one"]);
    rig.shared.may_decide.store(0, Ordering::SeqCst);
    rig.open();
    rig.until(|_, shared| shared.entered.load(Ordering::SeqCst) == 1);
    rig.ask(Trigger::Key);
    rig.shared.may_decide.store(usize::MAX, Ordering::SeqCst);
    rig.settle();
    assert_eq!(rig.permitted(), [true]);
}

#[test]
fn a_late_permission_reruns_the_attempt_once() {
    let mut rig = Rig::new(&["one"]);
    rig.shared.may_finish.store(0, Ordering::SeqCst);
    rig.open();
    rig.until(|_, shared| shared.decided.load(Ordering::SeqCst) == 1);
    rig.ask(Trigger::Key);
    rig.shared.may_finish.store(1, Ordering::SeqCst);
    rig.until(|_, shared| shared.decided.load(Ordering::SeqCst) == 2);
    assert!(matches!(
        rig.live.fresh("one", SystemTime::now()),
        Row::Refreshing
    ));
    rig.ask(Trigger::Key);
    rig.shared.may_finish.store(usize::MAX, Ordering::SeqCst);
    rig.settle();
    assert_eq!(rig.permitted(), [false, true]);
    assert_eq!(rig.row("one"), Some(LiveFailure::CheckThrottled(None)));
}

#[test]
fn an_account_action_keeps_only_an_undecided_permission() {
    for names in [&["one"][..], &["one", "two"]] {
        for decided in [false, true] {
            let mut rig = Rig::new(names);
            rig.open();
            rig.settle();
            if decided {
                rig.shared.may_finish.store(1, Ordering::SeqCst);
            } else {
                rig.shared.may_decide.store(1, Ordering::SeqCst);
            }
            rig.live.age_asks(PAST_JOIN);
            rig.ask(Trigger::Key);
            rig.until(|_, shared| {
                shared.entered.load(Ordering::SeqCst) == 2
                    && (!decided || shared.decided.load(Ordering::SeqCst) == 2)
            });
            let group = &rig.live.groups[0];
            let leader = group.profiles[0].0.clone();
            rig.until(|live, _| live.groups[0].profiles.len() == names.len());
            rig.live.stop_profile(&leader);
            rig.shared.may_decide.store(usize::MAX, Ordering::SeqCst);
            rig.shared.may_finish.store(usize::MAX, Ordering::SeqCst);
            rig.settle();
            let permitted = rig.permitted();
            let count = permitted.iter().filter(|permitted| **permitted).count();
            assert_eq!(count, 1, "{names:?} {decided}");
            assert_eq!(permitted.last(), Some(&!decided), "{names:?} {decided}");
        }
    }
}

#[test]
fn a_handoff_sign_in_replaced_directory_or_other_account_drops_permission() {
    for drop in ["handoff", "sign-in", "directory", "account"] {
        let mut rig = Rig::new(&["one"]);
        rig.open();
        rig.settle();
        rig.live.age_asks(PAST_JOIN);
        if drop == "account" {
            *rig.shared.email.lock().unwrap() = "b@example.test".into();
            rig.ask(Trigger::Key);
        } else {
            rig.shared.may_decide.store(1, Ordering::SeqCst);
            rig.ask(Trigger::Key);
            rig.until(|_, shared| shared.entered.load(Ordering::SeqCst) == 2);
            match drop {
                "handoff" => {
                    rig.live.pause();
                    rig.live
                        .resume(None, &rig.names, &rig.identities, SystemTime::now());
                }
                "sign-in" => rig.live.ask_signed_in("one"),
                _ => {
                    rig.identities.insert("one".into(), "replaced".into());
                    rig.live.set_identities(&rig.identities);
                }
            }
            rig.shared.may_decide.store(usize::MAX, Ordering::SeqCst);
        }
        rig.settle();
        assert_eq!(rig.permitted(), [false, false], "{drop}");
    }
}

#[test]
fn profiles_of_one_account_share_one_attempt_and_name_its_holders() {
    let mut rig = Rig::new(&["one", "two"]);
    rig.open();
    rig.settle();
    rig.live
        .reconcile_account("three", Some(&account("a@example.test")), 1);
    rig.live
        .reconcile_account("four", Some(&account("b@example.test")), 1);
    rig.ask(Trigger::Key);
    rig.settle();
    assert_eq!(rig.permitted(), [false, true]);
    let call = rig.shared.calls.lock().unwrap().last().unwrap().clone();
    let other = if call.name == "one" { "two" } else { "one" };
    let mut holders = vec![other.to_owned(), "three".to_owned()];
    holders.sort();
    assert_eq!(call.holders, holders);
}

#[test]
fn access_disabled_survives_a_throttled_check_only() {
    let mut rig = Rig::new(&["one"]);
    rig.shared.outcomes.lock().unwrap().extend([
        LiveFailure::AccessDisabled,
        LiveFailure::CheckThrottled(None),
        LiveFailure::NotAvailable,
        LiveFailure::CheckThrottled(None),
    ]);
    rig.open();
    rig.settle();
    for expected in [
        LiveFailure::AccessDisabled,
        LiveFailure::NotAvailable,
        LiveFailure::CheckThrottled(None),
    ] {
        rig.live.age_asks(PAST_JOIN);
        rig.ask(Trigger::Key);
        rig.settle();
        assert_eq!(rig.row("one"), Some(expected));
    }
}

#[test]
fn access_disabled_follows_the_account_until_its_source_is_replaced() {
    let mut rig = Rig::new(&["one", "two"]);
    rig.shared
        .outcomes
        .lock()
        .unwrap()
        .push_back(LiveFailure::AccessDisabled);
    rig.open();
    rig.settle();
    let source = rig.shared.calls.lock().unwrap()[0].name.clone();
    let other = if source == "one" { "two" } else { "one" };
    for (replaced, expected) in [
        (None, LiveFailure::AccessDisabled),
        (Some(source.as_str()), LiveFailure::AccessDisabled),
        (Some(other), LiveFailure::CheckThrottled(None)),
    ] {
        if let Some(name) = replaced {
            rig.identities
                .insert(name.into(), format!("replaced-{name}"));
        }
        rig.live.age_asks(PAST_JOIN);
        rig.live
            .refresh_profiles(&[other.into()], &rig.identities, Trigger::User);
        rig.settle();
        assert_eq!(rig.shared.calls.lock().unwrap().last().unwrap().name, other);
        assert_eq!(rig.row(other), Some(expected), "{replaced:?}");
    }
}

#[test]
fn access_disabled_keeps_its_time_after_a_sibling_replaces_the_attempt() {
    let mut rig = Rig::new(&["one", "two"]);
    rig.shared
        .outcomes
        .lock()
        .unwrap()
        .extend([LiveFailure::AccessDisabled, LiveFailure::TimedOut]);
    rig.live
        .open(&rig.names[..1], &rig.identities, SystemTime::now());
    rig.settle();
    rig.live.age_asks(PAST_JOIN);
    let before = rig.live.access_disabled();
    rig.live
        .refresh_profiles(&["two".into()], &rig.identities, Trigger::User);
    rig.settle();
    assert_eq!(rig.row("two"), Some(LiveFailure::TimedOut));
    assert_eq!(rig.row("one"), Some(LiveFailure::AccessDisabled));
    assert_eq!(before.len(), 1);
    assert_eq!(rig.live.access_disabled(), before);
}

#[test]
fn a_used_permission_cut_off_is_sent_again_only_for_a_later_request() {
    for (names, handoff) in [
        (&["one"][..], false),
        (&["one"], true),
        (&["one", "two"], false),
    ] {
        for (aged, later) in [(false, false), (false, true), (true, false), (true, true)] {
            let case = format!("{names:?} {handoff} {aged} {later}");
            let mut rig = Rig::new(names);
            rig.open();
            rig.settle();
            if aged {
                rig.live.age_asks(PAST_JOIN);
            }
            rig.shared.may_finish.store(1, Ordering::SeqCst);
            rig.ask(Trigger::Key);
            rig.until(|live, shared| {
                shared.decided.load(Ordering::SeqCst) == 2
                    && live.groups[0].profiles.len() == names.len()
            });
            let leader = rig.live.groups[0].profiles[0].0.clone();
            if handoff {
                rig.live.pause();
                rig.live
                    .resume(None, &rig.names, &rig.identities, SystemTime::now());
            } else {
                rig.live.stop_profile(&leader);
            }
            if aged || names.len() == 2 {
                rig.until(|_, shared| shared.decided.load(Ordering::SeqCst) == 3);
            } else {
                rig.settle();
            }
            rig.ask(Trigger::Key);
            if later {
                rig.live.age_asks(PAST_JOIN);
                rig.ask(Trigger::Key);
            }
            rig.shared.may_finish.store(usize::MAX, Ordering::SeqCst);
            rig.settle();
            let permitted = rig.permitted();
            let count = permitted.iter().filter(|permitted| **permitted).count();
            assert_eq!(count, 1 + usize::from(later), "{case}");
        }
    }
}

#[test]
fn a_sibling_of_the_same_request_sends_no_second_message() {
    for finished in [false, true] {
        let mut rig = Rig::new(&["one", "two"]);
        rig.open();
        rig.settle();
        rig.live.age_asks(PAST_JOIN);
        rig.shared.held.lock().unwrap().insert("two".into());
        rig.shared.may_finish.store(1, Ordering::SeqCst);
        rig.ask(Trigger::Key);
        rig.until(|_, shared| shared.decided.load(Ordering::SeqCst) == 2);
        if finished {
            rig.shared.may_finish.store(usize::MAX, Ordering::SeqCst);
            rig.until(|live, _| live.groups.is_empty());
            rig.identities.insert("one".into(), "replaced".into());
            rig.live.set_identities(&rig.identities);
        } else {
            rig.shared.held.lock().unwrap().insert("one".into());
            rig.live.stop_profile("one");
        }
        rig.shared.held.lock().unwrap().remove("two");
        rig.until(|_, shared| shared.decided.load(Ordering::SeqCst) == 3);
        rig.shared.held.lock().unwrap().clear();
        rig.shared.may_finish.store(usize::MAX, Ordering::SeqCst);
        rig.settle();
        assert_eq!(rig.permitted(), [false, true, false], "{finished}");
    }
}

#[test]
fn access_disabled_passes_to_a_profile_whose_check_was_cut_off() {
    for (trigger, again) in [
        (Trigger::User, false),
        (Trigger::Auto, false),
        (Trigger::User, true),
    ] {
        let mut rig = Rig::new(&["one", "two"]);
        rig.shared
            .outcomes
            .lock()
            .unwrap()
            .push_back(LiveFailure::AccessDisabled);
        rig.open();
        rig.settle();
        let source = rig.shared.calls.lock().unwrap()[0].name.clone();
        let other = if source == "one" { "two" } else { "one" };
        if again {
            rig.shared
                .outcomes
                .lock()
                .unwrap()
                .push_back(LiveFailure::AccessDisabled);
            rig.live.age_asks(PAST_JOIN);
            rig.live.refresh_profiles(
                std::slice::from_ref(&source),
                &rig.identities,
                Trigger::User,
            );
            rig.settle();
        }
        rig.live.age_asks(Duration::from_secs(60));
        rig.shared.held.lock().unwrap().insert(other.into());
        rig.live
            .refresh_profiles(&[other.into()], &rig.identities, trigger);
        rig.live.stop_profile(other);
        rig.identities.insert(source, "replaced".into());
        rig.live.set_identities(&rig.identities);
        rig.shared.held.lock().unwrap().clear();
        rig.settle();
        rig.live.age_asks(PAST_JOIN);
        rig.live
            .refresh_profiles(&[other.into()], &rig.identities, Trigger::User);
        rig.settle();
        let kind = u8::from(trigger == Trigger::Auto);
        assert_eq!(
            rig.row(other),
            Some(LiveFailure::AccessDisabled),
            "{kind} {again}"
        );
    }
}

#[test]
fn a_message_killed_by_closing_usage_is_not_sent_again() {
    let mut rig = Rig::new(&["one", "card"]);
    rig.live
        .start_overview(Some("card"), &rig.identities, SystemTime::now());
    rig.settle();
    rig.open();
    rig.settle();
    rig.live.age_asks(PAST_JOIN);
    rig.shared.may_finish.store(2, Ordering::SeqCst);
    let one = ["one".to_owned()];
    rig.live
        .refresh_profiles(&one, &rig.identities, Trigger::Key);
    rig.until(|_, shared| shared.decided.load(Ordering::SeqCst) == 3);
    rig.live.close();
    rig.shared.may_finish.store(usize::MAX, Ordering::SeqCst);
    rig.settle();
    rig.open();
    rig.settle();
    rig.live
        .refresh_profiles(&one, &rig.identities, Trigger::Key);
    rig.settle();
    let permitted = rig.permitted();
    let count = permitted.iter().filter(|permitted| **permitted).count();
    assert_eq!(count, 1, "{permitted:?}");
}
