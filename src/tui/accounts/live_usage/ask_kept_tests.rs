use super::*;

fn run(live: &mut LiveUsage) {
    live.tick(SystemTime::now());
    settle(live);
}

fn is_refreshing(live: &LiveUsage, name: &str) -> bool {
    matches!(live.fresh(name, SystemTime::now()), Row::Refreshing)
}

#[test]
fn a_waiting_claude_request_shows_refreshing_and_the_card_keeps_its_number() {
    let mut claude = Claude::new(&["one"], None);
    claude.open();
    settle(&mut claude.live);
    claude.live.set_blocked_profile(Some("one"));
    claude.ask(Trigger::User);
    assert_eq!(shown(&claude.live, "one"), Some(1));

    claude.live.age_asks(PAST_JOIN);
    claude.ask(Trigger::User);
    settle(&mut claude.live);
    assert!(is_refreshing(&claude.live, "one"));
    assert!(matches!(
        claude.live.card_claude("one", SystemTime::now()),
        CardRow::Fresh {
            refreshing: true,
            ..
        }
    ));
}

#[test]
fn a_waiting_chatgpt_request_shows_refreshing() {
    let open = Arc::new(AtomicBool::new(true));
    let gate = open.clone();
    let mut live = LiveUsage::new(
        |_, _| Err(LiveFailure::NotAvailable),
        |_, _, _| Err(LiveFailure::NotAvailable),
        |_| unreachable!(),
    )
    .with_chat_reader(move |ask, cancel| {
        while !gate.load(Ordering::SeqCst) && !*cancel.borrow() {
            std::thread::yield_now();
        }
        let home = match ask {
            ChatAsk::InUse => "a".to_owned(),
            ChatAsk::Saved(name) => name,
        };
        ChatReply {
            result: Ok(LiveChatGptUsage {
                primary: None,
                secondary: None,
                observed_at: SystemTime::now(),
                account_tag: ReasoningAccount::new(Some(&home)).tag().unwrap().to_owned(),
            }),
            login: Some(LoginRecord::new(None, Some(binding(&home)), None)),
        }
    });
    let homes = ["a", "b", "c"];
    let targets = homes.map(|home| ChatTarget {
        name: home.into(),
        binding: binding(home),
        credential: None,
        in_use: home == "a",
        state: State::SignedIn,
    });
    live.set_chat_targets(targets.into(), true);
    live.open(&[], &Default::default(), SystemTime::now());
    settle(&mut live);
    let all = |live: &LiveUsage, wanted: fn(&Row<LiveChatGptUsage, String, _>) -> bool| {
        homes
            .iter()
            .all(|home| wanted(&live.chat_value(&binding(home), SystemTime::now())))
    };
    assert!(all(&live, |row| matches!(row, Row::Fresh(..))));

    live.age_asks(PAST_JOIN);
    open.store(false, Ordering::SeqCst);
    live.ask_by_key();
    assert!(all(&live, |row| matches!(row, Row::Refreshing)));
    open.store(true, Ordering::SeqCst);
    settle(&mut live);
    assert!(all(&live, |row| matches!(row, Row::Fresh(..))));
}

#[test]
fn a_profile_without_a_result_is_asked_when_the_thirty_seconds_end() {
    let mut claude = Claude::new(&["one"], None);
    claude.open();
    settle(&mut claude.live);
    claude.live.pause();
    claude.live.discard("one");
    claude
        .live
        .resume(None, &claude.names, &claude.identities, SystemTime::now());
    run(&mut claude.live);
    assert_eq!(claude.reads(), 1);
    assert_eq!(shown(&claude.live, "one"), None);

    claude.live.age_asks(COOLDOWN);
    run(&mut claude.live);
    assert_eq!(claude.reads(), 2);
    assert_eq!(shown(&claude.live, "one"), Some(2));
}

#[test]
fn an_automatic_refresh_cut_off_by_an_action_runs_when_it_ends() {
    let mut claude = Claude::new(&["one"], None);
    claude.open.store(false, Ordering::SeqCst);
    claude
        .live
        .start_overview(Some("one"), &claude.identities, SystemTime::now());
    claude.wait_reads(1);
    claude.live.stop_profile("one");
    claude.live.set_blocked_profile(Some("one"));
    claude.open.store(true, Ordering::SeqCst);
    run(&mut claude.live);
    assert_eq!(claude.reads(), 1);
    claude.live.set_blocked_profile(None);
    run(&mut claude.live);
    assert_eq!(shown(&claude.live, "one"), Some(2));
}

