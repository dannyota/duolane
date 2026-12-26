use super::*;
use crate::tui::{self, *};
use crossterm::event::{KeyEvent, MouseButton, MouseEvent, MouseEventKind};
use std::os::unix::fs::PermissionsExt;

#[test]
fn profile_text_drag_does_not_focus_and_click_focuses_on_release() {
    let state = crate::monitor::mock_state().into();
    let mut accounts = Accounts::new(false);
    accounts.local = true;
    accounts.names = vec!["first".into(), "second".into()];
    accounts.identities.insert("first".into(), "one".into());
    accounts.identities.insert("second".into(), "two".into());
    let mut app = crate::tui::mouse_tests::app_for_accounts_test(accounts);
    let mut targets = MouseTargets::default();
    tui::tests::draw(160, 30, |frame| {
        targets = tui::render(frame, &mut app, &state)
    });
    let at = app.accounts.rows;
    let event = MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: at.x + 2,
        row: at.y + 1,
        modifiers: KeyModifiers::NONE,
    };
    app.handle_mouse(event, &state, &targets);
    assert_eq!(app.accounts.focus, 0);
    app.handle_mouse(
        MouseEvent {
            kind: MouseEventKind::Drag(MouseButton::Left),
            column: event.column + 1,
            ..event
        },
        &state,
        &targets,
    );
    app.handle_mouse(
        MouseEvent {
            kind: MouseEventKind::Up(MouseButton::Left),
            column: event.column + 1,
            ..event
        },
        &state,
        &targets,
    );
    assert_eq!(app.accounts.focus, 0);
    assert_eq!(app.active_resize.selection.pending.as_deref(), Some(" s"));
    app.handle_mouse(event, &state, &targets);
    app.handle_mouse(
        MouseEvent {
            kind: MouseEventKind::Up(MouseButton::Left),
            ..event
        },
        &state,
        &targets,
    );
    assert_eq!(app.accounts.focus, 1);
}

#[test]
fn recreated_profile_does_not_receive_deferred_click() {
    let state = crate::monitor::mock_state().into();
    let mut accounts = Accounts::new(false);
    accounts.local = true;
    accounts.names = vec!["first".into(), "second".into()];
    accounts
        .identities
        .insert("second".into(), "original".into());
    let mut app = crate::tui::mouse_tests::app_for_accounts_test(accounts);
    let mut targets = MouseTargets::default();
    tui::tests::draw(160, 30, |frame| {
        targets = tui::render(frame, &mut app, &state)
    });
    let at = app.accounts.rows;
    let event = MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: at.x + 2,
        row: at.y + 1,
        modifiers: KeyModifiers::NONE,
    };
    app.handle_mouse(event, &state, &targets);
    app.accounts
        .identities
        .insert("second".into(), "replacement".into());
    tui::tests::draw(160, 30, |frame| {
        targets = tui::render(frame, &mut app, &state)
    });
    app.handle_mouse(
        MouseEvent {
            kind: MouseEventKind::Up(MouseButton::Left),
            ..event
        },
        &state,
        &targets,
    );
    assert_eq!(app.accounts.focus, 0);
    assert!(app.active_resize.selection.pending.is_none());
}

#[test]
fn dragging_visible_email_copies_rendered_text_without_changing_focus() {
    let state = crate::monitor::mock_state().into();
    let mut accounts = Accounts::new(false);
    accounts.local = true;
    accounts.names = vec!["first".into(), "second".into()];
    accounts.identities.insert("first".into(), "test".into());
    accounts.identities.insert("second".into(), "test".into());
    accounts
        .details
        .set_checked(crate::claude_accounts::profile_state::Roster::from_status(
            &[
                (
                    "first",
                    r#"{"loggedIn":true,"email":"first@example.test","orgId":"org"}"#,
                ),
                (
                    "second",
                    r#"{"loggedIn":true,"email":"toy@example.test","orgId":"org"}"#,
                ),
            ],
        ));
    let mut app = crate::tui::mouse_tests::app_for_accounts_test(accounts);
    let mut targets = MouseTargets::default();
    let screen = tui::tests::draw(220, 30, |frame| {
        targets = tui::render(frame, &mut app, &state)
    });
    let (column, row) = tui::tests::placeholder_position(&screen, "toy@example.test").unwrap();
    let event = MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column,
        row,
        modifiers: KeyModifiers::NONE,
    };
    app.handle_mouse(event, &state, &targets);
    app.handle_mouse(
        MouseEvent {
            kind: MouseEventKind::Drag(MouseButton::Left),
            column: column + 15,
            ..event
        },
        &state,
        &targets,
    );
    app.handle_mouse(
        MouseEvent {
            kind: MouseEventKind::Up(MouseButton::Left),
            column: column + 15,
            ..event
        },
        &state,
        &targets,
    );
    assert_eq!(app.accounts.focus, 0);
    assert_eq!(
        app.active_resize.selection.pending.as_deref(),
        Some("toy@example.test")
    );
}

