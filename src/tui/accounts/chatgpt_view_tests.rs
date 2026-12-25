use super::*;
use std::time::SystemTime;

#[test]
fn local_usage_never_shows_proxy_quota() {
    let now = SystemTime::now();
    let mut snapshot: crate::monitor::snapshot::MonitorSnapshot =
        crate::monitor::mock_state().into();
    snapshot.codex_quota = Some(crate::monitor::CodexQuotaSnapshot {
        observed_at: now,
        primary: Some(crate::monitor::CodexQuotaWindow {
            used_percent: Some(83.0),
            window_minutes: Some(300),
            reset_at: None,
        }),
        secondary: None,
    });
    let draw = |accounts: &mut Accounts| {
        crate::tui::tests::buffer_text(&crate::tui::tests::draw(160, 16, |frame| {
            accounts.render_at(frame, frame.area(), &snapshot, now, jiff::tz::TimeZone::UTC)
        }))
    };
    assert!(!draw(&mut Accounts::new(true)).contains("83.0%"));
    assert!(draw(&mut Accounts::new(false)).contains("83.0%"));
}

#[test]
fn live_chatgpt_states_and_account_control_the_pane() {
    use crate::providers::codex::live_usage::{
        LiveChatGptFailure, LiveChatGptUsage, LiveChatGptWindow,
    };
    use crate::providers::codex::translate::reasoning_signature::ReasoningAccount;
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    use std::time::Duration;

    let now = SystemTime::now();
    let monitor = crate::monitor::MonitorHandle::default();
    let account = ReasoningAccount::new(Some("test-account"));
    let next_account = ReasoningAccount::new(Some("other-account"));
    monitor.request_started("first", None, None, crate::monitor::EndpointKind::Messages);
    let observer = monitor.bind_codex_quota("first", &account).unwrap();
    observer.observe(&serde_json::json!({"type":"codex.rate_limits","rate_limits":{"primary":{"used_percent":83,"window_minutes":300}}}));
    let gate = Arc::new(AtomicBool::new(false));
    let wait = gate.clone();
    let value = LiveChatGptUsage {
        observed_at: now,
        account_tag: next_account.tag().unwrap().to_owned(),
        primary: Some(LiveChatGptWindow {
            used_percent: Some(42.0),
            window_seconds: 18000,
            reset_at: now
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_secs()
                + 3600,
        }),
        secondary: None,
    };
    let mut accounts = Accounts::new(true);
    accounts.chat_monitor = Some(monitor.clone());
    accounts.selected = "backup".into();
    accounts.overridden = true;
    accounts.live = Some(live_usage::LiveUsage::new(
        |_, _| Err(crate::claude_accounts::live_usage::LiveFailure::SignedOut),
        |_, _, _| Err(crate::claude_accounts::live_usage::LiveFailure::NotAvailable),
        move |mut cancel| {
            while !wait.load(Ordering::SeqCst) && !*cancel.borrow_and_update() {
                std::thread::sleep(Duration::from_millis(1));
            }
            Ok(value.clone())
        },
    ));
    let snapshot = crate::monitor::mock_state().into();
    let render = |accounts: &mut Accounts, at| {
        let buffer = crate::tui::tests::draw(160, 16, |frame| {
            accounts.render_at(frame, frame.area(), &snapshot, at, jiff::tz::TimeZone::UTC)
        });
        let pane = accounts.subscription;
        (pane.y..pane.bottom())
            .map(|y| {
                (pane.x..pane.right())
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    };
    let check_notes = |text: &str| {
        assert!(text.contains("Saved: backup"));
        assert!(text.contains("CLAUDE_CONFIG_DIR overrides selection"));
    };
    let unknown = render(&mut accounts, now);
    assert!(unknown.contains("Unknown"));
    check_notes(&unknown);
    accounts
        .live
        .as_mut()
        .unwrap()
        .open(&[], &Default::default(), now);
    let refreshing = render(&mut accounts, now);
    assert!(refreshing.contains("refreshing"));
    check_notes(&refreshing);
    let overview_snapshot = monitor.snapshot().into();
    let mut targets = crate::tui::MouseTargets::default();
    let overview = crate::tui::tests::buffer_text(&crate::tui::tests::draw(180, 6, |frame| {
        crate::tui::cards::render(
            frame,
            frame.area(),
            crate::tui::cards::BandMode::Full,
            &overview_snapshot,
            &accounts,
            SystemTime::now(),
            &mut targets,
        )
    }));
    assert!(overview.contains("refreshing") && !overview.contains("83.0%"));
    let remote = Accounts::new(false);
    let remote_overview =
        crate::tui::tests::buffer_text(&crate::tui::tests::draw(180, 6, |frame| {
            crate::tui::cards::render(
                frame,
                frame.area(),
                crate::tui::cards::BandMode::Full,
                &overview_snapshot,
                &remote,
                SystemTime::now(),
                &mut targets,
            )
        }));
    assert!(remote_overview.contains("83.0%"));
    monitor.request_started("other", None, None, crate::monitor::EndpointKind::Messages);
    monitor.bind_codex_quota("other", &next_account).unwrap();
    let pending = render(&mut accounts, now);
    assert!(pending.contains("refreshing") && !pending.contains("42.0%"));
    gate.store(true, Ordering::SeqCst);
    let deadline = std::time::Instant::now() + crate::test_watchdog::TEST_WATCHDOG;
    while std::time::Instant::now() < deadline {
        accounts.live.as_mut().unwrap().tick(now);
        if render(&mut accounts, now).contains("42.0%") {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(render(&mut accounts, now).contains("42.0%"));
    accounts.names = vec!["backup".into()];
    accounts.overridden = false;
    let saved = render(&mut accounts, now);
    assert!(saved.contains("Saved: backup") && saved.contains("Selected for next launch"));
    accounts.overridden = true;
    let stale = render(&mut accounts, now + Duration::from_secs(901));
    assert!(stale.contains("stale") && !stale.contains("42.0%"));
    check_notes(&stale);
    monitor.request_started("again", None, None, crate::monitor::EndpointKind::Messages);
    monitor.bind_codex_quota("again", &account).unwrap();
    let changed = render(&mut accounts, now);
    assert!(changed.contains("Unknown") && !changed.contains("42.0%"));
    accounts.close();

    let monitor = crate::monitor::MonitorHandle::default();
    accounts.chat_monitor = Some(monitor.clone());
    for (failure, expected) in [
        (LiveChatGptFailure::SignedOut, "unknown · signed out"),
        (LiveChatGptFailure::NotConfigured, "Unknown"),
    ] {
        accounts.live = Some(live_usage::LiveUsage::new(
            |_, _| Err(crate::claude_accounts::live_usage::LiveFailure::SignedOut),
            |_, _, _| Err(crate::claude_accounts::live_usage::LiveFailure::NotAvailable),
            move |_| Err(failure.into()),
        ));
        accounts
            .live
            .as_mut()
            .unwrap()
            .open(&[], &Default::default(), now);
        let deadline = std::time::Instant::now() + crate::test_watchdog::TEST_WATCHDOG;
        while std::time::Instant::now() < deadline {
            accounts.live.as_mut().unwrap().tick(now);
            if matches!(
                accounts
                    .live
                    .as_ref()
                    .unwrap()
                    .chatgpt_fresh(monitor.codex_quota_account_tag().as_deref(), now),
                live_usage::Row::Failed(_)
            ) {
                break;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(render(&mut accounts, now).contains(expected));
        accounts.close();
    }
}

#[test]
#[ignore]
fn shutdown_production_runner_probe() {
    let Some(dir) = std::env::var_os("TEST_FAKE_CLAUDE_DIR") else {
        return;
    };
    if std::env::var_os("PATH").as_ref() != Some(&dir)
        || !std::path::Path::new(&dir).join("claude").is_file()
    {
        return;
    }
    unsafe {
        std::env::set_var("HOME", &dir);
    }
    let mut accounts = Accounts::new(true);
    accounts.open();
    let pid = std::path::Path::new(&dir).join("pid");
    let deadline = std::time::Instant::now() + crate::test_watchdog::TEST_WATCHDOG;
    while !pid.exists() && std::time::Instant::now() < deadline {
        accounts.poll_live();
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(pid.exists(), "usage did not start");
    let grandchild: libc::pid_t = std::fs::read_to_string(&pid)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let start = std::time::Instant::now();
    accounts.shutdown();
    assert!(start.elapsed() < std::time::Duration::from_secs(10));
    let reap_deadline = std::time::Instant::now() + crate::test_watchdog::TEST_WATCHDOG;
    while unsafe { libc::kill(grandchild, 0) } == 0 && std::time::Instant::now() < reap_deadline {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_ne!(
        unsafe { libc::kill(grandchild, 0) },
        0,
        "grandchild still alive after shutdown"
    );
    assert!(!std::path::Path::new(&dir).join("alive").exists());
}

#[test]
fn shutdown_cancels_production_runner_and_grandchild() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join(".claude")).unwrap();
    let fake = root.path().join("claude");
    std::fs::write(
        &fake,
        r##"#!/bin/sh
if [ "$1" = auth ]; then
  printf '%s' '{"loggedIn":true,"email":"first@example.com","orgId":"org"}'
else
  ( /bin/sleep 90; /usr/bin/touch "$TEST_FAKE_CLAUDE_DIR/alive" ) >/dev/null 2>&1 &
  echo $! > "$TEST_FAKE_CLAUDE_DIR/pid.tmp" && /bin/mv "$TEST_FAKE_CLAUDE_DIR/pid.tmp" "$TEST_FAKE_CLAUDE_DIR/pid"
  /bin/sleep 90
fi
"##,
    )
    .unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o700)).unwrap();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .env_clear()
        .env("PATH", root.path())
        .env("TEST_FAKE_CLAUDE_DIR", root.path())
        .args([
            "--exact",
            "--ignored",
            "tui::accounts::chatgpt_view_tests::shutdown_production_runner_probe",
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "probe failed ({:?})\nstdout:\n{}\nstderr:\n{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
}

#[test]
fn scheduler_chatgpt_preserves_proxy_quota_and_observer() {
    use crate::providers::codex::translate::reasoning_signature::ReasoningAccount;
    use std::io::{Read, Write};
    let root = tempfile::tempdir().unwrap();
    let auth = root.path().join("auth.json");
    std::fs::write(
        &auth,
        r#"{"tokens":{"access_token":"toy-access","account_id":"live-account"}}"#,
    )
    .unwrap();
    unsafe { std::env::set_var("DUOLANE_CODEX_AUTH_FILE", &auth) };
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}/wham/usage", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        let mut request = [0; 4096];
        assert!(socket.read(&mut request).unwrap() > 0);
        let body = r#"{"rate_limit":{"primary_window":{"used_percent":25,"limit_window_seconds":18000,"reset_at":2000000000}}}"#;
        write!(
            socket,
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        )
        .unwrap();
    });
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let monitor = crate::monitor::MonitorHandle::default();
    let account = ReasoningAccount::new(Some("proxy-account"));
    monitor.request_started("proxy", None, None, crate::monitor::EndpointKind::Messages);
    let observer = monitor.bind_codex_quota("proxy", &account).unwrap();
    observer.observe(&serde_json::json!({"type":"codex.rate_limits","rate_limits":{"primary":{"used_percent":83,"window_minutes":300}}}));
    let before = monitor.snapshot().codex_quota;
    let tag = monitor.codex_quota_account_tag();
    let mut accounts = Accounts::new(true);
    accounts.configure_chat(Some(super::ChatContext {
        runtime: runtime.handle().clone(),
        provider: std::sync::Arc::new(
            crate::providers::codex::CodexProvider::live_resolving_test_provider(
                "http://127.0.0.1:9/oauth/token",
            ),
        ),
        sources: vec![crate::config::codex_auth::AuthSource::ChatGpt],
        monitor: monitor.clone(),
        endpoint: Some(endpoint),
    }));
    accounts
        .live
        .as_mut()
        .unwrap()
        .open(&[], &Default::default(), SystemTime::now());
    let deadline = std::time::Instant::now() + crate::test_watchdog::TEST_WATCHDOG;
    loop {
        accounts.poll_live();
        if matches!(
            accounts
                .live
                .as_ref()
                .unwrap()
                .chatgpt_fresh(None, SystemTime::now()),
            live_usage::Row::Fresh(..)
        ) {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "live request did not complete"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    server.join().unwrap();
    assert_eq!(monitor.codex_quota_account_tag(), tag);
    assert_eq!(monitor.snapshot().codex_quota, before);
    observer.observe(&serde_json::json!({"type":"codex.rate_limits","rate_limits":{"primary":{"used_percent":41,"window_minutes":300}}}));
    assert_eq!(
        monitor
            .snapshot()
            .codex_quota
            .unwrap()
            .primary
            .unwrap()
            .used_percent,
        Some(41.0)
    );
    accounts.shutdown();
}

#[test]
fn chatgpt_pane_weekly_past_pace_shows_tick_and_marks() {
    use std::time::{Duration, UNIX_EPOCH};

    let now_secs = 1_800_000_000u64;
    let now = UNIX_EPOCH + Duration::from_secs(now_secs);
    let mut snapshot: crate::monitor::snapshot::MonitorSnapshot =
        crate::monitor::mock_state().into();
    snapshot.codex_quota = Some(crate::monitor::CodexQuotaSnapshot {
        observed_at: now,
        primary: Some(crate::monitor::CodexQuotaWindow {
            used_percent: Some(20.0),
            window_minutes: Some(300),
            reset_at: None,
        }),
        secondary: Some(crate::monitor::CodexQuotaWindow {
            used_percent: Some(85.0),
            window_minutes: Some(10_080),
            reset_at: Some(now_secs + 3 * 86_400),
        }),
    });
    let mut accounts = Accounts::new(false);
    let buf = crate::tui::tests::draw(120, 12, |frame| {
        accounts.render_at(frame, frame.area(), &snapshot, now, jiff::tz::TimeZone::UTC);
    });
    let week_y = (0..buf.area.height)
        .find(|&y| {
            (0..buf.area.width)
                .map(|x| buf[(x, y)].symbol())
                .collect::<String>()
                .contains("week")
        })
        .expect("week row missing");
    let row: String = (0..buf.area.width)
        .map(|x| buf[(x, week_y)].symbol())
        .collect();
    assert!(row.contains("85.0% ! ▲"), "{row}");
    let tick_x = (0..buf.area.width)
        .find(|&x| buf[(x, week_y)].symbol() == "┃")
        .expect("pace tick missing");
    assert_eq!(buf[(tick_x, week_y)].fg, crate::tui::WHITE);
    let bang_x = (0..buf.area.width)
        .find(|&x| buf[(x, week_y)].symbol() == "!")
        .expect("! mark missing");
    assert_eq!(buf[(bang_x, week_y)].fg, crate::tui::RED);
    let ahead_x = (0..buf.area.width)
        .find(|&x| buf[(x, week_y)].symbol() == "▲")
        .expect("▲ mark missing");
    assert_eq!(buf[(ahead_x, week_y)].fg, crate::tui::YELLOW);
}

#[test]
fn narrow_chatgpt_pane_in_percent_left_without_bar_keeps_left_word_and_marks() {
    use crate::tui::usage_limits::display::UsageDisplay;
    use std::time::{Duration, UNIX_EPOCH};

    let now_secs = 1_800_000_000u64;
    let now = UNIX_EPOCH + Duration::from_secs(now_secs);
    let mut snapshot: crate::monitor::snapshot::MonitorSnapshot =
        crate::monitor::mock_state().into();
    snapshot.codex_quota = Some(crate::monitor::CodexQuotaSnapshot {
        observed_at: now,
        primary: Some(crate::monitor::CodexQuotaWindow {
            used_percent: Some(20.0),
            window_minutes: Some(300),
            reset_at: Some(now_secs + 10 * 3600 + 59 * 60),
        }),
        secondary: Some(crate::monitor::CodexQuotaWindow {
            used_percent: Some(85.0),
            window_minutes: Some(10_080),
            reset_at: Some(now_secs + 3 * 86_400),
        }),
    });
    let mut accounts = Accounts::new(false);
    accounts.set_display(UsageDisplay::Left);
    let buf = crate::tui::tests::draw(26, 8, |frame| {
        crate::tui::subscription::render(
            frame,
            frame.area(),
            &snapshot,
            now,
            jiff::tz::TimeZone::UTC,
            UsageDisplay::Left,
            crate::tui::subscription::Notes {
                live_status: None,
                focused: false,
                local: false,
                saved: "",
                overridden: false,
                focus_is_saved: false,
                status: "",
            },
        );
    });
    let text = crate::tui::tests::buffer_text(&buf);
    assert!(
        !text.contains('█') && !text.contains('░') && !text.contains('┃'),
        "{text}"
    );
    assert!(text.contains("80.0% left"), "{text}");
    assert!(text.contains("15.0% left ! ▲"), "{text}");
}
