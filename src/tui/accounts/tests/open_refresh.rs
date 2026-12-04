use super::*;
use crate::agy::live_usage::{LiveAgyGroup, LiveAgyUsage, LiveAgyWindow};
use crate::claude_accounts::live_usage::{LiveAccount, LiveClaudeUsage, LiveFailure, LiveWindow};
use crate::providers::codex::live_usage::{LiveChatGptFailure, LiveChatGptUsage};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant, SystemTime};

fn account(email: &str) -> LiveAccount {
    LiveAccount {
        email: email.into(),
        organization: "org".into(),
    }
}

fn claude_usage(now: SystemTime, used_percent: u8) -> LiveClaudeUsage {
    let seconds = now
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    LiveClaudeUsage {
        observed: jiff::Timestamp::from_second(seconds).unwrap(),
        five_hour: Some(LiveWindow {
            used_percent,
            resets_at: Some(jiff::Timestamp::from_second(seconds + 3600).unwrap()),
        }),
        seven_day: None,
    }
}

fn chat_usage(now: SystemTime) -> LiveChatGptUsage {
    LiveChatGptUsage {
        primary: None,
        secondary: None,
        observed_at: now,
        account_tag: "acct".into(),
    }
}

fn agy_usage(now: SystemTime) -> LiveAgyUsage {
    LiveAgyUsage {
        observed_at: now,
        groups: vec![LiveAgyGroup {
            name: "Gemini Models".into(),
            five_hour: Some(LiveAgyWindow {
                used_percent: 20.0,
                reset_at: Some(now + Duration::from_secs(3600)),
            }),
            weekly: None,
        }],
    }
}

fn monitor_app(names: &[&str], live: live_usage::LiveUsage) -> crate::tui::MonitorApp {
    let mut accounts = Accounts::new(true);
    accounts.test_roster = quick::TestRoster::InMemory;
    accounts.names = names.iter().map(|name| (*name).to_owned()).collect();
    accounts.identities = accounts
        .names
        .iter()
        .map(|name| (name.clone(), "test".to_owned()))
        .collect();
    accounts.identity_checked = Some(Instant::now() + Duration::from_secs(3600));
    accounts.live = Some(live);
    crate::tui::MonitorApp {
        accounts,
        active_resize: Default::default(),
        usage_open: false,
        listen_url: String::new(),
        setup_text: String::new(),
        show_setup: false,
        show_help: false,
        detail: None,
        focus: crate::tui::FocusPane::Sessions,
        selected: 0,
        recent_selected: 0,
        tick: 0,
        phase: crate::tui::MonitorPhase::Running,
        shutdown: None,
        shutdown_complete: None,
    }
}

fn press(app: &mut crate::tui::MonitorApp, key: char) {
    let state = crate::monitor::mock_state().into();
    app.handle_key(
        crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char(key),
            crossterm::event::KeyModifiers::NONE,
        ),
        &state,
    );
    app.accounts.identity_checked = Some(Instant::now() + Duration::from_secs(3600));
}