#[test]
fn focus_loss_cancels_drag_and_late_release() {
    let state = crate::monitor::mock_state().into();
    let mut app = crate::tui::mouse_tests::app_for_accounts_test(Accounts::new(false));
    let mut targets = MouseTargets::default();
    let screen = tui::tests::draw(120, 30, |frame| {
        targets = tui::render(frame, &mut app, &state)
    });
    let (column, row) =
        tui::tests::placeholder_position(&screen, "Claude profiles: Unknown").unwrap();
    let event = MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column,
        row,
        modifiers: KeyModifiers::NONE,
    };
    app.handle_mouse(event, &state, &targets);
    app.handle_mouse(
        MouseEvent {
            kind: MouseEventKind::Drag(MouseButton::Left),
            column: column + 2,
            ..event
        },
        &state,
        &targets,
    );
    app.handle_terminal_change(&crossterm::event::Event::FocusLost);
    app.handle_terminal_change(&crossterm::event::Event::FocusGained);
    app.handle_mouse(
        MouseEvent {
            kind: MouseEventKind::Up(MouseButton::Left),
            column: column + 2,
            ..event
        },
        &state,
        &targets,
    );
    assert!(app.active_resize.selection.pending.is_none());
    assert!(app.active_resize.selection.selection.region().is_none());
}

#[test]
fn provider_text_drag_does_not_focus_and_click_focuses_on_release() {
    let state = crate::monitor::mock_state().into();
    let mut accounts = Accounts::new(false);
    accounts.local = true;
    accounts.names = vec!["first".into()];
    let mut app = crate::tui::mouse_tests::app_for_accounts_test(accounts);
    let mut targets = MouseTargets::default();
    tui::tests::draw(100, 30, |frame| {
        targets = tui::render(frame, &mut app, &state)
    });
    let rect = app
        .accounts
        .subscription
        .inner(ratatui::layout::Margin::new(1, 1));
    let event = MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: rect.x,
        row: rect.y,
        modifiers: KeyModifiers::NONE,
    };
    app.handle_mouse(event, &state, &targets);
    app.handle_mouse(
        MouseEvent {
            kind: MouseEventKind::Drag(MouseButton::Left),
            column: event.column + 1,
            ..event
        },
        &state,
        &targets,
    );
    app.handle_mouse(
        MouseEvent {
            kind: MouseEventKind::Up(MouseButton::Left),
            column: event.column + 1,
            ..event
        },
        &state,
        &targets,
    );
    assert_eq!(app.accounts.focus, 0);
    app.handle_mouse(event, &state, &targets);
    app.handle_mouse(
        MouseEvent {
            kind: MouseEventKind::Up(MouseButton::Left),
            ..event
        },
        &state,
        &targets,
    );
    assert_eq!(app.accounts.focus, 1);
}

#[test]
fn stacked_usage_regions_exclude_buttons_and_disappear_under_dialogs() {
    let state = crate::monitor::mock_state().into();
    let mut accounts = Accounts::new(false);
    accounts.local = true;
    accounts.names = vec!["first".into()];
    accounts.identities.insert("first".into(), "test".into());
    let mut app = crate::tui::mouse_tests::app_for_accounts_test(accounts);
    let mut targets = MouseTargets::default();
    tui::tests::draw(100, 30, |frame| {
        targets = tui::render(frame, &mut app, &state)
    });
    for (index, first) in targets.selection.iter().enumerate() {
        for second in targets.selection.iter().skip(index + 1) {
            assert!(
                first
                    .region
                    .area
                    .intersection(second.region.area)
                    .is_empty()
            );
        }
    }
    assert!(targets.selection.len() >= 3);
    app.show_help = true;
    tui::tests::draw(100, 30, |frame| {
        targets = tui::render(frame, &mut app, &state)
    });
    assert!(targets.selection.is_empty());
}