#[test]
fn a_profile_added_while_usage_is_open_is_asked() {
    let mut claude = Claude::new(&["one"], None);
    claude.open();
    settle(&mut claude.live);
    let (names, identities) = ids(&["one", "two"]);
    claude.live.set_profiles(&names, &identities);
    run(&mut claude.live);
    assert_eq!(claude.reads(), 1);
    assert_eq!(shown(&claude.live, "two"), Some(1));
}

#[test]
fn a_kept_request_ends_with_its_profile() {
    let mut claude = Claude::new(&["one"], None);
    claude.open.store(false, Ordering::SeqCst);
    claude.open();
    claude.wait_reads(1);
    claude.live.stop_profile("one");
    claude.live.set_blocked_profile(Some("one"));
    let checks = claude.checks.load(Ordering::SeqCst);
    claude.live.set_blocked_profile(None);
    claude
        .live
        .refresh_as(Trigger::Auto, &[], &Default::default(), SystemTime::now());
    settle(&mut claude.live);
    assert_eq!(claude.checks.load(Ordering::SeqCst), checks);
}

#[test]
fn closing_usage_ends_a_kept_request_the_card_does_not_show() {
    let mut claude = Claude::new(&["one", "two"], None);
    claude.live.sync_overview_profile(Some("one"));
    claude
        .live
        .start_overview(Some("one"), &claude.identities, SystemTime::now());
    claude.open();
    settle(&mut claude.live);
    claude.live.age_asks(PAST_JOIN);
    claude.live.set_blocked_profile(Some("two"));
    claude
        .live
        .refresh_profiles(&["two".into()], &claude.identities, Trigger::User);
    claude.live.close();
    claude.live.set_blocked_profile(None);
    claude
        .live
        .set_overview_profile(Some("two"), &claude.identities, SystemTime::now());
    run(&mut claude.live);
    assert_eq!(claude.reads(), 1);
}

#[test]
fn a_kept_request_shares_the_call_its_press_already_made() {
    let mut claude = Claude::new(&["one", "two"], None);
    claude.open();
    settle(&mut claude.live);
    claude.live.age_asks(PAST_JOIN);
    claude.live.set_blocked_profile(Some("one"));
    claude.ask(Trigger::User);
    settle(&mut claude.live);
    claude.live.age_asks(PAST_JOIN);
    claude.live.set_blocked_profile(None);
    settle(&mut claude.live);
    assert_eq!(claude.reads(), 2);
    assert_eq!(shown(&claude.live, "one"), Some(2));
    assert_eq!(shown(&claude.live, "two"), Some(2));
}

#[test]
fn a_request_runs_again_for_a_replaced_directory() {
    let mut claude = Claude::new(&["one"], None);
    claude.open();
    settle(&mut claude.live);
    claude.live.age_asks(PAST_JOIN);
    claude.open.store(false, Ordering::SeqCst);
    claude.ask(Trigger::User);
    claude.wait_reads(2);
    claude.identities.insert("one".into(), "replaced".into());
    claude.live.set_identities(&claude.identities);
    claude.open.store(true, Ordering::SeqCst);
    settle(&mut claude.live);
    assert_eq!(claude.reads(), 3);
    assert_eq!(shown(&claude.live, "one"), Some(3));
}

#[test]
fn a_read_that_fails_before_it_starts_counts_for_both_limits() {
    let checks = Arc::new(AtomicUsize::new(0));
    let count = checks.clone();
    let mut live = LiveUsage::new_with_start(
        move |_, _| {
            count.fetch_add(1, Ordering::SeqCst);
            Ok(account())
        },
        |_, _, _, _, _, _| Err(LiveFailure::NotAvailable),
        |_| Err(LiveChatGptFailure::NotConfigured.into()),
    )
    .with_chat_enabled(false);
    let (names, identities) = ids(&["one"]);
    live.open(&names, &identities, SystemTime::now());
    settle(&mut live);
    let mut ask = |trigger, age| {
        live.age_asks(age);
        live.refresh_as(trigger, &names, &identities, SystemTime::now());
        settle(&mut live);
        checks.load(Ordering::SeqCst)
    };
    assert_eq!(ask(Trigger::User, Duration::ZERO), 1);
    assert_eq!(ask(Trigger::Auto, PAST_JOIN), 1);
    assert_eq!(ask(Trigger::User, Duration::ZERO), 2);
}

