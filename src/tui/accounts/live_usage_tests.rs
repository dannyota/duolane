use super::*;
use crate::claude_accounts::live_usage::LiveWindow;
use std::sync::atomic::{AtomicUsize, Ordering};

fn account() -> LiveAccount {
    LiveAccount {
        email: "a@example.test".into(),
        organization: "org".into(),
    }
}

fn value(now: SystemTime) -> LiveClaudeUsage {
    let seconds = now
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    LiveClaudeUsage {
        observed: jiff::Timestamp::from_second(seconds).unwrap(),
        five_hour: Some(LiveWindow {
            used_percent: 12,
            resets_at: Some(jiff::Timestamp::from_second(seconds + 3600).unwrap()),
        }),
        seven_day: None,
    }
}

fn pump(usage: &mut LiveUsage, now: SystemTime, ready: impl Fn(&LiveUsage) -> bool) {
    let deadline = std::time::Instant::now() + crate::test_watchdog::TEST_WATCHDOG;
    while std::time::Instant::now() < deadline {
        usage.tick(now);
        if ready(usage) {
            return;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    panic!("scheduler did not finish");
}

#[test]
fn closed_tick_does_not_start_work() {
    let claude = Arc::new(AtomicUsize::new(0));
    let chat = Arc::new(AtomicUsize::new(0));
    let (reads, chats) = (claude.clone(), chat.clone());
    let mut usage = LiveUsage::new(
        |_, _| Ok(account()),
        move |_, _, _| {
            reads.fetch_add(1, Ordering::SeqCst);
            Err(LiveFailure::NotAvailable)
        },
        move |_| {
            chats.fetch_add(1, Ordering::SeqCst);
            Err(LiveChatGptFailure::NotConfigured.into())
        },
    );
    usage.selected = vec!["one".into()];
    usage.tick(SystemTime::now());
    usage.shutdown();
    assert_eq!(claude.load(Ordering::SeqCst), 0);
    assert_eq!(chat.load(Ordering::SeqCst), 0);
}

#[test]
fn refresh_triggers_and_success_cooldown() {
    let now = SystemTime::now();
    let reads = Arc::new(AtomicUsize::new(0));
    let calls = reads.clone();
    let observed = value(now);
    let mut state = LiveUsage::new(
        |_, _| Ok(account()),
        move |_, _, _| {
            calls.fetch_add(1, Ordering::SeqCst);
            Ok(observed.clone())
        },
        |_| Err(LiveChatGptFailure::NotConfigured.into()),
    );
    let profiles = vec!["one".to_owned()];
    state.open(&profiles, &test_identities(&profiles), now);
    pump(&mut state, now, |s| {
        matches!(s.fresh("one", now), Row::Fresh(..))
    });
    state.refresh(
        &profiles,
        &test_identities(&profiles),
        now + Duration::from_secs(29),
    );
    assert_eq!(reads.load(Ordering::SeqCst), 1);
    state.attempts[0].at -= Duration::from_secs(30);
    state.refresh(
        &profiles,
        &test_identities(&profiles),
        now + Duration::from_secs(30),
    );
    pump(&mut state, now + Duration::from_secs(30), |s| {
        matches!(s.fresh("one", now), Row::Fresh(..)) && reads.load(Ordering::SeqCst) == 2
    });
    state.attempts[0].at -= Duration::from_secs(30);
    state.shift_next(Duration::from_secs(300));
    state.tick(now + Duration::from_secs(330));
    pump(&mut state, now + Duration::from_secs(330), |_| {
        reads.load(Ordering::SeqCst) == 3
    });
}

#[test]
fn signed_out_cooldown_is_per_profile() {
    let now = SystemTime::now();
    let checks = Arc::new(AtomicUsize::new(0));
    let calls = checks.clone();
    let mut state = LiveUsage::new(
        move |_, _| {
            calls.fetch_add(1, Ordering::SeqCst);
            Err(LiveFailure::SignedOut)
        },
        |_, _, _| Err(LiveFailure::NotAvailable),
        |_| Err(LiveChatGptFailure::NotConfigured.into()),
    );
    let profiles = vec!["one".to_owned(), "two".to_owned()];
    state.open(&profiles, &test_identities(&profiles), now);
    pump(&mut state, now, |s| {
        matches!(s.fresh("one", now), Row::Failed(_))
            && matches!(s.fresh("two", now), Row::Failed(_))
    });
    state.refresh(
        &profiles,
        &test_identities(&profiles),
        now + Duration::from_secs(29),
    );
    assert_eq!(checks.load(Ordering::SeqCst), 2);
    state.expire_cooldowns();
    state.refresh(
        &profiles,
        &test_identities(&profiles),
        now + Duration::from_secs(30),
    );
    pump(&mut state, now + Duration::from_secs(30), |_| {
        checks.load(Ordering::SeqCst) == 4
    });
}

#[test]
fn stale_when_old_or_reset_has_passed() {
    let now = SystemTime::now();
    let observed = value(now);
    let mut state = LiveUsage::new(
        |_, _| Ok(account()),
        move |_, _, _| Ok(observed.clone()),
        |_| Err(LiveChatGptFailure::NotConfigured.into()),
    );
    state.open(&["one".into()], &test_identities(&["one".into()]), now);
    pump(&mut state, now, |s| {
        matches!(s.fresh("one", now), Row::Fresh(..))
    });
    assert!(matches!(
        state.fresh("one", now + Duration::from_secs(900)),
        Row::Stale { .. }
    ));
    let mut result = value(now);
    result.five_hour.as_mut().unwrap().resets_at = Some(result.observed);
    state.profiles.get_mut("one").unwrap().state = Some(ResultState::Value(result, account(), now));
    assert!(matches!(state.fresh("one", now), Row::Stale { .. }));
}

#[test]
fn same_account_shares_one_read_and_checks_joiner_again() {
    let now = SystemTime::now();
    let checks = Arc::new(AtomicUsize::new(0));
    let reads = Arc::new(AtomicUsize::new(0));
    let release = Arc::new(AtomicBool::new(false));
    let (check_calls, read_calls, gate) = (checks.clone(), reads.clone(), release.clone());
    let observed = value(now);
    let mut state = LiveUsage::new(
        move |_, _| {
            check_calls.fetch_add(1, Ordering::SeqCst);
            Ok(account())
        },
        move |_, _, _| {
            read_calls.fetch_add(1, Ordering::SeqCst);
            while !gate.load(Ordering::SeqCst) {
                std::thread::yield_now();
            }
            Ok(observed.clone())
        },
        |_| Err(LiveChatGptFailure::NotConfigured.into()),
    );
    state.open(
        &["one".into(), "two".into()],
        &test_identities(&["one".into(), "two".into()]),
        now,
    );
    pump(&mut state, now, |s| {
        s.groups.front().is_some_and(|g| g.profiles.len() == 2)
    });
    release.store(true, Ordering::SeqCst);
    pump(&mut state, now, |s| {
        matches!(s.fresh("one", now), Row::Fresh(..))
            && matches!(s.fresh("two", now), Row::Fresh(..))
    });
    assert_eq!(reads.load(Ordering::SeqCst), 1);
    assert_eq!(checks.load(Ordering::SeqCst), 3);
}

#[test]
fn two_read_limit_and_close_cancels() {
    let now = SystemTime::now();
    let started = Arc::new(AtomicUsize::new(0));
    let cancelled = Arc::new(AtomicUsize::new(0));
    let (started_read, cancelled_read) = (started.clone(), cancelled.clone());
    let mut state = LiveUsage::with_workers(
        |name, _| {
            Ok(LiveAccount {
                email: name.into(),
                organization: "org".into(),
            })
        },
        move |_, _, cancel| {
            started_read.fetch_add(1, Ordering::SeqCst);
            while !cancel.load(Ordering::Relaxed) {
                std::thread::yield_now();
            }
            cancelled_read.fetch_add(1, Ordering::SeqCst);
            Err(LiveFailure::NotAvailable)
        },
        |_| Err(LiveChatGptFailure::NotConfigured.into()),
        4,
    );
    state.open(
        &["one".into(), "two".into(), "three".into()],
        &test_identities(&["one".into(), "two".into(), "three".into()]),
        now,
    );
    pump(&mut state, now, |s| {
        started.load(Ordering::SeqCst) == 2 && s.groups.len() == 3
    });
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(started.load(Ordering::SeqCst), 2);
    state.shutdown();
    assert_eq!(cancelled.load(Ordering::SeqCst), 2);
    assert_eq!(started.load(Ordering::SeqCst), 2);
}

#[test]
fn failed_read_respects_account_cooldown() {
    let now = SystemTime::now();
    let reads = Arc::new(AtomicUsize::new(0));
    let calls = reads.clone();
    let mut state = LiveUsage::new(
        |_, _| Ok(account()),
        move |_, _, _| {
            calls.fetch_add(1, Ordering::SeqCst);
            Err(LiveFailure::TimedOut)
        },
        |_| Err(LiveChatGptFailure::NotConfigured.into()),
    );
    let profiles = vec!["one".to_owned()];
    state.open(&profiles, &test_identities(&profiles), now);
    pump(&mut state, now, |s| {
        matches!(s.fresh("one", now), Row::Failed(LiveFailure::TimedOut))
    });
    state.refresh(
        &profiles,
        &test_identities(&profiles),
        now + Duration::from_secs(29),
    );
    assert_eq!(reads.load(Ordering::SeqCst), 1);
    state.attempts[0].at -= Duration::from_secs(30);
    state.refresh(
        &profiles,
        &test_identities(&profiles),
        now + Duration::from_secs(30),
    );
    pump(&mut state, now + Duration::from_secs(30), |_| {
        reads.load(Ordering::SeqCst) == 2
    });
}

#[test]
fn chat_value_matches_current_account() {
    let now = SystemTime::now();
    let mut state = LiveUsage::new(
        |_, _| Err(LiveFailure::SignedOut),
        |_, _, _| Err(LiveFailure::NotAvailable),
        move |_| {
            Ok(LiveChatGptUsage {
                primary: None,
                secondary: None,
                observed_at: now,
                account_tag: "one".into(),
            })
        },
    );
    state.open(&[], &test_identities(&[]), now);
    pump(&mut state, now, |s| {
        matches!(s.chatgpt_fresh(None, now), Row::Fresh(..))
    });
    assert!(matches!(
        state.chatgpt_fresh(Some("one"), now),
        Row::Fresh(..)
    ));
    assert!(matches!(
        state.chatgpt_fresh(Some("two"), now),
        Row::Unknown
    ));
    assert!(matches!(
        state.chatgpt_fresh(Some("one"), now),
        Row::Fresh(..)
    ));
}

#[test]
fn chat_failure_keeps_account_reason_and_cooldown() {
    let now = SystemTime::now();
    let calls = Arc::new(AtomicUsize::new(0));
    let seen = calls.clone();
    let tag = |account| {
        crate::providers::codex::translate::reasoning_signature::ReasoningAccount::new(Some(
            account,
        ))
        .tag()
        .unwrap()
        .to_owned()
    };
    let mut state = LiveUsage::new(
        |_, _| Err(LiveFailure::SignedOut),
        |_, _, _| Err(LiveFailure::NotAvailable),
        |_| unreachable!(),
    )
    .with_chat_reader(move |_, _| {
        seen.fetch_add(1, Ordering::SeqCst);
        let login = crate::codex_accounts::view::LoginBinding {
            account: Some("one".into()),
            ..Default::default()
        };
        super::chat::ChatReply {
            result: Err(LiveChatGptFailure::TimedOut.into()),
            login: Some(crate::providers::codex::live_usage::LoginRecord::new(
                None,
                Some(login),
                None,
            )),
        }
    });
    state.open(&[], &test_identities(&[]), now);
    pump(&mut state, now, |s| {
        matches!(s.chatgpt_fresh(None, now), Row::Failed(_))
    });
    assert!(matches!(
        state.chatgpt_fresh(Some(&tag("one")), now),
        Row::Failed(LiveChatGptFailure::TimedOut)
    ));
    assert!(matches!(
        state.chatgpt_fresh(Some(&tag("two")), now),
        Row::Unknown
    ));
    state.refresh(&[], &test_identities(&[]), now + Duration::from_secs(29));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    state.expire_cooldowns();
    state.refresh(&[], &test_identities(&[]), now + Duration::from_secs(30));
    pump(&mut state, now + Duration::from_secs(30), |_| {
        calls.load(Ordering::SeqCst) == 2
    });
}

#[test]
fn chat_result_survives_close_and_is_discarded_after_pause() {
    let now = SystemTime::now();
    let release = Arc::new(AtomicBool::new(false));
    let gate = release.clone();
    let started = Arc::new(AtomicUsize::new(0));
    let seen = started.clone();
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    let mut state = LiveUsage::new(
        |_, _| Err(LiveFailure::SignedOut),
        |_, _, _| Err(LiveFailure::NotAvailable),
        move |mut cancel| {
            let call = count.fetch_add(1, Ordering::SeqCst);
            seen.fetch_add(1, Ordering::SeqCst);
            if call == 0 {
                while !gate.load(Ordering::SeqCst) {
                    std::thread::yield_now();
                }
                Ok(LiveChatGptUsage {
                    primary: None,
                    secondary: None,
                    observed_at: now,
                    account_tag: "one".into(),
                })
            } else if call == 1 {
                while !*cancel.borrow_and_update() && cancel.has_changed().is_ok() {
                    std::thread::sleep(Duration::from_millis(2));
                }
                Ok(LiveChatGptUsage {
                    primary: None,
                    secondary: None,
                    observed_at: now,
                    account_tag: "stale".into(),
                })
            } else {
                Err(LiveChatGptFailure::NotConfigured.into())
            }
        },
    );
    state.open(&[], &test_identities(&[]), now);
    pump(&mut state, now, |_| started.load(Ordering::SeqCst) == 1);
    state.close();
    state.open(&[], &test_identities(&[]), now + Duration::from_secs(1));
    release.store(true, Ordering::SeqCst);
    pump(&mut state, now + Duration::from_secs(1), |s| {
        matches!(s.chatgpt_fresh(Some("one"), now), Row::Fresh(..))
    });
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    state.expire_cooldowns();
    state.refresh_chat(now + Duration::from_secs(31));
    pump(&mut state, now + Duration::from_secs(31), |_| {
        started.load(Ordering::SeqCst) == 2
    });
    state.pause();
    state.resume(
        None,
        &[],
        &test_identities(&[]),
        now + Duration::from_secs(32),
    );
    pump(&mut state, now + Duration::from_secs(32), |s| {
        matches!(
            s.chatgpt_fresh(None, now),
            Row::Failed(LiveChatGptFailure::NotConfigured)
        )
    });
    assert!(matches!(
        state.chatgpt_fresh(Some("stale"), now),
        Row::Unknown
    ));
}

#[test]
fn claude_result_from_old_epoch_is_discarded() {
    let now = SystemTime::now();
    let gate = Arc::new(AtomicBool::new(false));
    let release = gate.clone();
    let started = Arc::new(AtomicBool::new(false));
    let seen = started.clone();
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    let observed = value(now);
    let mut state = LiveUsage::new(
        |_, _| Ok(account()),
        move |_, _, _| {
            let call = count.fetch_add(1, Ordering::SeqCst);
            if call == 0 {
                seen.store(true, Ordering::SeqCst);
                while !release.load(Ordering::SeqCst) {
                    std::thread::yield_now();
                }
                Ok(observed.clone())
            } else {
                Err(LiveFailure::NotAvailable)
            }
        },
        |_| Err(LiveChatGptFailure::NotConfigured.into()),
    );
    state.open(&["one".into()], &test_identities(&["one".into()]), now);
    pump(&mut state, now, |_| started.load(Ordering::SeqCst));
    state.close();
    state.open(
        &["one".into()],
        &test_identities(&["one".into()]),
        now + Duration::from_secs(1),
    );
    gate.store(true, Ordering::SeqCst);
    pump(&mut state, now + Duration::from_secs(1), |s| {
        matches!(s.fresh("one", now), Row::Failed(LiveFailure::NotAvailable))
    });
}

#[test]
fn cooldown_begins_when_queued_read_starts() {
    let now = SystemTime::now();
    let reads = Arc::new(AtomicUsize::new(0));
    let count = reads.clone();
    let gate = Arc::new(AtomicBool::new(false));
    let entered = Arc::new(AtomicBool::new(false));
    let (release, seen) = (gate.clone(), entered.clone());
    let mut state = LiveUsage::new_with_start(
        |_, _| Ok(account()),
        move |_, _, _, started, _, _| {
            count.fetch_add(1, Ordering::SeqCst);
            seen.store(true, Ordering::SeqCst);
            while !release.load(Ordering::SeqCst) {
                std::thread::yield_now();
            }
            started();
            Err(LiveFailure::TimedOut)
        },
        |_| Err(LiveChatGptFailure::NotConfigured.into()),
    );
    let profiles = vec!["one".to_owned()];
    state.open(&profiles, &test_identities(&profiles), now);
    pump(&mut state, now, |_| entered.load(Ordering::SeqCst));
    state.tick(now);
    assert!(state.attempts.is_empty());
    gate.store(true, Ordering::SeqCst);
    pump(&mut state, now, |s| {
        matches!(s.fresh("one", now), Row::Failed(_))
    });
    state.reconcile_account("one", None, u64::MAX);
    let profiles = vec!["two".to_owned()];
    state.refresh(&profiles, &test_identities(&profiles), now);
    for _ in 0..100 {
        state.tick(now);
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(reads.load(Ordering::SeqCst), 1);
    state.attempts[0].at -= Duration::from_secs(30);
    state.refresh(
        &profiles,
        &test_identities(&profiles),
        now + Duration::from_secs(30),
    );
    pump(&mut state, now + Duration::from_secs(30), |_| {
        reads.load(Ordering::SeqCst) == 2
    });
}

#[test]
fn cooldown_survives_profile_switching_accounts() {
    let now = SystemTime::now();
    let reads = Arc::new(AtomicUsize::new(0));
    let count = reads.clone();
    let mut state = LiveUsage::new(
        |name, _| {
            Ok(LiveAccount {
                email: name.into(),
                organization: "org".into(),
            })
        },
        move |_, _, _| {
            count.fetch_add(1, Ordering::SeqCst);
            Err(LiveFailure::TimedOut)
        },
        |_| Err(LiveChatGptFailure::NotConfigured.into()),
    );
    state.open(&["one".into()], &test_identities(&["one".into()]), now);
    pump(&mut state, now, |s| {
        matches!(s.fresh("one", now), Row::Failed(_))
    });
    state.checked(
        "one".into(),
        0,
        Instant::now(),
        Ok(LiveAccount {
            email: "other".into(),
            organization: "org".into(),
        }),
        now,
    );
    assert!(state.attempts.iter().any(|a| a.account.email == "one"));
}

#[test]
fn shutdown_waits_for_usage_child_exit() {
    let now = SystemTime::now();
    let (started_tx, started_rx) = mpsc::channel();
    let (exited_tx, exited_rx) = mpsc::channel();
    let mut state = LiveUsage::new(
        |_, _| Ok(account()),
        move |_, _, cancel| {
            let mut child = std::process::Command::new("/bin/sleep")
                .arg("10")
                .env_clear()
                .spawn()
                .unwrap();
            started_tx.send(()).unwrap();
            while !cancel.load(Ordering::SeqCst) {
                std::thread::yield_now();
            }
            child.kill().unwrap();
            exited_tx.send(child.wait().unwrap()).unwrap();
            Err(LiveFailure::NotAvailable)
        },
        |_| Err(LiveChatGptFailure::NotConfigured.into()),
    );
    state.open(&["one".into()], &test_identities(&["one".into()]), now);
    pump(&mut state, now, |_| started_rx.try_recv().is_ok());
    state.shutdown();
    assert!(exited_rx.try_recv().is_ok());
}

fn test_identities(names: &[String]) -> std::collections::BTreeMap<String, String> {
    names
        .iter()
        .map(|name| (name.clone(), "test".into()))
        .collect()
}

#[path = "live_usage/identity_tests.rs"]
mod identity_tests;

#[path = "live_usage/held_tests.rs"]
mod held_tests;
