use super::*;
use crate::agy::live_usage::{LiveAgyFailure, LiveAgyGroup, LiveAgyUsage, LiveAgyWindow};
use crate::agy::{Screen, ScreenProject, ScreenTask};
use crate::tui::usage_limits::display::UsageDisplay;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEventKind};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};
use uuid::Uuid;

fn key_event(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn sample_screen() -> Screen {
    let now = Instant::now();
    let make = |project: &str, status: &str| ScreenTask {
        id: Uuid::new_v4(),
        project: project.into(),
        session_id: "12345678-abcd".into(),
        title: Some(format!("Task {status}")),
        model: Some("gemini-4-neon".into()),
        status: status.into(),
        outcome_message: (status != "running").then(|| format!("{status} msg")),
        started: now,
        ended: (status != "running").then_some(now),
        last_event: None,
    };
    Screen {
        started: now,
        started_wall: SystemTime::now(),
        processes_in_use: 12,
        process_limit: 50,
        projects: vec![
            ScreenProject {
                path: "/work/alpha".into(),
                running: 2,
                done: 1,
                failed: 2,
                cancelled: 1,
                last_activity: Some(now),
            },
            ScreenProject {
                path: "/work/beta".into(),
                running: 0,
                done: 0,
                failed: 1,
                cancelled: 0,
                last_activity: Some(now),
            },
        ],
        tasks: vec![
            make("/work/alpha", "running"),
            make("/work/alpha", "running"),
            make("/work/alpha", "completed"),
            make("/work/alpha", "failed"),
            make("/work/alpha", "timed_out"),
            make("/work/beta", "cancellation_unconfirmed"),
            make("/work/alpha", "cancelled"),
        ],
        selected_events: None,
        pending_count: 0,
        pending_generation: 0,
        pending: None,
    }
}

fn sample_usage(now: SystemTime, count: usize) -> LiveAgyUsage {
    let mut groups = Vec::new();
    for index in 0..count {
        let name = match index {
            0 => "Gemini Models".to_owned(),
            1 => "Claude and GPT models".to_owned(),
            n => format!("Extra Group {}", n + 1),
        };
        groups.push(LiveAgyGroup {
            name,
            five_hour: Some(LiveAgyWindow {
                used_percent: (20.0 + index as f64 * 5.0).min(95.0),
                reset_at: Some(now + Duration::from_secs(7200)),
            }),
            weekly: Some(LiveAgyWindow {
                used_percent: (40.0 + index as f64 * 4.0).min(95.0),
                reset_at: Some(now + Duration::from_secs(3 * 86_400)),
            }),
        });
    }
    LiveAgyUsage {
        observed_at: now,
        groups,
    }
}

fn draw_screen(
    width: u16,
    height: u16,
    screen: &Screen,
    dashboard: &mut dashboard::Dashboard,
) -> (Vec<String>, mouse::MouseTargets) {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    let mut targets = mouse::MouseTargets::default();
    terminal
        .draw(|frame| {
            targets = dashboard::render_with_targets(frame, screen, dashboard, false);
        })
        .unwrap();
    let buffer = terminal.backend().buffer();
    let rows = (0..height)
        .map(|y| (0..width).map(|x| buffer[(x, y)].symbol()).collect())
        .collect();
    (rows, targets)
}

fn write_fake_agy(dir: &Path, body: &str) -> PathBuf {
    let program = dir.join("agy");
    std::fs::write(&program, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    program
}

#[test]
fn band_renders_sizes_group_counts_state_card_and_bridge_counts() {
    let screen = sample_screen();
    let now = SystemTime::now();
    let mut dashboard = dashboard::Dashboard::default();

    let (rows_state, _) = draw_screen(150, 36, &screen, &mut dashboard);
    let band_state = rows_state[1..5].join("\n");
    assert!(band_state.contains("Antigravity plan"), "{band_state}");
    assert!(band_state.contains("not checked"), "{band_state}");
    assert!(band_state.contains("[↻]"), "{band_state}");
    assert!(band_state.contains("Bridge"), "{band_state}");
    assert!(
        band_state.contains("running 2  done 1  failed !3"),
        "{band_state}"
    );
    assert!(
        band_state.contains("slots 12/50  projects 2"),
        "{band_state}"
    );
    assert!(rows_state[5].contains("Projects"), "{}", rows_state[5]);

    dashboard
        .usage
        .set_test_value(Some(Ok(sample_usage(now, 1))));
    let (rows_1, _) = draw_screen(150, 36, &screen, &mut dashboard);
    let band_1 = rows_1[1..5].join("\n");
    assert!(band_1.contains("Gemini Models"), "{band_1}");
    assert!(band_1.contains("5h"), "{band_1}");
    assert!(band_1.contains("week"), "{band_1}");
    assert!(!band_1.contains("more"), "{band_1}");

    dashboard
        .usage
        .set_test_value(Some(Ok(sample_usage(now, 2))));
    let (rows_2, _) = draw_screen(150, 36, &screen, &mut dashboard);
    let band_2 = rows_2[1..5].join("\n");
    assert!(band_2.contains("Gemini Models"), "{band_2}");
    assert!(band_2.contains("Claude and GPT models"), "{band_2}");
    assert!(!band_2.contains("more"), "{band_2}");

    dashboard
        .usage
        .set_test_value(Some(Ok(sample_usage(now, 9))));
    let (rows_9, _) = draw_screen(150, 36, &screen, &mut dashboard);
    let band_9 = rows_9[1..5].join("\n");
    assert!(band_9.contains("Gemini Models"), "{band_9}");
    assert!(band_9.contains("Claude and GPT models"), "{band_9}");
    assert!(band_9.contains("+7 more"), "{band_9}");

    dashboard
        .usage
        .set_test_value(Some(Err(LiveAgyFailure::InvalidOutput)));
    let (rows_fail, _) = draw_screen(150, 36, &screen, &mut dashboard);
    let band_fail = rows_fail[1..5].join("\n");
    assert!(band_fail.contains("Antigravity plan"), "{band_fail}");
    assert!(
        band_fail.contains("unknown · invalid output"),
        "{band_fail}"
    );

    dashboard
        .usage
        .set_test_value(Some(Ok(sample_usage(now, 2))));
    for (w, h) in [(150, 35), (119, 36), (110, 32), (100, 30)] {
        let (rows, _) = draw_screen(w, h, &screen, &mut dashboard);
        assert!(rows[1].contains("Gemini Models"), "{w}x{h}: {}", rows[1]);
        assert!(rows[1].contains("[↻"), "{w}x{h}: {}", rows[1]);
        assert!(rows[2].contains("Projects"), "{w}x{h}: {}", rows[2]);
        assert!(
            rows.iter().any(|r| r.contains(" Live ")),
            "{w}x{h} lost live drawer"
        );
    }

    let mut clean_screen = screen.clone();
    clean_screen.tasks.retain(|t| t.status == "running");
    let (rows_no_fail, _) = draw_screen(110, 32, &clean_screen, &mut dashboard);
    dashboard
        .usage
        .set_test_value(Some(Ok(sample_usage(now, 1))));
    let (rows_no_fail_1, _) = draw_screen(110, 32, &clean_screen, &mut dashboard);
    assert!(
        rows_no_fail_1[1].contains("running 2"),
        "{}",
        rows_no_fail_1[1]
    );
    assert!(
        !rows_no_fail_1[1].contains("failed"),
        "{}",
        rows_no_fail_1[1]
    );
    let _ = rows_no_fail;
    let (rows_with_fail_1, _) = draw_screen(110, 32, &screen, &mut dashboard);
    assert!(
        rows_with_fail_1[1].contains("running 2") && rows_with_fail_1[1].contains("failed !3"),
        "{}",
        rows_with_fail_1[1]
    );

    let (rows_99, _) = draw_screen(99, 29, &screen, &mut dashboard);
    assert!(rows_99[1].contains("Gemini Models"), "{}", rows_99[1]);
    assert!(rows_99[2].contains("Projects 2 ·"), "{}", rows_99[2]);
    assert!(!rows_99.iter().any(|r| r.contains(" Live ")));

    let (rows_60, _) = draw_screen(60, 16, &screen, &mut dashboard);
    assert!(rows_60[1].contains("Gemini Models"), "{}", rows_60[1]);
    assert!(rows_60[2].contains("Projects 2 ·"), "{}", rows_60[2]);
    let tasks_y = rows_60.iter().position(|r| r.contains("Tasks")).unwrap();
    assert!(15 - tasks_y >= 4, "tasks height {}", 15 - tasks_y);

    let (rows_59, _) = draw_screen(59, 16, &screen, &mut dashboard);
    let text_59 = rows_59.join("\n");
    assert!(text_59.contains("59×16"));
    assert!(!text_59.contains("Gemini Models"));
    assert!(!text_59.contains("Antigravity plan"));
}

#[test]
fn usage_schedule_skips_at_40_runs_at_39_fails_at_50_survives_close_and_keeps_fresh_card() {
    let dir = tempfile::tempdir().unwrap();
    let count_file = dir.path().join("runs");
    let gate_file = dir.path().join("gate");
    let pid_file = dir.path().join("pid");
    let count_path = count_file.to_string_lossy().replace('\'', "'\\''");
    let gate_path = gate_file.to_string_lossy().replace('\'', "'\\''");
    let pid_path = pid_file.to_string_lossy().replace('\'', "'\\''");
    let json = r#"{"status":"SUCCESS","num_turns":0,"command":{"data":{"groups":[{"name":"Gemini Models","buckets":[{"window":"5h","remaining_fraction":0.6,"reset_time":"2099-01-01T00:00:00Z"}]}]}}}"#;
    let program = write_fake_agy(
        dir.path(),
        &format!(
            "printf x >> '{count_path}'\nprintf '%s' \"$$\" > '{pid_path}.tmp'\nmv '{pid_path}.tmp' '{pid_path}'\nwhile [ -f '{gate_path}' ]; do sleep 0.02; done\nprintf '%s' '{json}'"
        ),
    );
    let bridge = crate::agy::Bridge::new(program, false, true);
    let mut dashboard = dashboard::Dashboard::default();
    dashboard.usage.set_bridge(Some(bridge.clone()));
    let t0 = Instant::now();

    dashboard.usage.refresh_at(t0);
    let deadline = Instant::now() + crate::test_watchdog::TEST_WATCHDOG;
    while dashboard.usage.is_refreshing() && Instant::now() < deadline {
        dashboard.usage.poll();
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(!dashboard.usage.is_refreshing());
    assert_eq!(std::fs::read(&count_file).unwrap().len(), 1);

    let mut permits: Vec<_> = (0..40).map(|_| bridge.usage_permit().unwrap()).collect();
    let t5 = t0 + Duration::from_secs(300);
    dashboard.usage.tick_at(t5);
    assert!(!dashboard.usage.is_refreshing());
    assert_eq!(std::fs::read(&count_file).unwrap().len(), 1);
    assert_eq!(
        dashboard.usage.next_due(),
        Some(t5 + Duration::from_secs(300))
    );

    permits.pop();
    let t10 = t5 + Duration::from_secs(300);
    std::fs::write(&gate_file, b"hold").unwrap();
    std::fs::remove_file(&pid_file).unwrap();
    dashboard.usage.tick_at(t10);
    assert!(dashboard.usage.is_refreshing());

    let screen = sample_screen();
    let (card_rows, _) = draw_screen(150, 36, &screen, &mut dashboard);
    let band = card_rows[1..5].join("\n");
    assert!(band.contains("Gemini Models"), "{band}");
    assert!(band.contains("40.0%"), "{band}");
    assert!(band.contains("[↻ …]"), "{band}");

    dashboard.usage_open = true;
    let (detail_rows, _) = draw_screen(150, 36, &screen, &mut dashboard);
    let detail = detail_rows.join("\n");
    assert!(detail.contains("refreshing"), "{detail}");
    assert!(!detail.contains("40.0%"), "{detail}");

    dashboard.key(key_event(KeyCode::Esc), &screen, false);
    assert!(!dashboard.usage_open);
    assert!(dashboard.usage.is_refreshing());
    let wait_pid = Instant::now() + crate::test_watchdog::TEST_WATCHDOG;
    while !pid_file.exists() && Instant::now() < wait_pid {
        std::thread::sleep(Duration::from_millis(10));
    }
    let child_pid: libc::pid_t = std::fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert_eq!(unsafe { libc::kill(child_pid, 0) }, 0);

    std::fs::remove_file(&gate_file).unwrap();
    let deadline = Instant::now() + crate::test_watchdog::TEST_WATCHDOG;
    while dashboard.usage.is_refreshing() && Instant::now() < deadline {
        dashboard.usage.poll();
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(std::fs::read(&count_file).unwrap().len(), 2);

    while permits.len() < 50 {
        permits.push(bridge.usage_permit().unwrap());
    }
    let t11 = t10 + Duration::from_secs(35);
    dashboard.usage.refresh_at(t11);
    assert!(!dashboard.usage.is_refreshing());
    let (limit_rows, _) = draw_screen(150, 36, &screen, &mut dashboard);
    assert!(
        limit_rows[1..5]
            .join("\n")
            .contains("unknown · process limit reached")
    );

    permits.pop();
    std::fs::write(&gate_file, b"hold").unwrap();
    let _ = std::fs::remove_file(&pid_file);
    dashboard.usage.refresh_at(t11 + Duration::from_secs(35));
    assert!(dashboard.usage.is_refreshing());
    let wait_pid2 = Instant::now() + crate::test_watchdog::TEST_WATCHDOG;
    while !pid_file.exists() && Instant::now() < wait_pid2 {
        std::thread::sleep(Duration::from_millis(10));
    }
    let child_pid2: libc::pid_t = std::fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    drop(dashboard);
    assert!(crate::agy::live_usage::wait_process_gone(child_pid2));
    drop(permits);
}

#[test]
fn display_choice_loads_at_start_and_usage_open_and_ignores_percent_key() {
    let dir = tempfile::tempdir().unwrap();
    assert!(UsageDisplay::Left.save_to(dir.path()));

    let screen = sample_screen();
    let now = SystemTime::now();
    let mut dashboard = dashboard::Dashboard::default();
    dashboard
        .usage
        .set_state_dir(Some(dir.path().to_path_buf()));
    dashboard.usage.load_display();
    dashboard
        .usage
        .set_test_value(Some(Ok(sample_usage(now, 1))));

    let (rows_left, _) = draw_screen(150, 36, &screen, &mut dashboard);
    let band_left = rows_left[1..5].join("\n");
    assert!(band_left.contains("80.0% left"), "{band_left}");

    dashboard.key(key_event(KeyCode::Char('%')), &screen, false);
    assert_eq!(dashboard.usage.display, UsageDisplay::Left);
    assert_eq!(UsageDisplay::load_from(dir.path()), UsageDisplay::Left);

    assert!(UsageDisplay::Used.save_to(dir.path()));
    let (rows_still_left, _) = draw_screen(150, 36, &screen, &mut dashboard);
    assert!(rows_still_left[1..5].join("\n").contains("80.0% left"));

    dashboard.key(key_event(KeyCode::Char('u')), &screen, false);
    assert!(dashboard.usage_open);
    assert_eq!(dashboard.usage.display, UsageDisplay::Used);
    let (usage_rows, _) = draw_screen(150, 36, &screen, &mut dashboard);
    let usage_text = usage_rows.join("\n");
    assert!(usage_text.contains("20.0%"), "{usage_text}");
    assert!(!usage_text.contains("left"), "{usage_text}");

    dashboard.key(key_event(KeyCode::Char('%')), &screen, false);
    assert_eq!(dashboard.usage.display, UsageDisplay::Used);

    dashboard.key(key_event(KeyCode::Esc), &screen, false);
    let (rows_used, _) = draw_screen(150, 36, &screen, &mut dashboard);
    assert!(rows_used[1..5].join("\n").contains("20.0%"));
    assert!(!rows_used[1..5].join("\n").contains("left"));
}

#[path = "agy_bridge_cards_input_tests.rs"]
mod input_tests;

#[path = "agy_bridge_chips_tests.rs"]
mod chips_tests;
