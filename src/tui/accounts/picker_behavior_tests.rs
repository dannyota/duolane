use super::super::*;
use super::{accounts, press};
use crossterm::event::{KeyCode, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use std::process::Command;
use std::sync::{Arc, Mutex};

struct RestoreConfigDir(Option<std::ffi::OsString>);

impl Drop for RestoreConfigDir {
    fn drop(&mut self) {
        unsafe {
            match &self.0 {
                Some(value) => std::env::set_var("DUOLANE_CONFIG_DIR", value),
                None => std::env::remove_var("DUOLANE_CONFIG_DIR"),
            }
        }
    }
}

#[test]
#[ignore]
fn real_store_switcher_probe() {
    let Some(config) = std::env::var_os("TEST_CONFIG") else {
        return;
    };
    let _restore = RestoreConfigDir(std::env::var_os("DUOLANE_CONFIG_DIR"));
    unsafe {
        std::env::set_var("DUOLANE_CONFIG_DIR", &config);
    }
    let config = std::path::PathBuf::from(config);
    let store = |name: &str| {
        let dir = crate::account_store::store::checked_dir(
            &config.join("claude-accounts").join(name),
            true,
        )
        .unwrap()
        .unwrap();
        crate::account_store::store::private_replace(&dir, ".duolane-ready", b"ready\n").unwrap();
    };
    let selector = crate::account_store::store::checked_dir(&config.join("claude-accounts"), true)
        .unwrap()
        .unwrap();
    store("backup");

    let state: crate::monitor::snapshot::MonitorSnapshot = crate::monitor::mock_state().into();
    let mut app = crate::tui::mouse_tests::app_for_accounts_test(Accounts::new(true));
    app.usage_open = false;
    app.accounts.enter();
    assert_eq!(app.accounts.names, ["default", "backup"]);
    assert_eq!(app.accounts.selected, "default");

    store("work");
    crate::account_store::store::private_replace(&selector, ".selected", b"backup\n").unwrap();
    press(&mut app, KeyCode::Char('n'));
    assert!(app.accounts.picker_open());
    assert_eq!(app.accounts.names, ["default", "backup", "work"]);
    assert_eq!(app.accounts.selected, "backup");

    let mut targets = crate::tui::MouseTargets::default();
    let buffer = crate::tui::tests::draw(100, 24, |frame| {
        targets = crate::tui::render(frame, &mut app, &state);
    });
    let text = crate::tui::tests::buffer_text(&buffer);
    assert!(text.contains("✓ backup") && text.contains("work"));
    let work_row = app
        .accounts
        .picker
        .as_ref()
        .unwrap()
        .rows
        .iter()
        .find(|(_, name)| name == "work")
        .unwrap()
        .0;
    let click = MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: work_row.x + 2,
        row: work_row.y,
        modifiers: KeyModifiers::NONE,
    };
    app.handle_mouse(click, &state, &targets);
    assert!(!app.accounts.picker_open());
    assert_eq!(app.accounts.selected, "work");
    assert_eq!(
        std::fs::read_to_string(config.join("claude-accounts/.selected")).unwrap(),
        "work\n"
    );
    assert!(
        app.accounts
            .note_line(None)
            .to_string()
            .contains("work saved for the next launch")
    );

    press(&mut app, KeyCode::Char('n'));
    assert!(app.accounts.picker_open());
    press(&mut app, KeyCode::Esc);
    assert!(!app.accounts.picker_open());
    press(&mut app, KeyCode::Char('u'));
    assert!(
        app.accounts
            .note_line(None)
            .to_string()
            .contains("work saved for the next launch")
    );

    press(&mut app, KeyCode::Char('n'));
    assert!(app.accounts.picker_open());
    crate::account_store::store::private_replace(&selector, ".selected", b"default\n").unwrap();
    while app.accounts.picker_focus_name() != Some("work") {
        press(&mut app, KeyCode::Down);
    }
    press(&mut app, KeyCode::Enter);
    assert!(!app.accounts.picker_open());
    assert_eq!(
        std::fs::read_to_string(config.join("claude-accounts/.selected")).unwrap(),
        "default\n"
    );
    assert!(
        app.accounts
            .note_line(None)
            .to_string()
            .contains(SELECTION_REFUSED)
    );
    app.accounts.shutdown();
}

