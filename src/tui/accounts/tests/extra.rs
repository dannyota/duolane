use super::*;
use crate::monitor::{CodexQuotaSnapshot, CodexQuotaWindow};
use std::time::{Duration, SystemTime};

#[test]
fn narrow_compact_windows_keep_reset_times_on_their_rows() {
    let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let reset = now
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_secs()
        + 3600;
    let mut state: crate::monitor::snapshot::MonitorSnapshot = crate::monitor::mock_state().into();
    state.codex_quota = Some(CodexQuotaSnapshot {
        observed_at: now,
        primary: Some(CodexQuotaWindow {
            used_percent: Some(42.0),
            window_minutes: Some(300),
            reset_at: Some(reset),
        }),
        secondary: Some(CodexQuotaWindow {
            used_percent: Some(12.0),
            window_minutes: Some(120),
            reset_at: Some(reset + 3600),
        }),
    });
    let mut accounts = Accounts::new(false);
    let text = crate::tui::tests::buffer_text(&crate::tui::tests::draw(40, 7, |f| {
        accounts.render_at(f, f.area(), &state, now, jiff::tz::TimeZone::UTC)
    }));
    assert!(
        text.lines().any(|line| line.contains("5h 42.0% 1h0m")),
        "{text}"
    );
    assert!(
        text.lines().any(|line| line.contains("120m 12.0% 2h0m")),
        "{text}"
    );
}

#[test]
fn compact_nonstandard_windows_keep_both_relative_resets() {
    let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let reset = now
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_secs()
        + 3600;
    let mut state: crate::monitor::snapshot::MonitorSnapshot = crate::monitor::mock_state().into();
    state.codex_quota = Some(CodexQuotaSnapshot {
        observed_at: now,
        primary: Some(CodexQuotaWindow {
            used_percent: Some(42.0),
            window_minutes: Some(120),
            reset_at: Some(reset),
        }),
        secondary: Some(CodexQuotaWindow {
            used_percent: Some(12.0),
            window_minutes: Some(240),
            reset_at: Some(reset + 3600),
        }),
    });
    let mut accounts = Accounts::new(false);
    let text = crate::tui::tests::buffer_text(&crate::tui::tests::draw(100, 3, |f| {
        accounts.render_at(f, f.area(), &state, now, jiff::tz::TimeZone::UTC)
    }));
    assert!(
        text.contains("120m 42.0% 1h0m") && text.contains("240m 12.0% 2h0m"),
        "{text}"
    );
}

#[test]
fn compact_single_line_budgets_both_long_windows() {
    let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let mut state: crate::monitor::snapshot::MonitorSnapshot = crate::monitor::mock_state().into();
    state.codex_quota = Some(CodexQuotaSnapshot {
        observed_at: now - Duration::from_secs(901),
        primary: Some(CodexQuotaWindow {
            used_percent: Some(100.0),
            window_minutes: Some(1440),
            reset_at: Some(1_700_129_600),
        }),
        secondary: Some(CodexQuotaWindow {
            used_percent: Some(100.0),
            window_minutes: Some(2880),
            reset_at: Some(1_700_216_000),
        }),
    });
    let mut app = crate::tui::mouse_tests::app_for_accounts_test(Accounts::new(false));
    let text = crate::tui::tests::buffer_text(&crate::tui::tests::draw(90, 8, |f| {
        crate::tui::render_at(f, &mut app, &state, now, jiff::tz::TimeZone::UTC);
    }));
    assert!(
        text.contains("1440m 100.0% ! 1d12h") && text.contains("2880m 100.0% ! 2d12h"),
        "{text}"
    );
}

