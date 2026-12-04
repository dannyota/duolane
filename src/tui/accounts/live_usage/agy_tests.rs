use super::*;
use crate::agy::live_usage::{LiveAgyGroup, LiveAgyWindow};
use std::sync::atomic::AtomicUsize;

fn agy_usage(now: SystemTime, reset: Option<SystemTime>) -> LiveAgyUsage {
    LiveAgyUsage {
        observed_at: now,
        groups: vec![LiveAgyGroup {
            name: "Gemini Models".into(),
            five_hour: Some(LiveAgyWindow {
                used_percent: 20.0,
                reset_at: None,
            }),
            weekly: Some(LiveAgyWindow {
                used_percent: 40.0,
                reset_at: reset,
            }),
        }],
    }
}

fn pump(usage: &mut LiveUsage, now: SystemTime, ready: impl Fn(&LiveUsage) -> bool) {
    for _ in 0..1000 {
        usage.tick(now);
        if ready(usage) {
            return;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    panic!("scheduler did not finish");
}

#[test]
fn agy_schedule_cooldown_and_freshness_rules() {
    let now = SystemTime::now();
    let calls = Arc::new(AtomicUsize::new(0));
    let seen = calls.clone();
    let sample = agy_usage(now, Some(now + Duration::from_secs(3600)));
    let mut state = LiveUsage::new(
        |_, _| Err(LiveFailure::SignedOut),
        |_, _, _| Err(LiveFailure::NotAvailable),
        |_| Err(LiveChatGptFailure::NotConfigured.into()),
    )
    .with_agy(
        || Some(PathBuf::from("/fake/agy")),
        move |_, _| {
            seen.fetch_add(1, Ordering::SeqCst);
            Ok(sample.clone())
        },
    );
    state.open(&[], &BTreeMap::new(), now);
    pump(&mut state, now, |s| {
        matches!(s.agy_fresh(now), Row::Fresh(..))
    });
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(matches!(
        state.agy_fresh(now + Duration::from_secs(899)),
        Row::Fresh(..)
    ));
    assert!(matches!(
        state.agy_fresh(now + Duration::from_secs(900)),
        Row::Stale { .. }
    ));

    state.refresh_agy(now + Duration::from_secs(10));
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    state.expire_cooldowns();
    state.refresh(&[], &BTreeMap::new(), now + Duration::from_secs(30));
    pump(&mut state, now + Duration::from_secs(30), |_| {
        calls.load(Ordering::SeqCst) == 2
    });

    state.expire_cooldowns();
    state.tick(now + Duration::from_secs(330));
    pump(&mut state, now + Duration::from_secs(330), |_| {
        calls.load(Ordering::SeqCst) == 3
    });

    let epoch_only = agy_usage(now, None);
    state.agy_state = Some(ResultState::Value(epoch_only, (), now));
    assert!(matches!(
        state.agy_fresh(now + Duration::from_secs(600)),
        Row::Fresh(..)
    ));
    let passed = agy_usage(now, Some(now));
    state.agy_state = Some(ResultState::Value(passed, (), now));
    assert!(matches!(state.agy_fresh(now), Row::Stale { .. }));
}

#[test]
fn cancelled_attempt_does_not_count_for_any_source() {
    let now = SystemTime::now();
    let claude_calls = Arc::new(AtomicUsize::new(0));
    let chat_calls = Arc::new(AtomicUsize::new(0));
    let agy_calls = Arc::new(AtomicUsize::new(0));
    let agy_active = Arc::new(AtomicUsize::new(0));
    let agy_peak = Arc::new(AtomicUsize::new(0));
    let (c_calls, g_calls, a_calls) = (claude_calls.clone(), chat_calls.clone(), agy_calls.clone());
    let (active, peak) = (agy_active.clone(), agy_peak.clone());
    let sample = agy_usage(now, Some(now + Duration::from_secs(3600)));
    let observed = jiff::Timestamp::from_second(
        now.duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64,
    )
    .unwrap();
    let mut state = LiveUsage::new(
        |_, _| {
            Ok(LiveAccount {
                email: "a@example.test".into(),
                organization: "org".into(),
            })
        },
        move |_, _, cancel| {
            let call = c_calls.fetch_add(1, Ordering::SeqCst);
            if call == 0 {
                while !cancel.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(1));
                }
                return Err(LiveFailure::NotAvailable);
            }
            Ok(LiveClaudeUsage {
                observed,
                five_hour: None,
                seven_day: None,
            })
        },
        move |mut cancel| {
            let call = g_calls.fetch_add(1, Ordering::SeqCst);
            if call == 0 {
                while !*cancel.borrow_and_update() && cancel.has_changed().is_ok() {
                    std::thread::sleep(Duration::from_millis(1));
                }
                return Err(LiveChatGptFailure::NotAvailable.into());
            }
            Ok(LiveChatGptUsage {
                primary: None,
                secondary: None,
                observed_at: now,
                account_tag: "acct".into(),
            })
        },
    )
    .with_agy(
        || Some(PathBuf::from("/fake/agy")),
        move |_, cancel| {
            let current = active.fetch_add(1, Ordering::SeqCst) + 1;
            peak.fetch_max(current, Ordering::SeqCst);
            let call = a_calls.fetch_add(1, Ordering::SeqCst);
            if call == 0 {
                while !cancel.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(1));
                }
                active.fetch_sub(1, Ordering::SeqCst);
                return Err(LiveAgyFailure::Failed);
            }
            active.fetch_sub(1, Ordering::SeqCst);
            Ok(sample.clone())
        },
    );
    let profiles = vec!["one".to_owned()];
    let identities = [("one".to_owned(), "id".to_owned())].into();
    state.open(&profiles, &identities, now);
    pump(&mut state, now, |_| {
        claude_calls.load(Ordering::SeqCst) == 1
            && chat_calls.load(Ordering::SeqCst) == 1
            && agy_calls.load(Ordering::SeqCst) == 1
    });
    state.close();
    state.open(&[], &BTreeMap::new(), now + Duration::from_secs(1));
    state.refresh(&profiles, &identities, now + Duration::from_secs(1));
    pump(&mut state, now + Duration::from_secs(1), |s| {
        matches!(s.fresh("one", now), Row::Fresh(..))
            && matches!(s.chatgpt_fresh(None, now), Row::Fresh(..))
            && matches!(s.agy_fresh(now), Row::Fresh(..))
    });
    assert_eq!(claude_calls.load(Ordering::SeqCst), 2);
    assert_eq!(chat_calls.load(Ordering::SeqCst), 2);
    assert_eq!(agy_calls.load(Ordering::SeqCst), 2);
    assert_eq!(agy_peak.load(Ordering::SeqCst), 1);
}