#[test]
fn real_store_row_click_saves_refuses_stale_and_reloads_on_overview() {
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("config");
    assert!(
        Command::new(std::env::current_exe().unwrap())
            .env_clear()
            .env("HOME", root.path())
            .env("PATH", root.path())
            .env("TEST_CONFIG", &config)
            .args([
                "--exact",
                "--ignored",
                "tui::accounts::picker_tests::behavior::real_store_switcher_probe",
            ])
            .status()
            .unwrap()
            .success()
    );
}

#[test]
fn focus_by_name_survives_roster_changes_and_closes_when_removed() {
    let shared = Arc::new(Mutex::new((
        vec!["default".to_owned(), "work".to_owned()],
        "default".to_owned(),
    )));
    let reader = shared.clone();
    let mut accounts = Accounts::new(true);
    accounts.names = vec!["default".into(), "work".into()];
    accounts.selected = "default".into();
    accounts.test_roster = quick::TestRoster::Custom(Box::new(move || {
        let (names, selected) = reader.lock().unwrap().clone();
        let identities = [("work".to_owned(), "identity-work".to_owned())];
        Ok((names, identities.into(), selected, false))
    }));
    accounts.read_details();
    let mut app = crate::tui::mouse_tests::app_for_accounts_test(accounts);
    app.usage_open = false;
    press(&mut app, KeyCode::Char('n'));
    assert_eq!(app.accounts.picker_focus_name(), Some("work"));

    shared.lock().unwrap().0 = vec!["default".into(), "alpha".into(), "work".into()];
    press(&mut app, KeyCode::Char('l'));
    assert!(app.usage_open && !app.accounts.picker_open());
    assert_eq!(app.accounts.focus, 2);
    assert!(app.accounts.confirming());
    let confirm = crate::tui::tests::buffer_text(&crate::tui::tests::draw(80, 24, |frame| {
        app.accounts.render_action(frame, frame.area());
    }));
    assert!(confirm.contains("work") && !confirm.contains("alpha"));
    app.accounts.cancel();

    press(&mut app, KeyCode::Char('n'));
    while app.accounts.picker_focus_name() != Some("work") {
        press(&mut app, KeyCode::Down);
    }
    shared.lock().unwrap().0 = vec!["default".into(), "work".into()];
    app.accounts.reload();
    assert!(app.accounts.picker_open());
    assert_eq!(app.accounts.picker_focus_name(), Some("work"));
    let saved_name = Arc::new(Mutex::new(String::new()));
    let capture = saved_name.clone();
    app.accounts.use_focused_with("work", move |name, _| {
        *capture.lock().unwrap() = name.to_owned();
        Ok(())
    });
    assert_eq!(saved_name.lock().unwrap().as_str(), "work");

    shared.lock().unwrap().0 = vec!["default".into(), "backup".into(), "work".into()];
    shared.lock().unwrap().1 = "work".into();
    press(&mut app, KeyCode::Char('n'));
    while app.accounts.picker_focus_name() != Some("backup") {
        press(&mut app, KeyCode::Down);
    }
    shared.lock().unwrap().0 = vec!["default".into(), "work".into()];
    app.accounts.reload();
    assert!(!app.accounts.picker_open());
    assert!(
        app.accounts
            .note_line(None)
            .to_string()
            .contains("backup no longer exists")
    );
}

#[test]
fn small_terminal_dimensions_close_switcher_without_panicking() {
    for (names, narrow) in [
        (
            vec!["default".into(), "backup".into(), "work".into()],
            50u16,
        ),
        (vec!["default".into()], 44u16),
    ] {
        for (width, height) in [
            (80, 0),
            (80, 1),
            (80, 2),
            (80, 3),
            (80, 4),
            (80, 5),
            (0, 24),
            (10, 24),
            (narrow, 24),
        ] {
            let mut accounts = Accounts::new(true);
            accounts.test_roster = quick::TestRoster::InMemory;
            accounts.names = names.clone();
            accounts.selected = "default".into();
            accounts.open_picker();
            assert!(accounts.picker_open());
            crate::tui::tests::draw(width, height, |frame| {
                accounts.render_picker(frame, frame.area());
            });
            assert!(!accounts.picker_open());
        }
    }
    let mut accounts = accounts();
    accounts.open_picker();
    crate::tui::tests::draw(51, 6, |frame| {
        accounts.render_picker(frame, frame.area());
    });
    assert!(accounts.picker_open());

    let mut alone = Accounts::new(true);
    alone.test_roster = quick::TestRoster::InMemory;
    alone.names = vec!["default".into()];
    alone.selected = "default".into();
    alone.open_picker();
    crate::tui::tests::draw(45, 6, |frame| {
        alone.render_picker(frame, frame.area());
    });
    assert!(alone.picker_open());
}