#[cfg(unix)]
#[test]
fn usage_size_sweep_preserves_names_windows_resets_and_staleness() {
    use crate::claude_accounts::limits::{Limits, Window};
    let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let seconds = 1_700_000_000;
    let mut accounts = Accounts::new(true);
    accounts.names = vec![
        "abcdefghijkl-profile".into(),
        "mnopqrstuvwx-profile".into(),
        "yzabcdefghij-profile".into(),
    ];
    for (i, name) in accounts.names.iter().enumerate() {
        accounts.limits.insert(
            name.clone(),
            Limits {
                five_hour: Some(Window {
                    used: 0.2,
                    resets_at: (i != 1).then_some(seconds + 3600),
                }),
                seven_day: Some(Window {
                    used: 0.4,
                    resets_at: (i != 1).then_some(seconds + 7200),
                }),
                observed_at: seconds,
            },
        );
    }
    let mut state: crate::monitor::snapshot::MonitorSnapshot = crate::monitor::mock_state().into();
    state.codex_quota = Some(CodexQuotaSnapshot {
        observed_at: now - Duration::from_secs(901),
        primary: Some(CodexQuotaWindow {
            used_percent: Some(42.0),
            window_minutes: Some(120),
            reset_at: Some(seconds + 3600),
        }),
        secondary: Some(CodexQuotaWindow {
            used_percent: Some(12.0),
            window_minutes: Some(240),
            reset_at: Some(seconds + 7200),
        }),
    });
    super::use_live_limits(&mut accounts, now);
    let mut app = crate::tui::mouse_tests::app_for_accounts_test(accounts);
    for (lengths, resets, percents) in [
        ([120, 240], [3600, 7200], [42.0, 12.0]),
        ([1440, 2880], [129600, 216000], [100.0, 100.0]),
    ] {
        let quota = state.codex_quota.as_mut().unwrap();
        for (i, window) in [
            quota.primary.as_mut().unwrap(),
            quota.secondary.as_mut().unwrap(),
        ]
        .into_iter()
        .enumerate()
        {
            window.window_minutes = Some(lengths[i]);
            window.reset_at = Some(seconds + resets[i]);
            window.used_percent = Some(percents[i]);
        }
        for width in (60..=140).step_by(5) {
            for height in 8..=30 {
                let text =
                    crate::tui::tests::buffer_text(&crate::tui::tests::draw(width, height, |f| {
                        crate::tui::render_at(f, &mut app, &state, now, jiff::tz::TimeZone::UTC);
                    }));
                let lines: Vec<_> = text.lines().collect();
                let rows = app.accounts.rows;
                let names = ["abcdefghijkl", "mnopqrstuvwx", "yzabcdefghij"];
                let count = (usize::from(rows.height) / app.accounts.row_height).min(names.len());
                if count == 0 {
                    assert!(
                        names.iter().all(|name| !text.contains(name)),
                        "{width}x{height}: {text}"
                    );
                }
                {
                    for (i, name) in names.iter().take(count).enumerate() {
                        let index = usize::from(rows.y) + i * app.accounts.row_height;
                        let line = lines[index];
                        let expected_name = if width == 60 {
                            format!("{}…", &name[..9])
                        } else {
                            (*name).to_owned()
                        };
                        assert!(line.contains(&expected_name), "{width}x{height}: {text}");
                        let (five, week) = if i == 1 {
                            ("20%", "40%")
                        } else {
                            ("20% 1h0m", "40% 2h0m")
                        };
                        assert!(
                            line.contains(five) && line.contains(week),
                            "{width}x{height}: {text}"
                        );
                    }
                }
                let pane = app.accounts.subscription;
                let pane_text = lines[usize::from(pane.y)..usize::from(pane.bottom())].join(" ");
                assert!(
                    !pane_text.contains(&format!("{:.1}%", percents[0])),
                    "{width}x{height}: {text}"
                );
                assert!(
                    !pane_text.contains(&format!("{:.1}%", percents[1])),
                    "{width}x{height}: {text}"
                );
            }
        }
    }
}

#[cfg(unix)]
#[test]
fn confirmation_overlay_fits_short_terminal() {
    let mut accounts = Accounts::new(true);
    accounts.names = vec!["default".into(), "backup".into()];
    accounts.selected = "default".into();
    accounts.focus = 1;
    accounts.confirm();
    let state = crate::monitor::mock_state().into();
    let mut app = crate::tui::MonitorApp {
        accounts,
        request_filter: Default::default(),
        drawer_open: true,
        active_resize: Default::default(),
        usage_open: true,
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
    };
    let screen =
        crate::tui::tests::draw(80, 24, |frame| crate::tui::render(frame, &mut app, &state));
    let text = crate::tui::tests::buffer_text(&screen);
    assert!(text.contains("Enter save  Esc cancel"));
    assert!(text.contains("Saved: default"));
    app.accounts.confirm_with(|name, expected| {
        assert_eq!((name, expected), ("backup", "default"));
        Ok(())
    });
    assert_eq!(app.accounts.selected, "backup");
}

