use super::*;
use crate::claude_accounts::profile_state::Roster;
use crate::tui::account_details::Details;
use std::sync::atomic::AtomicUsize;

#[test]
fn incomplete_details_preserve_value_and_inflight_refresh() {
    let now = SystemTime::now();
    let names = vec!["one".to_owned()];
    let identities = [("one".to_owned(), "test".to_owned())].into();
    let mut details = Details::default();
    details.request_with(true, |_| {
        Some(Roster::from_status(&[(
            "one",
            r#"{"loggedIn":true,"email":"a@example.test","orgId":"org"}"#,
        )]))
    });
    while details.checking() {
        details.poll();
        std::thread::yield_now();
    }
    let old = details.sequence("one").unwrap();
    let account = LiveAccount {
        email: "a@example.test".into(),
        organization: "org".into(),
    };
    let current = account.clone();
    let reads = Arc::new(AtomicUsize::new(0));
    let calls = reads.clone();
    let release = Arc::new(AtomicBool::new(false));
    let gate = release.clone();
    let observed = jiff::Timestamp::from_second(
        now.duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64,
    )
    .unwrap();
    let mut live = LiveUsage::new(
        move |_, _| Ok(current.clone()),
        move |_, _, _| {
            if calls.fetch_add(1, Ordering::SeqCst) == 1 {
                while !gate.load(Ordering::SeqCst) {
                    std::thread::yield_now();
                }
            }
            Ok(LiveClaudeUsage {
                observed,
                five_hour: None,
                seven_day: None,
            })
        },
        |_| Err(LiveChatGptFailure::NotConfigured.into()),
    );
    live.open(&names, &identities, now);
    let deadline = std::time::Instant::now() + crate::test_watchdog::TEST_WATCHDOG;
    while std::time::Instant::now() < deadline {
        live.tick(now);
        if matches!(live.fresh("one", now), Row::Fresh(..)) {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(matches!(live.fresh("one", now), Row::Fresh(..)));
    details.request_with(true, |_| {
        Some(Roster::from_status(&[(
            "one",
            r#"{"loggedIn":true,"email":"a@example.test"}"#,
        )]))
    });
    while details.checking() {
        details.poll();
        std::thread::yield_now();
    }
    let found = details.live_accounts(&names, &identities).unwrap();
    assert_eq!(details.sequence("one"), Some(old));
    live.reconcile_account(
        "one",
        found["one"].as_ref(),
        details.sequence("one").unwrap(),
    );
    assert!(matches!(live.fresh("one", now), Row::Fresh(..)));
    live.attempts[0].at -= Duration::from_secs(30);
    live.refresh(&names, &identities, now);
    let deadline = std::time::Instant::now() + crate::test_watchdog::TEST_WATCHDOG;
    while std::time::Instant::now() < deadline {
        live.tick(now);
        if reads.load(Ordering::SeqCst) == 2 {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(reads.load(Ordering::SeqCst), 2);
    details.request_with(true, |_| {
        Some(Roster::from_status(&[(
            "one",
            r#"{"loggedIn":true,"orgId":"org"}"#,
        )]))
    });
    while details.checking() {
        details.poll();
        std::thread::yield_now();
    }
    let found = details.live_accounts(&names, &identities).unwrap();
    live.reconcile_account(
        "one",
        found["one"].as_ref(),
        details.sequence("one").unwrap(),
    );
    release.store(true, Ordering::SeqCst);
    let deadline = std::time::Instant::now() + crate::test_watchdog::TEST_WATCHDOG;
    while std::time::Instant::now() < deadline {
        live.tick(now);
        if matches!(live.fresh("one", now), Row::Fresh(..)) {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(matches!(live.fresh("one", now), Row::Fresh(..)));
    assert_eq!(found["one"], Some(account));
}

#[test]
fn first_incomplete_accounts_show_their_email_and_never_confirm_live_values() {
    let names = vec!["one".to_owned(), "two".to_owned()];
    let identities = [
        ("one".to_owned(), "test".to_owned()),
        ("two".to_owned(), "test".to_owned()),
    ]
    .into();
    let mut details = Details::default();
    details.request_with(true, |_| {
        Some(Roster::from_status(&[
            ("one", r#"{"loggedIn":true,"email":"a@example.test"}"#),
            ("two", r#"{"loggedIn":true,"email":"a@example.test"}"#),
        ]))
    });
    while details.checking() {
        details.poll();
        std::thread::yield_now();
    }
    let roster = details.roster(&names, &identities);
    let states = roster.states(&Default::default(), 0);
    for state in states {
        assert!(state.account.as_deref() == Some("a@example.test"));
        assert!(state.same_as.is_none());
    }
    assert!(
        details
            .live_accounts(&names, &identities)
            .unwrap()
            .is_empty()
    );
    let now = SystemTime::now();
    let observed = jiff::Timestamp::from_second(
        now.duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64,
    )
    .unwrap();
    let mut accounts = crate::tui::accounts::Accounts::new(true);
    accounts.names = names;
    accounts.identities = identities;
    accounts.details = details;
    let mut live = LiveUsage::new(
        |_, _| {
            Ok(LiveAccount {
                email: "a@example.test".into(),
                organization: "org".into(),
            })
        },
        move |_, _, _| {
            Ok(LiveClaudeUsage {
                observed,
                five_hour: Some(crate::claude_accounts::live_usage::LiveWindow {
                    used_percent: 42,
                    resets_at: Some(
                        observed
                            .checked_add(jiff::SignedDuration::from_hours(1))
                            .unwrap(),
                    ),
                }),
                seven_day: None,
            })
        },
        |_| Err(LiveChatGptFailure::NotConfigured.into()),
    );
    live.open(&accounts.names, &accounts.identities, now);
    let deadline = std::time::Instant::now() + crate::test_watchdog::TEST_WATCHDOG;
    while std::time::Instant::now() < deadline {
        live.tick(now);
        if accounts
            .names
            .iter()
            .all(|name| matches!(live.fresh(name, now), Row::Fresh(..)))
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(
        accounts
            .names
            .iter()
            .all(|name| matches!(live.fresh(name, now), Row::Fresh(..)))
    );
    accounts.live = Some(live);
    let values = accounts.usage_limits(now);
    assert!(values.is_empty());
    assert!(
        roster
            .verified_states(&values, observed.as_second() as u64)
            .iter()
            .all(|state| state.five_hour.is_none())
    );
}