#[test]
fn switcher_width_sweep_never_clips_footer_or_5h() {
    let now = std::time::SystemTime::now();
    let mut multi = display_tests::accounts_with_live_names(
        now,
        &["default", "engineering-primary-team"],
        |name| match name {
            "default" => (25, 10),
            _ => (75, 40),
        },
    );
    for width in 20..=120u16 {
        multi.open_picker();
        let text = crate::tui::tests::buffer_text(&crate::tui::tests::draw(width, 24, |frame| {
            multi.render_picker_at(frame, frame.area(), now);
        }));
        assert_eq!(multi.picker_open(), width >= 51);
        if multi.picker_open() {
            assert!(text.contains("Enter use  L sign in  A add  M manage  Esc close"));
            assert!(
                text.contains("25%")
                    && text.contains("10%")
                    && text.contains("75%")
                    && text.contains("40%")
            );
            assert_eq!(multi.picker.as_ref().unwrap().rows.len(), 2);
            assert_eq!(multi.picker.as_ref().unwrap().buttons.len(), 5);
        } else {
            assert!(text.trim().is_empty());
        }
    }
    multi.shutdown();

    let mut alone = Accounts::new(true);
    alone.test_roster = quick::TestRoster::InMemory;
    alone.names = vec!["default".into()];
    alone.selected = "default".into();
    for width in 20..=120u16 {
        alone.open_picker();
        let text = crate::tui::tests::buffer_text(&crate::tui::tests::draw(width, 24, |frame| {
            alone.render_picker(frame, frame.area());
        }));
        assert_eq!(alone.picker_open(), width >= 45);
        if alone.picker_open() {
            assert!(text.contains("Only one profile. Press A to add another."));
            assert!(text.contains("A add  Esc close"));
            assert!(alone.picker.as_ref().unwrap().rows.is_empty());
            assert_eq!(alone.picker.as_ref().unwrap().buttons.len(), 2);
        } else {
            assert!(text.trim().is_empty());
        }
    }
}