#[test]
fn short_account_screen_renders_quota_and_unknown_safely() {
    let mut accounts = Accounts::new(false);
    let mut state: crate::monitor::snapshot::MonitorSnapshot = crate::monitor::mock_state().into();
    state.codex_quota = Some(CodexQuotaSnapshot {
        observed_at: SystemTime::now() - Duration::from_secs(900),
        primary: Some(CodexQuotaWindow {
            used_percent: Some(42.0),
            window_minutes: Some(300),
            reset_at: None,
        }),
        secondary: None,
    });
    let buffer =
        crate::tui::tests::draw(80, 20, |frame| accounts.render(frame, frame.area(), &state));
    let text = crate::tui::tests::buffer_text(&buffer);
    assert!(text.contains("Stale"));
    assert!(text.contains("42.0%"));
    assert!(text.contains("Unknown"));
}

#[cfg(unix)]
#[test]
fn confirmation_requires_full_prompt_after_resize() {
    let mut accounts = Accounts::new(true);
    accounts.names = vec!["default".into(), "backup".into()];
    accounts.selected = "default".into();
    accounts.focus = 1;
    let state: crate::monitor::snapshot::MonitorSnapshot = crate::monitor::mock_state().into();
    accounts.confirm();
    let mut called = false;
    accounts.confirm_with(|_, _| {
        called = true;
        Ok(())
    });
    assert!(!called);
    let full = crate::tui::tests::draw(100, 20, |frame| {
        accounts.render(frame, frame.area(), &state);
        accounts.render_confirmation(frame, frame.area());
    });
    let full_text = crate::tui::tests::buffer_text(&full);
    assert!(full_text.contains("backup"));
    assert!(full_text.contains("Enter save  Esc cancel"));
    let screen = crate::tui::tests::draw(20, 4, |frame| {
        accounts.render(frame, frame.area(), &state);
        accounts.render_confirmation(frame, frame.area());
    });
    assert!(!crate::tui::tests::buffer_text(&screen).contains("Enter save"));
    accounts.confirm_with(|_, _| {
        called = true;
        Ok(())
    });
    assert!(!called);
    assert!(accounts.confirming());
    assert_eq!(accounts.selected, "default");
    crate::tui::tests::draw(100, 20, |frame| {
        accounts.render(frame, frame.area(), &state);
        accounts.render_confirmation(frame, frame.area());
    });
    accounts.confirm_with(|_, _| {
        called = true;
        Ok(())
    });
    assert!(called);
    assert_eq!(accounts.selected, "backup");
}