#[test]
fn agy_result_after_close_is_discarded_and_missing_agy_never_runs() {
    let now = SystemTime::now();
    let calls = Arc::new(AtomicUsize::new(0));
    let seen = calls.clone();
    let mut absent = LiveUsage::new(
        |_, _| Err(LiveFailure::SignedOut),
        |_, _, _| Err(LiveFailure::NotAvailable),
        |_| Err(LiveChatGptFailure::NotConfigured.into()),
    )
    .with_agy(
        || None,
        move |_, _| {
            seen.fetch_add(1, Ordering::SeqCst);
            Err(LiveAgyFailure::Failed)
        },
    );
    absent.open(&[], &BTreeMap::new(), now);
    absent.refresh_agy(now);
    assert!(!absent.agy_enabled());
    assert_eq!(calls.load(Ordering::SeqCst), 0);

    let release = Arc::new(AtomicBool::new(false));
    let gate = release.clone();
    let started = Arc::new(AtomicBool::new(false));
    let entered = started.clone();
    let sample = agy_usage(now, None);
    let mut state = LiveUsage::new(
        |_, _| Err(LiveFailure::SignedOut),
        |_, _, _| Err(LiveFailure::NotAvailable),
        |_| Err(LiveChatGptFailure::NotConfigured.into()),
    )
    .with_agy(
        || Some(PathBuf::from("/fake/agy")),
        move |_, _| {
            entered.store(true, Ordering::SeqCst);
            while !gate.load(Ordering::SeqCst) {
                std::thread::yield_now();
            }
            Ok(sample.clone())
        },
    );
    state.open(&[], &BTreeMap::new(), now);
    pump(&mut state, now, |_| started.load(Ordering::SeqCst));
    state.close();
    release.store(true, Ordering::SeqCst);
    for _ in 0..100 {
        state.tick(now);
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(matches!(state.agy_fresh(now), Row::Unknown));
}

#[test]
fn close_and_shutdown_kill_and_reap_agy_grandchild() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    let now = SystemTime::now();
    for mode in ["close", "shutdown"] {
        let marker = root.path().join(format!("{mode}-alive"));
        let pid_file = root.path().join(format!("{mode}.pid"));
        let script = root.path().join(format!("agy-{mode}"));
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\n( /bin/sleep 30; /usr/bin/touch '{}' ) >/dev/null 2>&1 &\necho $! > '{}.tmp' && mv '{}.tmp' '{}'\n/bin/sleep 60\n",
                marker.display(),
                pid_file.display(),
                pid_file.display(),
                pid_file.display(),
            ),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();
        let program = script.clone();
        let mut state = LiveUsage::new(
            |_, _| Err(LiveFailure::SignedOut),
            |_, _, _| Err(LiveFailure::NotAvailable),
            |_| Err(LiveChatGptFailure::NotConfigured.into()),
        )
        .with_agy(
            move || Some(program.clone()),
            crate::agy::live_usage::run_usage,
        );
        state.open(&[], &BTreeMap::new(), now);
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut gpid = None;
        while Instant::now() < deadline {
            state.tick(now);
            if let Some(pid) = std::fs::read_to_string(&pid_file)
                .ok()
                .and_then(|s| s.trim().parse::<libc::pid_t>().ok())
            {
                gpid = Some(pid);
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let gpid = gpid.unwrap_or_else(|| panic!("{mode} child did not start"));
        if mode == "close" {
            state.close();
            assert!(crate::agy::live_usage::wait_process_gone(gpid));
            state.shutdown();
        } else {
            state.shutdown();
            assert!(crate::agy::live_usage::wait_process_gone(gpid));
        }
        assert!(!marker.exists());
    }
}

#[test]
fn completed_before_close_keeps_cooldown_and_discards_result() {
    let now = SystemTime::now();
    let claude_calls = Arc::new(AtomicUsize::new(0));
    let chat_calls = Arc::new(AtomicUsize::new(0));
    let agy_calls = Arc::new(AtomicUsize::new(0));
    let claude_entered = Arc::new(AtomicBool::new(false));
    let chat_entered = Arc::new(AtomicBool::new(false));
    let agy_entered = Arc::new(AtomicBool::new(false));
    let release = Arc::new(AtomicBool::new(false));
    let (c_calls, g_calls, a_calls) = (claude_calls.clone(), chat_calls.clone(), agy_calls.clone());
    let (c_in, g_in, a_in) = (
        claude_entered.clone(),
        chat_entered.clone(),
        agy_entered.clone(),
    );
    let (c_gate, g_gate, a_gate) = (release.clone(), release.clone(), release.clone());
    let sample = agy_usage(now, Some(now + Duration::from_secs(3600)));
    let observed = jiff::Timestamp::from_second(
        now.duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64,
    )
    .unwrap();
    let mut state = LiveUsage::with_sources(
        |_, _| {
            Ok(LiveAccount {
                email: "a@example.test".into(),
                organization: "org".into(),
            })
        },
        move |_, _, _, started| {
            started();
            let call = c_calls.fetch_add(1, Ordering::SeqCst);
            if call == 0 {
                c_in.store(true, Ordering::SeqCst);
                while !c_gate.load(Ordering::SeqCst) {
                    std::thread::yield_now();
                }
            }
            Ok((
                LiveClaudeUsage {
                    observed,
                    five_hour: None,
                    seven_day: None,
                },
                None,
            ))
        },
        move |_| {
            let call = g_calls.fetch_add(1, Ordering::SeqCst);
            if call == 0 {
                g_in.store(true, Ordering::SeqCst);
                while !g_gate.load(Ordering::SeqCst) {
                    std::thread::yield_now();
                }
            }
            Ok(LiveChatGptUsage {
                primary: None,
                secondary: None,
                observed_at: now,
                account_tag: "acct".into(),
            })
        },
        || Some(PathBuf::from("/fake/agy")),
        move |_, _| {
            let call = a_calls.fetch_add(1, Ordering::SeqCst);
            if call == 0 {
                a_in.store(true, Ordering::SeqCst);
                while !a_gate.load(Ordering::SeqCst) {
                    std::thread::yield_now();
                }
            }
            Ok(sample.clone())
        },
        1,
    );
    let profiles = vec!["one".to_owned()];
    let identities = [("one".to_owned(), "id".to_owned())].into();
    state.open(&profiles, &identities, now);
    pump(&mut state, now, |_| {
        claude_entered.load(Ordering::SeqCst)
            && chat_entered.load(Ordering::SeqCst)
            && agy_entered.load(Ordering::SeqCst)
    });
    release.store(true, Ordering::SeqCst);
    let (work_tx, work_rx) = mpsc::channel();
    state
        .work
        .as_ref()
        .unwrap()
        .send(Box::new(move || {
            let _ = work_tx.send(());
        }))
        .unwrap();
    work_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    let (agy_tx, agy_rx) = mpsc::channel();
    state
        .agy_work
        .as_ref()
        .unwrap()
        .send(Box::new(move || {
            let _ = agy_tx.send(());
        }))
        .unwrap();
    agy_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    state.chat_workers.remove(0).join().unwrap();

    state.close();
    state.open(&[], &BTreeMap::new(), now + Duration::from_secs(1));
    state.refresh(&profiles, &identities, now + Duration::from_secs(1));
    let (work_tx, work_rx) = mpsc::channel();
    state
        .work
        .as_ref()
        .unwrap()
        .send(Box::new(move || {
            let _ = work_tx.send(());
        }))
        .unwrap();
    work_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    let (agy_tx, agy_rx) = mpsc::channel();
    state
        .agy_work
        .as_ref()
        .unwrap()
        .send(Box::new(move || {
            let _ = agy_tx.send(());
        }))
        .unwrap();
    agy_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    state.tick(now + Duration::from_secs(1));

    assert_eq!(claude_calls.load(Ordering::SeqCst), 1);
    assert_eq!(chat_calls.load(Ordering::SeqCst), 1);
    assert_eq!(agy_calls.load(Ordering::SeqCst), 1);
    assert!(matches!(state.fresh("one", now), Row::Unknown));
    assert!(matches!(state.chatgpt_fresh(None, now), Row::Unknown));
    assert!(matches!(state.agy_fresh(now), Row::Unknown));

    state.expire_cooldowns();
    state.close();
    let _ = state.tx.send(Event::Chat {
        epoch: 0,
        started_at: Instant::now(),
        cancelled: false,
        result: Err(LiveChatGptFailure::NotAvailable.into()),
    });
    let _ = state.tx.send(Event::Agy {
        epoch: 0,
        started_at: Instant::now(),
        cancelled: false,
        result: Err(LiveAgyFailure::Failed),
    });
    state.open(&[], &BTreeMap::new(), now + Duration::from_secs(2));
    state.tick(now + Duration::from_secs(2));
    assert_eq!(chat_calls.load(Ordering::SeqCst), 1);
    assert_eq!(agy_calls.load(Ordering::SeqCst), 1);
    assert!(matches!(state.chatgpt_fresh(None, now), Row::Unknown));
    assert!(matches!(state.agy_fresh(now), Row::Unknown));

    state.expire_cooldowns();
    state.refresh(&profiles, &identities, now + Duration::from_secs(31));
    pump(&mut state, now + Duration::from_secs(31), |s| {
        matches!(s.fresh("one", now), Row::Fresh(..))
            && matches!(s.chatgpt_fresh(None, now), Row::Fresh(..))
            && matches!(s.agy_fresh(now), Row::Fresh(..))
    });
    assert_eq!(claude_calls.load(Ordering::SeqCst), 2);
    assert_eq!(chat_calls.load(Ordering::SeqCst), 2);
    assert_eq!(agy_calls.load(Ordering::SeqCst), 2);
}