#[test]
#[ignore]
fn confirmation_event_probe() {
    let config = std::path::PathBuf::from(std::env::var_os("DUOLANE_CONFIG_DIR").unwrap());
    let profile = config.join("claude-accounts/backup");
    std::fs::create_dir_all(&profile).unwrap();
    for path in [&config, &config.join("claude-accounts"), &profile] {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let marker = profile.join(".duolane-ready");
    std::fs::write(&marker, b"ready\n").unwrap();
    std::fs::set_permissions(marker, std::fs::Permissions::from_mode(0o600)).unwrap();
    let state = crate::monitor::mock_state().into();
    let mut accounts = Accounts::new(true);
    accounts.enter();
    accounts.focus = 1;
    let mut app = MonitorApp {
        accounts,
        usage_open: true,
        listen_url: String::new(),
        setup_text: String::new(),
        show_setup: false,
        show_help: false,
        detail: None,
        focus: FocusPane::Sessions,
        selected: 0,
        recent_selected: 0,
        request_filter: Default::default(),
        drawer_open: true,
        active_resize: Default::default(),
        tick: 0,
        phase: MonitorPhase::Running,
        shutdown: None,
        shutdown_complete: None,
    };
    let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
    app.handle_key(key(KeyCode::Enter), &state);
    let mut targets = MouseTargets::default();
    let screen = tui::tests::draw(80, 24, |frame| {
        targets = tui::render(frame, &mut app, &state)
    });
    let text = tui::tests::buffer_text(&screen);
    if std::env::var_os("CLAUDE_CONFIG_DIR").is_some() {
        assert!(!app.accounts.confirming());
        assert!(!text.contains("Select profile?"));
        assert!(text.contains("CLAUDE_CONFIG_DIR overrides selection"));
        println!("PROBE_COMPLETE");
        return;
    }
    assert!(text.contains("Select profile?"));
    assert!(!text.contains("CLAUDE_CONFIG_DIR"));
    for label in ["Esc back", "?"] {
        let (column, row) = tui::tests::placeholder_position(&screen, label).unwrap();
        app.handle_mouse(
            MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column,
                row,
                modifiers: KeyModifiers::NONE,
            },
            &state,
            &targets,
        );
    }
    assert!(app.usage_open && !app.show_help && app.accounts.confirming());
    app.handle_key(key(KeyCode::Esc), &state);
    assert!(app.usage_open && !app.accounts.confirming());
    app.handle_key(key(KeyCode::Esc), &state);
    assert!(!app.usage_open && !app.accounts.confirming());
    app.handle_key(key(KeyCode::Char('u')), &state);
    app.accounts.focus = 1;
    app.handle_key(key(KeyCode::Enter), &state);
    app.handle_key(key(KeyCode::Esc), &state);
    assert!(!app.accounts.confirming());
    assert_eq!(
        crate::claude_accounts::monitor_roster().unwrap().selected,
        "default"
    );
    app.handle_key(key(KeyCode::Enter), &state);
    tui::tests::draw(80, 24, |frame| tui::render(frame, &mut app, &state));
    app.handle_key_sized(key(KeyCode::Enter), &state, (79, 24), (80, 24));
    assert!(app.accounts.confirming());
    assert_eq!(
        crate::claude_accounts::monitor_roster().unwrap().selected,
        "default"
    );
    app.handle_key_sized(key(KeyCode::Enter), &state, (80, 24), (80, 24));
    assert_eq!(
        crate::claude_accounts::monitor_roster().unwrap().selected,
        "backup"
    );
    println!("PROBE_COMPLETE");
}

#[test]
fn confirmation_keys_and_clicks_work_at_80_by_24() {
    let root = tempfile::tempdir().unwrap();
    let bin = root.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .env_clear()
        .env("HOME", root.path())
        .env("TMPDIR", root.path())
        .env("PATH", &bin)
        .args([
            "--exact",
            "--ignored",
            "tui::accounts::event_tests::confirmation_event_probe",
        ])
        .arg("--nocapture")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "probe failed ({:?}): stderr={}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("PROBE_COMPLETE"),
        "missing PROBE_COMPLETE: stdout={}",
        String::from_utf8_lossy(&output.stdout)
    );
}
#[test]
fn environment_override_prevents_confirmation() {
    let root = tempfile::tempdir().unwrap();
    let bin = root.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .env_clear()
        .env("TEST_ENV_SCRUBBED", "1")
        .env("DUOLANE_CONFIG_DIR", root.path().join("config"))
        .env("HOME", root.path())
        .env("TMPDIR", root.path())
        .env("PATH", &bin)
        .env("CLAUDE_CONFIG_DIR", root.path().join("override"))
        .args([
            "--exact",
            "--ignored",
            "tui::accounts::event_tests::confirmation_event_probe",
            "--nocapture",
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "probe failed ({:?}): stderr={}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("PROBE_COMPLETE"),
        "missing PROBE_COMPLETE: stdout={}",
        String::from_utf8_lossy(&output.stdout)
    );
}