#[cfg(unix)]
fn live_monitor(
    now: SystemTime,
) -> (
    crate::tui::MonitorApp,
    std::sync::Arc<std::sync::atomic::AtomicUsize>,
) {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    let calls = Arc::new(AtomicUsize::new(0));
    let seen = calls.clone();
    let mut accounts = Accounts::new(true);
    let mut live = live_usage::LiveUsage::new(
        |_, _| Err(crate::claude_accounts::live_usage::LiveFailure::SignedOut),
        |_, _, _| Err(crate::claude_accounts::live_usage::LiveFailure::NotAvailable),
        move |_| {
            seen.fetch_add(1, Ordering::SeqCst);
            Err(crate::providers::codex::live_usage::LiveChatGptFailure::NotConfigured.into())
        },
    );
    live.open(&[], &Default::default(), now);
    let deadline = std::time::Instant::now() + crate::test_watchdog::TEST_WATCHDOG;
    while std::time::Instant::now() < deadline {
        live.tick(now);
        if calls.load(Ordering::SeqCst) == 1
            && !matches!(live.chatgpt_fresh(None, now), live_usage::Row::Refreshing)
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(!matches!(
        live.chatgpt_fresh(None, now),
        live_usage::Row::Refreshing
    ));
    if let Ok(age) = SystemTime::now().duration_since(now) {
        if age >= Duration::from_secs(30) {
            live.expire_cooldowns();
        }
        live.shift_next(age);
    }
    accounts.live = Some(live);
    let app = crate::tui::MonitorApp {
        accounts,
        request_filter: Default::default(),
        drawer_open: true,
        active_resize: Default::default(),
        usage_open: true,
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
    };
    (app, calls)
}

#[cfg(unix)]
fn wait_for_live_calls(
    app: &mut crate::tui::MonitorApp,
    calls: &std::sync::atomic::AtomicUsize,
    expected: usize,
) {
    let deadline = std::time::Instant::now() + crate::test_watchdog::TEST_WATCHDOG;
    while std::time::Instant::now() < deadline {
        app.accounts.refresh_if_due();
        if calls.load(std::sync::atomic::Ordering::SeqCst) >= expected {
            return;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    panic!("live reader did not run");
}

#[cfg(unix)]
#[test]
fn monitor_r_key_starts_live_refresh() {
    let (mut app, calls) = live_monitor(SystemTime::now() - Duration::from_secs(31));
    let state = crate::monitor::mock_state().into();
    app.handle_key(
        crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char('r'),
            crossterm::event::KeyModifiers::NONE,
        ),
        &state,
    );
    wait_for_live_calls(&mut app, &calls, 2);
}

#[cfg(unix)]
#[test]
fn monitor_tick_refreshes_after_five_minutes() {
    use std::sync::atomic::Ordering;
    let (mut app, calls) = live_monitor(SystemTime::now() - Duration::from_secs(60));
    app.accounts.refresh_if_due();
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(!matches!(
        app.accounts
            .live
            .as_ref()
            .unwrap()
            .chatgpt_fresh(None, SystemTime::now()),
        live_usage::Row::Refreshing
    ));
    app.accounts
        .live
        .as_mut()
        .unwrap()
        .shift_next(Duration::from_secs(241));
    wait_for_live_calls(&mut app, &calls, 2);
}

#[cfg(unix)]
#[test]
fn monitor_thirty_second_limits_reload_does_not_start_live_refresh() {
    use std::sync::atomic::Ordering;
    let (mut app, calls) = live_monitor(SystemTime::now() - Duration::from_secs(31));
    app.accounts.limits.insert(
        "sentinel".into(),
        crate::claude_accounts::limits::Limits {
            five_hour: None,
            seven_day: None,
            observed_at: 0,
        },
    );
    app.accounts.refreshed = Some(std::time::Instant::now() - Duration::from_secs(31));
    app.accounts.refresh_if_due();
    assert!(!app.accounts.limits.contains_key("sentinel"));
    std::thread::sleep(Duration::from_millis(20));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[cfg(unix)]
#[test]
fn monitor_shutdown_waits_for_usage_child() {
    use std::sync::atomic::Ordering;
    let (mut app, _) = live_monitor(SystemTime::now());
    let (started_tx, started_rx) = std::sync::mpsc::channel();
    let (exited_tx, exited_rx) = std::sync::mpsc::channel();
    let mut live = live_usage::LiveUsage::new(
        |_, _| {
            Ok(crate::claude_accounts::live_usage::LiveAccount {
                email: "a@example.test".into(),
                organization: "org".into(),
            })
        },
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
            Err(crate::claude_accounts::live_usage::LiveFailure::NotAvailable)
        },
        |_| Err(crate::providers::codex::live_usage::LiveChatGptFailure::NotConfigured.into()),
    );
    live.open(
        &["one".into()],
        &[("one".into(), "test".into())].into(),
        SystemTime::now(),
    );
    app.accounts.live = Some(live);
    app.accounts.identity_checked = Some(std::time::Instant::now());
    let mut started = false;
    let deadline = std::time::Instant::now() + crate::test_watchdog::TEST_WATCHDOG;
    while std::time::Instant::now() < deadline {
        app.accounts.refresh_if_due();
        if started_rx.try_recv().is_ok() {
            started = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(started);
    app.begin_shutdown();
    assert!(exited_rx.try_recv().is_ok());
}