#[test]
fn a_finished_sign_in_is_asked_at_once_and_joins_no_earlier_attempt() {
    let mut claude = Claude::new(&["one", "two"], None);
    claude.open();
    settle(&mut claude.live);
    claude.live.pause();
    claude.live.ask_signed_in("one");
    claude
        .live
        .resume(None, &claude.names, &claude.identities, SystemTime::now());
    settle(&mut claude.live);
    run(&mut claude.live);
    assert_eq!(claude.reads(), 2);
    assert_eq!(shown(&claude.live, "one"), Some(2));
}

#[test]
fn a_profile_discarded_during_its_read_and_asked_again_gets_a_number() {
    let mut claude = Claude::new(&["one"], None);
    claude.open.store(false, Ordering::SeqCst);
    claude
        .live
        .start_overview(Some("one"), &claude.identities, SystemTime::now());
    claude.wait_reads(1);
    claude.live.discard("one");
    claude
        .live
        .refresh_profiles(&["one".into()], &claude.identities, Trigger::User);
    let deadline = Instant::now() + crate::test_watchdog::TEST_WATCHDOG;
    while claude.checks.load(Ordering::SeqCst) < 2 || !claude.live.active_checks.is_empty() {
        assert!(Instant::now() < deadline, "no second check");
        claude.live.poll(SystemTime::now());
        std::thread::yield_now();
    }
    claude.open.store(true, Ordering::SeqCst);
    settle(&mut claude.live);
    assert_eq!(shown(&claude.live, "one"), Some(2));
}

#[test]
fn a_failed_check_of_a_shared_result_counts_as_an_attempt() {
    for other in [false, true] {
        let reads = Arc::new(AtomicUsize::new(0));
        let checks = Arc::new(AtomicUsize::new(0));
        let release = Arc::new(AtomicBool::new(false));
        let (count, led) = (reads.clone(), reads.clone());
        let (seen, gate) = (checks.clone(), release.clone());
        let mut live = LiveUsage::new(
            move |name, cancel| {
                if name == "one" {
                    return Ok(account());
                }
                let check = seen.fetch_add(1, Ordering::SeqCst);
                while !cancel.load(Ordering::SeqCst)
                    && ((check == 0 && led.load(Ordering::SeqCst) == 0)
                        || (check == 1 && !gate.load(Ordering::SeqCst)))
                {
                    std::thread::yield_now();
                }
                match (check, other) {
                    (1, false) => Err(LiveFailure::TimedOut),
                    (1, true) => Ok(LiveAccount {
                        email: "b@example.test".into(),
                        ..account()
                    }),
                    _ => Ok(account()),
                }
            },
            move |_, _, _| Ok(claude_usage(count.fetch_add(1, Ordering::SeqCst) + 1)),
            |_| Err(LiveChatGptFailure::NotConfigured.into()),
        )
        .with_chat_enabled(false);
        let (names, identities) = ids(&["one", "two"]);
        live.open(&names, &identities, SystemTime::now());
        let deadline = Instant::now() + crate::test_watchdog::TEST_WATCHDOG;
        while checks.load(Ordering::SeqCst) < 2 {
            assert!(Instant::now() < deadline, "no second check");
            live.poll(SystemTime::now());
            std::thread::yield_now();
        }
        live.age_asks(PAST_JOIN);
        release.store(true, Ordering::SeqCst);
        settle(&mut live);
        live.refresh_profiles(&["two".into()], &identities, Trigger::User);
        settle(&mut live);
        assert_eq!(checks.load(Ordering::SeqCst), 2, "{other}");
        assert_eq!(reads.load(Ordering::SeqCst), 1, "{other}");
    }
}

#[test]
fn a_failure_before_the_start_keeps_the_result_of_an_older_attempt() {
    let reads = Arc::new(AtomicUsize::new(0));
    let mut live = LiveUsage::new_with_start(
        |_, _| Ok(account()),
        move |_, _, _, started, _, _| {
            if reads.fetch_add(1, Ordering::SeqCst) > 0 {
                return Err(LiveFailure::NotAvailable);
            }
            started();
            Ok((claude_usage(1), None))
        },
        |_| Err(LiveChatGptFailure::NotConfigured.into()),
    )
    .with_chat_enabled(false);
    let (names, identities) = ids(&["one"]);
    live.open(&names, &identities, SystemTime::now());
    settle(&mut live);
    live.age_asks(PAST_JOIN);
    live.refresh_as(Trigger::User, &names, &identities, SystemTime::now());
    settle(&mut live);
    assert_eq!(shown(&live, "one"), None);

    let (names, identities) = ids(&["one", "two"]);
    live.set_profiles(&names, &identities);
    run(&mut live);
    assert_eq!(shown(&live, "two"), Some(1));
}