fn wait_until(
    app: &mut crate::tui::MonitorApp,
    mut ready: impl FnMut(&crate::tui::MonitorApp) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        app.accounts.refresh_if_due();
        if ready(app) {
            return;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    panic!("live usage did not reach expected state");
}

#[test]
fn reopen_within_cooldown_refreshes_claude_profile() {
    let checks = Arc::new(AtomicUsize::new(0));
    let reads = Arc::new(AtomicUsize::new(0));
    let (check_calls, read_calls) = (checks.clone(), reads.clone());
    let live = live_usage::LiveUsage::new(
        move |_, _| {
            check_calls.fetch_add(1, Ordering::SeqCst);
            Ok(account("a@example.test"))
        },
        move |_, _, _| {
            let count = read_calls.fetch_add(1, Ordering::SeqCst) + 1;
            Ok(claude_usage(SystemTime::now(), (count as u8) * 10))
        },
        |_| Err(LiveChatGptFailure::NotConfigured.into()),
    );
    let mut app = monitor_app(&["one"], live);

    press(&mut app, '2');
    wait_until(&mut app, |app| {
        matches!(
            app.accounts
                .live
                .as_ref()
                .unwrap()
                .fresh("one", SystemTime::now()),
            live_usage::Row::Fresh(..)
        )
    });
    assert_eq!(checks.load(Ordering::SeqCst), 1);
    assert_eq!(reads.load(Ordering::SeqCst), 1);

    press(&mut app, '1');
    press(&mut app, '2');
    assert!(matches!(
        app.accounts
            .live
            .as_ref()
            .unwrap()
            .fresh("one", SystemTime::now()),
        live_usage::Row::Refreshing
    ));
    wait_until(&mut app, |app| {
        reads.load(Ordering::SeqCst) == 2
            && matches!(
                app.accounts
                    .live
                    .as_ref()
                    .unwrap()
                    .fresh("one", SystemTime::now()),
                live_usage::Row::Fresh(..)
            )
    });
    assert_eq!(checks.load(Ordering::SeqCst), 2);
    assert_eq!(reads.load(Ordering::SeqCst), 2);
    let live_usage::Row::Fresh(usage, ..) = app
        .accounts
        .live
        .as_ref()
        .unwrap()
        .fresh("one", SystemTime::now())
    else {
        panic!("expected fresh usage");
    };
    assert!(usage.five_hour.unwrap().used_percent == 20);
    app.accounts.shutdown();
}

#[test]
fn rapid_reopen_cancels_inflight_read_and_settles_on_new_usage() {
    let reads = Arc::new(AtomicUsize::new(0));
    let running = Arc::new(AtomicUsize::new(0));
    let peak = Arc::new(AtomicUsize::new(0));
    let cancelled = Arc::new(AtomicBool::new(false));
    let (read_calls, active, maximum, observed_cancel) = (
        reads.clone(),
        running.clone(),
        peak.clone(),
        cancelled.clone(),
    );
    let live = live_usage::LiveUsage::new(
        |_, _| Ok(account("a@example.test")),
        move |_, _, cancel| {
            let count = read_calls.fetch_add(1, Ordering::SeqCst) + 1;
            let current = active.fetch_add(1, Ordering::SeqCst) + 1;
            maximum.fetch_max(current, Ordering::SeqCst);
            if count == 1 {
                let deadline = Instant::now() + Duration::from_secs(30);
                while !cancel.load(Ordering::Relaxed) && Instant::now() < deadline {
                    std::thread::yield_now();
                }
                observed_cancel.store(cancel.load(Ordering::Relaxed), Ordering::SeqCst);
            }
            active.fetch_sub(1, Ordering::SeqCst);
            Ok(claude_usage(SystemTime::now(), (count as u8) * 10))
        },
        |_| Err(LiveChatGptFailure::NotConfigured.into()),
    );
    let mut app = monitor_app(&["one"], live);

    press(&mut app, '2');
    wait_until(&mut app, |_| reads.load(Ordering::SeqCst) == 1);
    press(&mut app, '1');
    press(&mut app, '2');
    wait_until(&mut app, |app| {
        reads.load(Ordering::SeqCst) == 2
            && cancelled.load(Ordering::SeqCst)
            && matches!(
                app.accounts
                    .live
                    .as_ref()
                    .unwrap()
                    .fresh("one", SystemTime::now()),
                live_usage::Row::Fresh(..)
            )
    });
    let live_usage::Row::Fresh(usage, ..) = app
        .accounts
        .live
        .as_ref()
        .unwrap()
        .fresh("one", SystemTime::now())
    else {
        panic!("expected fresh usage");
    };
    assert!(usage.five_hour.unwrap().used_percent == 20);
    app.accounts.shutdown();
    assert!(peak.load(Ordering::SeqCst) <= 2);
    assert!(cancelled.load(Ordering::SeqCst));
    assert!(reads.load(Ordering::SeqCst) == 2);
}

#[test]
fn reopen_within_cooldown_rechecks_signed_out_profile() {
    let checks = Arc::new(AtomicUsize::new(0));
    let reads = Arc::new(AtomicUsize::new(0));
    let (check_calls, read_calls) = (checks.clone(), reads.clone());
    let live = live_usage::LiveUsage::new(
        move |_, _| {
            if check_calls.fetch_add(1, Ordering::SeqCst) == 0 {
                Err(LiveFailure::SignedOut)
            } else {
                Ok(account("a@example.test"))
            }
        },
        move |_, _, _| {
            read_calls.fetch_add(1, Ordering::SeqCst);
            Ok(claude_usage(SystemTime::now(), 20))
        },
        |_| Err(LiveChatGptFailure::NotConfigured.into()),
    );
    let mut app = monitor_app(&["one"], live);

    press(&mut app, '2');
    wait_until(&mut app, |app| {
        matches!(
            app.accounts
                .live
                .as_ref()
                .unwrap()
                .fresh("one", SystemTime::now()),
            live_usage::Row::Failed(LiveFailure::SignedOut)
        )
    });
    assert_eq!(checks.load(Ordering::SeqCst), 1);
    assert_eq!(reads.load(Ordering::SeqCst), 0);

    press(&mut app, '1');
    press(&mut app, '2');
    wait_until(&mut app, |app| {
        matches!(
            app.accounts
                .live
                .as_ref()
                .unwrap()
                .fresh("one", SystemTime::now()),
            live_usage::Row::Fresh(..)
        )
    });
    assert_eq!(checks.load(Ordering::SeqCst), 2);
    assert_eq!(reads.load(Ordering::SeqCst), 1);
    app.accounts.shutdown();
}

#[test]
fn r_key_within_cooldown_after_open_does_not_start_claude_check() {
    let checks = Arc::new(AtomicUsize::new(0));
    let reads = Arc::new(AtomicUsize::new(0));
    let (check_calls, read_calls) = (checks.clone(), reads.clone());
    let live = live_usage::LiveUsage::new(
        move |name, _| {
            check_calls.fetch_add(1, Ordering::SeqCst);
            if name == "signed-out" {
                Err(LiveFailure::SignedOut)
            } else {
                Ok(account("a@example.test"))
            }
        },
        move |_, _, _| {
            read_calls.fetch_add(1, Ordering::SeqCst);
            Ok(claude_usage(SystemTime::now(), 25))
        },
        |_| Err(LiveChatGptFailure::NotConfigured.into()),
    );
    let mut app = monitor_app(&["one", "signed-out"], live);

    press(&mut app, '2');
    wait_until(&mut app, |app| {
        let now = SystemTime::now();
        let live = app.accounts.live.as_ref().unwrap();
        matches!(live.fresh("one", now), live_usage::Row::Fresh(..))
            && matches!(
                live.fresh("signed-out", now),
                live_usage::Row::Failed(LiveFailure::SignedOut)
            )
    });
    assert_eq!(checks.load(Ordering::SeqCst), 2);
    assert_eq!(reads.load(Ordering::SeqCst), 1);

    press(&mut app, 'r');
    let now = SystemTime::now();
    let live = app.accounts.live.as_ref().unwrap();
    assert!(matches!(live.fresh("one", now), live_usage::Row::Fresh(..)));
    assert!(matches!(
        live.fresh("signed-out", now),
        live_usage::Row::Failed(LiveFailure::SignedOut)
    ));
    for _ in 0..25 {
        app.accounts.refresh_if_due();
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(checks.load(Ordering::SeqCst), 2);
    assert_eq!(reads.load(Ordering::SeqCst), 1);
    app.accounts.shutdown();
}

#[test]
fn reopen_within_cooldown_does_not_refresh_chatgpt_or_antigravity() {
    let claude_reads = Arc::new(AtomicUsize::new(0));
    let chat_calls = Arc::new(AtomicUsize::new(0));
    let agy_calls = Arc::new(AtomicUsize::new(0));
    let (reads, chats, agys) = (claude_reads.clone(), chat_calls.clone(), agy_calls.clone());
    let live = live_usage::LiveUsage::new(
        |_, _| Ok(account("a@example.test")),
        move |_, _, _| {
            reads.fetch_add(1, Ordering::SeqCst);
            Ok(claude_usage(SystemTime::now(), 15))
        },
        move |_| {
            chats.fetch_add(1, Ordering::SeqCst);
            Ok(chat_usage(SystemTime::now()))
        },
    )
    .with_agy(
        || Some(PathBuf::from("/fake/agy")),
        move |_, _| {
            agys.fetch_add(1, Ordering::SeqCst);
            Ok(agy_usage(SystemTime::now()))
        },
    );
    let mut app = monitor_app(&["one"], live);

    press(&mut app, '2');
    wait_until(&mut app, |app| {
        let now = SystemTime::now();
        let live = app.accounts.live.as_ref().unwrap();
        matches!(live.fresh("one", now), live_usage::Row::Fresh(..))
            && matches!(live.chatgpt_fresh(None, now), live_usage::Row::Fresh(..))
            && matches!(live.agy_fresh(now), live_usage::Row::Fresh(..))
    });
    assert_eq!(claude_reads.load(Ordering::SeqCst), 1);
    assert_eq!(chat_calls.load(Ordering::SeqCst), 1);
    assert_eq!(agy_calls.load(Ordering::SeqCst), 1);

    press(&mut app, '1');
    press(&mut app, '2');
    let now = SystemTime::now();
    let live = app.accounts.live.as_ref().unwrap();
    assert!(matches!(
        live.fresh("one", now),
        live_usage::Row::Refreshing
    ));
    assert!(matches!(
        live.chatgpt_fresh(None, now),
        live_usage::Row::Fresh(..)
    ));
    assert!(matches!(live.agy_fresh(now), live_usage::Row::Fresh(..)));

    wait_until(&mut app, |app| {
        claude_reads.load(Ordering::SeqCst) == 2
            && matches!(
                app.accounts
                    .live
                    .as_ref()
                    .unwrap()
                    .fresh("one", SystemTime::now()),
                live_usage::Row::Fresh(..)
            )
    });
    assert_eq!(claude_reads.load(Ordering::SeqCst), 2);
    assert_eq!(chat_calls.load(Ordering::SeqCst), 1);
    assert_eq!(agy_calls.load(Ordering::SeqCst), 1);
    app.accounts.shutdown();
}

#[test]
fn open_and_reopen_with_shared_account_start_one_usage_child() {
    let reads = Arc::new(AtomicUsize::new(0));
    let gate = Arc::new(AtomicBool::new(true));
    let (read_calls, second_gate) = (reads.clone(), gate.clone());
    let live = live_usage::LiveUsage::new(
        move |name, cancel| {
            if name == "two" {
                while !second_gate.load(Ordering::SeqCst) && !cancel.load(Ordering::Relaxed) {
                    std::thread::yield_now();
                }
            }
            Ok(account("same@example.test"))
        },
        move |_, _, _| {
            read_calls.fetch_add(1, Ordering::SeqCst);
            Ok(claude_usage(SystemTime::now(), 30))
        },
        |_| Err(LiveChatGptFailure::NotConfigured.into()),
    );
    let mut app = monitor_app(&["one", "two"], live);

    press(&mut app, '2');
    wait_until(&mut app, |app| {
        let now = SystemTime::now();
        let live = app.accounts.live.as_ref().unwrap();
        matches!(live.fresh("one", now), live_usage::Row::Fresh(..))
            && matches!(live.fresh("two", now), live_usage::Row::Fresh(..))
    });
    assert_eq!(reads.load(Ordering::SeqCst), 1);

    gate.store(false, Ordering::SeqCst);
    press(&mut app, '1');
    press(&mut app, '2');
    wait_until(&mut app, |app| {
        reads.load(Ordering::SeqCst) == 2
            && matches!(
                app.accounts
                    .live
                    .as_ref()
                    .unwrap()
                    .fresh("one", SystemTime::now()),
                live_usage::Row::Fresh(..)
            )
    });
    gate.store(true, Ordering::SeqCst);
    wait_until(&mut app, |app| {
        matches!(
            app.accounts
                .live
                .as_ref()
                .unwrap()
                .fresh("two", SystemTime::now()),
            live_usage::Row::Fresh(..)
        )
    });
    assert_eq!(reads.load(Ordering::SeqCst), 2);
    app.accounts.shutdown();
}