#[test]
fn open_picker_falls_back_to_first_profile_when_selected_missing_and_no_target() {
    let mut accounts = Accounts::new(true);
    accounts.test_roster = quick::TestRoster::InMemory;
    accounts.names = vec!["alpha".into(), "beta".into()];
    accounts.selected = "ghost".into();
    accounts.identities = accounts
        .names
        .iter()
        .map(|name| (name.clone(), "test".into()))
        .collect();
    accounts.details.request_with(true, |_| {
        Some(crate::claude_accounts::profile_state::Roster::from_status(
            &[
                ("alpha", r#"{"loggedIn":false}"#),
                ("beta", r#"{"loggedIn":false}"#),
            ],
        ))
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while std::time::Instant::now() < deadline {
        accounts.details.poll();
        if !accounts.details.checking() {
            break;
        }
        std::thread::yield_now();
    }
    accounts.open_picker();
    assert!(accounts.picker_open());
    assert_eq!(accounts.picker_focus_name(), Some("alpha"));
}

#[test]
fn action_results_stay_visible_when_reload_closes_switcher() {
    for (ok, summary, color, expected) in [
        (
            false,
            "permission denied",
            crate::tui::RED,
            "Remove backup: failed, permission denied",
        ),
        (true, "done", crate::tui::GREEN, "Remove backup: done"),
    ] {
        let shared = Arc::new(Mutex::new(vec![
            "default".to_owned(),
            "backup".to_owned(),
            "work".to_owned(),
        ]));
        let reader = shared.clone();
        let mut accounts = Accounts::new(true);
        accounts.names = shared.lock().unwrap().clone();
        accounts.selected = "work".into();
        accounts.test_roster = quick::TestRoster::Custom(Box::new(move || {
            Ok((
                reader.lock().unwrap().clone(),
                Default::default(),
                "work".into(),
                false,
            ))
        }));
        let mut app = crate::tui::mouse_tests::app_for_accounts_test(accounts);
        press(&mut app, KeyCode::Char('n'));
        while app.accounts.picker_focus_name() != Some("backup") {
            press(&mut app, KeyCode::Down);
        }
        shared.lock().unwrap().retain(|name| name != "backup");
        app.accounts.finish(
            "Remove backup",
            &crate::tui::actions::Finished {
                ok,
                warned: false,
                summary: summary.into(),
            },
        );
        assert!(!app.accounts.picker_open());
        let note = app.accounts.note_line(None);
        assert_eq!(note.style.fg, Some(color));
        assert!(note.to_string().contains(expected));
        app.accounts.controls.clear_message();
        assert!(
            !app.accounts
                .note_line(None)
                .to_string()
                .contains("no longer exists")
        );
    }
}

#[test]
fn reload_error_clears_when_store_recovers_and_stays_while_broken() {
    let fail = Arc::new(Mutex::new(true));
    let flag = fail.clone();
    let mut accounts = Accounts::new(true);
    accounts.names = vec!["default".into(), "work".into()];
    accounts.selected = "default".into();
    accounts.test_roster = quick::TestRoster::Custom(Box::new(move || {
        if *flag.lock().unwrap() {
            Err(anyhow::anyhow!("boom"))
        } else {
            Ok((
                vec!["default".into(), "work".into()],
                Default::default(),
                "default".into(),
                false,
            ))
        }
    }));
    let mut app = crate::tui::mouse_tests::app_for_accounts_test(accounts);
    app.usage_open = false;
    press(&mut app, KeyCode::Char('n'));
    assert!(!app.accounts.picker_open());

    app.accounts.open();
    assert!(
        app.accounts
            .note_line(None)
            .to_string()
            .contains("Unable to load local profiles")
    );

    *fail.lock().unwrap() = false;
    app.accounts.open();
    assert_eq!(app.accounts.names, ["default", "work"]);
    assert!(
        !app.accounts
            .note_line(None)
            .to_string()
            .contains("Unable to load local profiles")
    );
}

#[test]
fn keys_under_help_or_setup_do_not_reach_switcher() {
    let mut app = crate::tui::mouse_tests::app_for_accounts_test(accounts());
    let (tx, _rx) = tokio::sync::oneshot::channel();
    app.shutdown = Some(tx);
    app.usage_open = false;
    press(&mut app, KeyCode::Char('n'));
    assert!(app.accounts.picker_open());
    let focused = app.accounts.picker_focus_name().unwrap().to_owned();

    app.show_setup = true;
    press(&mut app, KeyCode::Down);
    assert_eq!(app.accounts.picker_focus_name(), Some(focused.as_str()));
    press(&mut app, KeyCode::Enter);
    assert!(app.accounts.picker_open());
    assert_eq!(app.accounts.selected, "work");
    press(&mut app, KeyCode::Esc);
    assert!(!app.show_setup);
    assert!(app.accounts.picker_open());

    app.show_help = true;
    press(&mut app, KeyCode::Enter);
    assert!(app.accounts.picker_open());
    assert_eq!(app.accounts.selected, "work");
    press(&mut app, KeyCode::Esc);
    assert!(!app.show_help);
    assert!(app.accounts.picker_open());
}

#[test]
fn n_under_override_changes_nothing() {
    let mut accounts = accounts();
    accounts.finish(
        "Remove old",
        &crate::tui::actions::Finished {
            ok: true,
            warned: false,
            summary: "done".into(),
        },
    );
    accounts.status = "prior status".into();
    let mut app = crate::tui::mouse_tests::app_for_accounts_test(accounts);
    press(&mut app, KeyCode::Char('%'));
    let notice = app.accounts.display_notice.clone();
    let action_msg = app.accounts.controls.message();
    let status = app.accounts.status.clone();
    assert!(notice.is_some() && action_msg.is_some());

    app.accounts.overridden = true;
    press(&mut app, KeyCode::Char('n'));
    assert!(!app.accounts.picker_open());
    assert_eq!(app.accounts.display_notice, notice);
    assert_eq!(app.accounts.controls.message(), action_msg);
    assert_eq!(app.accounts.status, status);
}

#[test]
fn expired_profile_stays_in_main_list_with_expired_label_and_is_skipped() {
    let now = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
    let mut accounts = Accounts::new(true);
    accounts.test_roster = quick::TestRoster::InMemory;
    accounts.names = vec![
        "default".into(),
        "expired_p".into(),
        "out_p".into(),
        "fresh_p".into(),
    ];
    accounts.selected = "default".into();
    accounts.identities = accounts
        .names
        .iter()
        .map(|name| {
            (
                name.clone(),
                if name == "default" {
                    "default".into()
                } else {
                    "test".into()
                },
            )
        })
        .collect();
    accounts.details.request_with(true, |_| {
        Some(crate::claude_accounts::profile_state::Roster::from_status(
            &[
                (
                    "default",
                    r#"{"loggedIn":true,"email":"def@example.com","orgId":"org1"}"#,
                ),
                (
                    "expired_p",
                    r#"{"loggedIn":true,"email":"exp@example.com","orgId":"org2","loginExpiresAt":"2020-01-01T00:00:00Z"}"#,
                ),
                ("out_p", r#"{"loggedIn":false}"#),
                (
                    "fresh_p",
                    r#"{"loggedIn":true,"email":"fresh@example.com","orgId":"org3"}"#,
                ),
            ],
        ))
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while std::time::Instant::now() < deadline {
        accounts.details.poll();
        if !accounts.details.checking() {
            break;
        }
        std::thread::yield_now();
    }
    assert!(!accounts.details.checking());
    accounts.open_picker();
    assert_eq!(accounts.picker_focus_name(), Some("fresh_p"));
    accounts.picker_key(KeyCode::Char('n'));
    assert_eq!(accounts.picker_focus_name(), Some("fresh_p"));

    let buffer = crate::tui::tests::draw(100, 24, |frame| {
        accounts.render_picker_at(frame, frame.area(), now);
    });
    let text = crate::tui::tests::buffer_text(&buffer);
    let lines: Vec<&str> = text.lines().collect();
    let exp_idx = lines.iter().position(|l| l.contains("expired_p")).unwrap();
    let heading_idx = lines.iter().position(|l| l.contains("Signed out")).unwrap();
    let out_idx = lines.iter().position(|l| l.contains("out_p")).unwrap();
    assert!(exp_idx < heading_idx && heading_idx < out_idx);
    assert!(
        lines[exp_idx].contains("exp@example.com")
            && lines[exp_idx].contains("expired")
            && !lines[exp_idx].contains("not signed in")
    );
    assert!(lines[out_idx].contains("not signed in"));

    let exp_y = exp_idx as u16;
    let exp_x = (0..buffer.area.width)
        .find(|&x| {
            (x..x.saturating_add(7).min(buffer.area.width))
                .map(|col| buffer[(col, exp_y)].symbol())
                .collect::<String>()
                == "expired"
                && x > 35
        })
        .unwrap();
    assert_eq!(buffer[(exp_x, exp_y)].fg, crate::tui::RED);
}

#[test]
fn chip_visibility_click_no_fresh_window_q_and_outside_click() {
    let state: crate::monitor::snapshot::MonitorSnapshot = crate::monitor::mock_state().into();
    let read_only = Accounts::new(false);
    assert!(read_only.chip().is_none());

    let mut overridden = accounts();
    overridden.overridden = true;
    assert!(overridden.chip().is_none());

    let mut app = crate::tui::mouse_tests::app_for_accounts_test(accounts());
    let (tx, _rx) = tokio::sync::oneshot::channel();
    app.shutdown = Some(tx);
    app.usage_open = false;
    let mut targets = crate::tui::MouseTargets::default();
    let buffer = crate::tui::tests::draw(120, 24, |frame| {
        targets = crate::tui::render(frame, &mut app, &state);
    });
    let header_line: String = (0..buffer.area.width)
        .map(|x| buffer[(x, 0)].symbol())
        .collect();
    assert!(header_line.contains("● Claude work"));
    assert!(
        !header_line.contains("5h")
            && !header_line.contains("week")
            && !header_line.contains('%')
            && !header_line.contains("Unknown")
    );

    let chip_rect = targets
        .keys
        .iter()
        .find(|(rect, code)| rect.y == 0 && *code == KeyCode::Char('n'))
        .unwrap()
        .0;
    app.handle_mouse(
        MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: chip_rect.x + 2,
            row: chip_rect.y,
            modifiers: KeyModifiers::NONE,
        },
        &state,
        &targets,
    );
    assert!(app.accounts.picker_open());

    crate::tui::tests::draw(120, 24, |frame| {
        targets = crate::tui::render(frame, &mut app, &state);
    });
    let usage_hint = targets
        .keys
        .iter()
        .find(|(_, code)| *code == KeyCode::Char('u'))
        .unwrap()
        .0;
    app.handle_mouse(
        MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: usage_hint.x,
            row: usage_hint.y,
            modifiers: KeyModifiers::NONE,
        },
        &state,
        &targets,
    );
    assert!(app.accounts.picker_open());
    assert!(!app.usage_open);

    assert!(
        app.handle_key(
            crossterm::event::KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE),
            &state
        )
        .is_none()
    );
    assert!(!app.accounts.picker_open());
    assert_eq!(app.phase, crate::tui::MonitorPhase::Running);

    press(&mut app, KeyCode::Char('q'));
    assert_eq!(app.phase, crate::tui::MonitorPhase::ConfirmingShutdown);
}
