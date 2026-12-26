use super::*;
use crate::claude_accounts::live_usage::{LiveAccount, LiveClaudeUsage, LiveFailure, LiveWindow};
use crate::providers::codex::live_usage::{LiveChatGptFailure, LiveChatGptUsage};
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
        request_filter: Default::default(),
        drawer_open: true,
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

fn press_key(app: &mut crate::tui::MonitorApp, code: crossterm::event::KeyCode) {
    let state = crate::monitor::mock_state().into();
    app.handle_key(
        crossterm::event::KeyEvent::new(code, crossterm::event::KeyModifiers::NONE),
        &state,
    );
    app.accounts.identity_checked = Some(Instant::now() + Duration::from_secs(3600));
}

fn press(app: &mut crate::tui::MonitorApp, key: char) {
    press_key(app, crossterm::event::KeyCode::Char(key));
}

fn press_esc(app: &mut crate::tui::MonitorApp) {
    press_key(app, crossterm::event::KeyCode::Esc);
}

fn wait_until(
    app: &mut crate::tui::MonitorApp,
    mut ready: impl FnMut(&crate::tui::MonitorApp) -> bool,
) {
    let deadline = Instant::now() + crate::test_watchdog::TEST_WATCHDOG;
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
fn reopen_after_five_seconds_refreshes_claude_profile() {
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

    press(&mut app, 'u');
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

    press_esc(&mut app);
    app.accounts
        .live
        .as_mut()
        .unwrap()
        .age_asks(Duration::from_secs(6));
    press(&mut app, 'u');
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
                let deadline = Instant::now() + crate::test_watchdog::TEST_WATCHDOG;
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

    press(&mut app, 'u');
    wait_until(&mut app, |_| reads.load(Ordering::SeqCst) == 1);
    press_esc(&mut app);
    press(&mut app, 'u');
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
fn reopen_after_five_seconds_rechecks_signed_out_profile() {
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

    press(&mut app, 'u');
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

    press_esc(&mut app);
    app.accounts
        .live
        .as_mut()
        .unwrap()
        .age_asks(Duration::from_secs(6));
    press(&mut app, 'u');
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
fn r_key_joins_a_recent_attempt_and_asks_again_after_five_seconds() {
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

    press(&mut app, 'u');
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

    app.accounts
        .live
        .as_mut()
        .unwrap()
        .age_asks(Duration::from_secs(6));
    press(&mut app, 'r');
    wait_until(&mut app, |_| {
        checks.load(Ordering::SeqCst) >= 4 && reads.load(Ordering::SeqCst) == 2
    });
    app.accounts.shutdown();
}

#[test]
fn reopen_asks_chatgpt_again_only_after_five_seconds() {
    let claude_reads = Arc::new(AtomicUsize::new(0));
    let chat_calls = Arc::new(AtomicUsize::new(0));
    let (reads, chats) = (claude_reads.clone(), chat_calls.clone());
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
    );
    let mut app = monitor_app(&["one"], live);

    press(&mut app, 'u');
    wait_until(&mut app, |app| {
        let now = SystemTime::now();
        let live = app.accounts.live.as_ref().unwrap();
        matches!(live.fresh("one", now), live_usage::Row::Fresh(..))
            && matches!(live.chatgpt_fresh(None, now), live_usage::Row::Fresh(..))
    });
    assert_eq!(claude_reads.load(Ordering::SeqCst), 1);
    assert_eq!(chat_calls.load(Ordering::SeqCst), 1);

    press_esc(&mut app);
    press(&mut app, 'u');
    for _ in 0..25 {
        app.accounts.refresh_if_due();
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(claude_reads.load(Ordering::SeqCst), 1);
    assert_eq!(chat_calls.load(Ordering::SeqCst), 1);

    press_esc(&mut app);
    app.accounts
        .live
        .as_mut()
        .unwrap()
        .age_asks(Duration::from_secs(6));
    press(&mut app, 'u');
    wait_until(&mut app, |_| {
        claude_reads.load(Ordering::SeqCst) == 2 && chat_calls.load(Ordering::SeqCst) == 2
    });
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

    press(&mut app, 'u');
    wait_until(&mut app, |app| {
        let now = SystemTime::now();
        let live = app.accounts.live.as_ref().unwrap();
        matches!(live.fresh("one", now), live_usage::Row::Fresh(..))
            && matches!(live.fresh("two", now), live_usage::Row::Fresh(..))
    });
    assert_eq!(reads.load(Ordering::SeqCst), 1);

    gate.store(false, Ordering::SeqCst);
    press_esc(&mut app);
    app.accounts
        .live
        .as_mut()
        .unwrap()
        .age_asks(Duration::from_secs(6));
    press(&mut app, 'u');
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

#[test]
fn overview_r_and_the_claude_card_button_ask_again_but_a_reload_does_not() {
    let reads = Arc::new(AtomicUsize::new(0));
    let read_calls = reads.clone();
    let live = live_usage::LiveUsage::new(
        |_, _| Ok(account("a@example.test")),
        move |_, _, _| {
            read_calls.fetch_add(1, Ordering::SeqCst);
            Ok(claude_usage(SystemTime::now(), 15))
        },
        |_| Err(LiveChatGptFailure::NotConfigured.into()),
    );
    let mut app = monitor_app(&["one"], live);
    let shown = |app: &crate::tui::MonitorApp| {
        let live = app.accounts.live.as_ref().unwrap();
        live.active_workers() == 0
            && matches!(
                live.fresh("one", SystemTime::now()),
                live_usage::Row::Fresh(..)
            )
    };
    let age = |app: &mut crate::tui::MonitorApp| {
        let live = app.accounts.live.as_mut().unwrap();
        live.age_asks(Duration::from_secs(6));
    };
    app.accounts.selected = "one".into();
    let profile = app.accounts.summary_profile().unwrap();
    app.accounts.start_monitor_once_at(SystemTime::now());
    wait_until(&mut app, shown);

    age(&mut app);
    app.accounts.reload();
    wait_until(&mut app, shown);
    assert_eq!(reads.load(Ordering::SeqCst), 1);

    press(&mut app, 'r');
    wait_until(&mut app, shown);
    assert_eq!(reads.load(Ordering::SeqCst), 2);

    age(&mut app);
    app.accounts.refresh_claude_card(&profile);
    wait_until(&mut app, shown);
    assert_eq!(reads.load(Ordering::SeqCst), 3);
    app.accounts.shutdown();
}
