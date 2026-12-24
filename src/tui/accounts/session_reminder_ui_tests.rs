use super::*;
use crate::claude_accounts::limits::{Limits, Window};
use crate::claude_accounts::live_usage::LiveAccount;
use crate::tui::{DetailSelection, DetailView, UiSession};

#[test]
fn d_in_overlay_and_esc_on_overview_dismiss_reminder() {
    let (_root, state_dir) = temp_state();
    let (_d1, _l1) = live_launch(&state_dir, LAUNCH_1, Some("work"), Some(UUID_A));
    let snap = snapshot_sessions(&[(Some(UUID_A), Some("/p/duolane"), T0 - 120)]);
    let roster = Arc::new(Mutex::new(make_roster(
        &["work", "personal"],
        "personal",
        false,
    )));
    let mut app = build_app(&["work", "personal"], "work", &state_dir, roster);
    set_verified_accounts(
        &mut app,
        &[
            ("work", "work@example.com"),
            ("personal", "personal@example.com"),
        ],
    );

    app.accounts.use_focused_with("personal", |_, _| Ok(()));
    wait_reminder(&mut app);
    assert!(app.accounts.has_session_reminder());

    app.handle_key(key(KeyCode::Char('o')), &snap);
    draw_frame(&mut app, &snap, 100, 24, T0, None);
    app.handle_key(key(KeyCode::Char('q')), &snap);
    assert!(!app.accounts.reminder_open());
    assert!(app.accounts.has_session_reminder());
    assert_eq!(app.phase, MonitorPhase::Running);

    app.handle_key(key(KeyCode::Char('o')), &snap);
    let (_, targets) = draw_frame(&mut app, &snap, 100, 24, T0, None);
    let close_rect = app
        .accounts
        .reminder_drawn_buttons()
        .into_iter()
        .find(|(_, code)| *code == KeyCode::Esc)
        .unwrap()
        .0;
    app.handle_mouse_sized(
        click(close_rect.x + 1, close_rect.y),
        &snap,
        &targets,
        (100, 24),
    );
    assert!(!app.accounts.reminder_open());
    assert!(app.accounts.has_session_reminder());

    app.handle_key(key(KeyCode::Char('o')), &snap);
    draw_frame(&mut app, &snap, 100, 24, T0, None);
    app.handle_key(key(KeyCode::Char('d')), &snap);
    assert!(!app.accounts.reminder_open());
    assert!(!app.accounts.has_session_reminder());

    app.accounts.selected = "work".into();
    app.accounts.use_focused_with("personal", |_, _| Ok(()));
    wait_reminder(&mut app);
    assert!(app.accounts.has_session_reminder());
    app.handle_key(key(KeyCode::Char('o')), &snap);
    let (_, targets) = draw_frame(&mut app, &snap, 100, 24, T0, None);
    let dismiss_rect = app
        .accounts
        .reminder_drawn_buttons()
        .into_iter()
        .find(|(_, code)| *code == KeyCode::Char('d'))
        .unwrap()
        .0;
    app.handle_mouse_sized(
        click(dismiss_rect.x + 3, dismiss_rect.y),
        &snap,
        &targets,
        (100, 24),
    );
    assert!(!app.accounts.reminder_open());
    assert!(!app.accounts.has_session_reminder());

    app.accounts.selected = "work".into();
    app.accounts.use_focused_with("personal", |_, _| Ok(()));
    wait_reminder(&mut app);
    assert!(app.accounts.has_session_reminder());

    app.handle_key(key(KeyCode::Char('q')), &snap);
    assert_eq!(app.phase, MonitorPhase::ConfirmingShutdown);
    let (shutdown_ov, _) = draw_frame(&mut app, &snap, 100, 24, T0, None);
    assert!(!footer_line(&shutdown_ov).contains("1 session still on work"));
    app.handle_key(key(KeyCode::Char('n')), &snap);
    assert_eq!(app.phase, MonitorPhase::Running);
    assert!(app.accounts.has_session_reminder());

    draw_frame(&mut app, &snap, 100, 24, T0, Some("offline"));
    app.handle_key(key(KeyCode::Esc), &snap);
    assert!(app.accounts.has_session_reminder());

    app.detail = Some(DetailView::Session(DetailSelection::Pinned(Some(
        UUID_A.to_owned(),
    ))));
    draw_frame(&mut app, &snap, 100, 24, T0, None);
    app.handle_key(key(KeyCode::Esc), &snap);
    assert!(app.detail.is_none());
    assert!(app.accounts.has_session_reminder());

    let limited_account = LiveAccount {
        email: "personal@example.com".into(),
        organization: "org".into(),
    };
    app.accounts
        .notices
        .seed_test_episode(limited_account, T0 + 3600);
    app.usage_open = true;
    let (usage_limit, _) = draw_frame(&mut app, &snap, 100, 24, T0, None);
    let usage_limit_text = buffer_text(&usage_limit);
    assert!(usage_limit_text.contains("! personal limited"));
    assert!(!usage_limit_text.contains("1 session still on work"));
    app.usage_open = false;

    let (ov_limit, _) = draw_frame(&mut app, &snap, 100, 24, T0, None);
    assert!(footer_line(&ov_limit).contains("personal limited"));
    app.handle_key(key(KeyCode::Esc), &snap);
    assert!(app.accounts.has_session_reminder());

    let (ov_rem, _) = draw_frame(&mut app, &snap, 100, 24, T0, None);
    assert!(footer_line(&ov_rem).contains("1 session still on work"));

    app.usage_open = true;
    draw_frame(&mut app, &snap, 100, 24, T0, None);
    app.handle_key(key(KeyCode::Esc), &snap);
    assert!(!app.usage_open);
    assert!(app.accounts.has_session_reminder());

    draw_frame(&mut app, &snap, 100, 24, T0, None);
    app.handle_key(key(KeyCode::Esc), &snap);
    assert!(!app.accounts.has_session_reminder());
}

#[test]
fn session_switch_reminder_setting_defaults_on_disables_via_config_or_env_and_rejects_bad_type() {
    let _guard = crate::config::tests::ENV_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let config = tempfile::TempDir::new().unwrap();
    let _env = crate::config::tests::isolated_env(&config);
    let path = config.path().join("config.json");

    assert!(crate::config::monitor_session_switch_reminder());
    assert!(
        !crate::config::config_override_summary_lines(&crate::config::load_config())
            .iter()
            .any(|line| line.contains("sessionSwitchReminder"))
    );

    std::fs::write(&path, r#"{"monitor":{"sessionSwitchReminder":false}}"#).unwrap();
    assert!(crate::config::check_config_file().is_ok());
    assert!(!crate::config::monitor_session_switch_reminder());
    assert!(
        crate::config::config_override_summary_lines(&crate::config::load_config())
            .contains(&"monitor.sessionSwitchReminder: false".to_string())
    );

    for (raw, expected) in [
        ("1", true),
        (" true ", true),
        ("YES", true),
        ("On", true),
        ("0", false),
        (" FALSE ", false),
        ("no", false),
        ("Off", false),
    ] {
        let _flag =
            crate::config::tests::EnvGuard::set("DUOLANE_MONITOR_SESSION_SWITCH_REMINDER", raw);
        assert_eq!(crate::config::monitor_session_switch_reminder(), expected);
        assert!(
            crate::config::config_override_summary_lines(&crate::config::load_config())
                .contains(&format!("monitor.sessionSwitchReminder (env): {expected}"))
        );
    }

    {
        let _flag =
            crate::config::tests::EnvGuard::set("DUOLANE_MONITOR_SESSION_SWITCH_REMINDER", "maybe");
        assert!(!crate::config::monitor_session_switch_reminder());
        assert!(
            crate::config::config_override_summary_lines(&crate::config::load_config())
                .contains(&"monitor.sessionSwitchReminder: false".to_string())
        );
    }

    std::fs::remove_file(&path).unwrap();
    {
        let _flag =
            crate::config::tests::EnvGuard::set("DUOLANE_MONITOR_SESSION_SWITCH_REMINDER", "maybe");
        assert!(crate::config::monitor_session_switch_reminder());
    }

    for bad in [
        r#"{"monitor":{"sessionSwitchReminder":"false"}}"#,
        r#"{"monitor":{"sessionSwitchReminder":0}}"#,
        r#"{"monitor":false}"#,
    ] {
        std::fs::write(&path, bad).unwrap();
        assert!(crate::config::check_config_file().is_err(), "{bad}");
    }

    std::fs::write(&path, r#"{"monitor":{"sessionSwitchReminder":false}}"#).unwrap();
    let (_root, state_dir) = temp_state();
    let (_d1, _l1) = live_launch(&state_dir, LAUNCH_1, Some("work"), Some(UUID_A));
    let mut accounts = Accounts::new(true);
    assert!(!accounts.reminder_enabled());
    std::fs::write(&path, r#"{"monitor":{"sessionSwitchReminder":true}}"#).unwrap();
    assert!(!accounts.reminder_enabled());

    accounts.test_roster = crate::tui::accounts::quick::TestRoster::InMemory;
    accounts.names = vec!["work".into(), "personal".into()];
    accounts.selected = "work".into();
    accounts.identities = BTreeMap::from([
        ("work".into(), "test".into()),
        ("personal".into(), "test".into()),
    ]);
    accounts.session_switch.state_dir = Some(state_dir);
    let mut app = app_for_accounts_test(accounts);
    app.usage_open = false;
    set_verified_accounts(
        &mut app,
        &[
            ("work", "work@example.com"),
            ("personal", "personal@example.com"),
        ],
    );
    app.accounts.use_focused_with("personal", |_, _| Ok(()));
    wait_reminder(&mut app);
    assert!(!app.accounts.has_session_reminder());

    let roster = Roster::from_status(&[
        (
            "work",
            r#"{"loggedIn":true,"email":"work@example.com","orgId":"org"}"#,
        ),
        (
            "personal",
            r#"{"loggedIn":true,"email":"personal@example.com","orgId":"org"}"#,
        ),
    ]);
    let values = BTreeMap::from([(
        "personal".into(),
        (
            LiveAccount {
                email: "personal@example.com".into(),
                organization: "org".into(),
            },
            Limits {
                five_hour: Some(Window {
                    used: 1.0,
                    resets_at: Some(T0 + 3600),
                }),
                seven_day: None,
                observed_at: T0,
            },
        ),
    )]);
    app.accounts.sync_limit_notices_from(&roster, &values, T0);
    let snap = snapshot_sessions(&[(Some(UUID_A), Some("/p/duolane"), T0 - 60)]);
    let (buf, _) = draw_frame(&mut app, &snap, 100, 24, T0, None);
    assert!(footer_line(&buf).contains("! personal limited"));
}

#[test]
fn reminder_overlay_and_banner_sanitize_text_bound_rows_and_fit_120_80_and_60_columns() {
    let (_root, state_dir) = temp_state();
    let mut locks = Vec::new();
    let mut snap_entries = Vec::new();
    let mut owned_uuids = Vec::new();
    let mut owned_projects = Vec::new();
    for i in 0..70usize {
        let launch_id = format!("{i:032x}");
        let uuid = format!("550e8400-e29b-41d4-a716-{i:012x}");
        let (_dir, lock) = live_launch(&state_dir, &launch_id, Some("work"), Some(&uuid));
        locks.push(lock);
        let project = if i == 0 {
            "/home/toy/very-long-\x1b[31mproject\u{202e}name-over-twenty-two".to_owned()
        } else if i == 1 {
            "/home/toy/api\x1b]0;evil/spoof\x07".to_owned()
        } else {
            format!("/home/toy/proj-{i:02}")
        };
        owned_uuids.push(uuid);
        owned_projects.push(project);
    }
    for i in 0..70usize {
        snap_entries.push((
            Some(owned_uuids[i].as_str()),
            Some(owned_projects[i].as_str()),
            T0 - ((i as u64 + 1) * 60),
        ));
    }
    let snap = snapshot_sessions(&snap_entries);
    let roster = Arc::new(Mutex::new(make_roster(
        &["work", "personal"],
        "personal",
        false,
    )));
    let mut app = build_app(&["work", "personal"], "work", &state_dir, roster);
    set_verified_accounts(
        &mut app,
        &[
            ("work", "secret-work@example.com"),
            ("personal", "secret-personal@example.com"),
        ],
    );

    app.accounts.use_focused_with("personal", |_, _| Ok(()));
    wait_reminder(&mut app);
    assert!(app.accounts.has_session_reminder());

    for width in [120u16, 80, 60] {
        app.usage_open = false;
        let (ov, _) = draw_frame(&mut app, &snap, width, 24, T0, None);
        let footer = footer_line(&ov);
        assert!(
            footer.contains("! 64 sessions still on work"),
            "{width}: {footer}"
        );
        assert!(footer.contains("o switch"), "{width}: {footer}");
        assert!(!footer.contains('\x1b') && !footer.contains('\u{202e}'));
        assert!(!footer.contains("secret-work@example.com"));
        if width >= 80 {
            assert!(footer.contains("api 2m"), "{width}: {footer}");
            assert!(!footer.contains("spoof"), "{width}: {footer}");
            assert!(footer.contains("+62"), "{width}: {footer}");
        } else {
            assert!(!footer.contains("+62"), "{width}: {footer}");
        }
        let y = ov.area.bottom() - 1;
        let bang_x = (0..width)
            .find(|&x| ov[(x, y)].symbol() == "!")
            .expect("bang");
        assert_eq!(ov[(bang_x, y)].fg, YELLOW);
        assert_eq!(ov[(bang_x, y)].bg, PANEL_BG);
        let switch_pos = footer.find("o switch").expect("o switch");
        let o_x = crate::tui::cells::display_width(&footer[..switch_pos]) as u16;
        assert_eq!(ov[(o_x, y)].symbol(), "o");
        assert_eq!(ov[(o_x, y)].fg, TEAL);

        app.usage_open = true;
        let (usage, _) = draw_frame(&mut app, &snap, width, 24, T0, None);
        let usage_text = buffer_text(&usage);
        assert!(
            usage_text.contains("! 64 sessions still on work"),
            "{width}: {usage_text}"
        );
    }

    app.usage_open = false;
    app.handle_key(key(KeyCode::Char('o')), &snap);
    assert!(app.accounts.reminder_open());
    for width in [120u16, 80, 60] {
        let (buf, _) = draw_frame(&mut app, &snap, width, 24, T0, None);
        let text = buffer_text(&buf);
        assert!(text.contains("Sessions on work"), "{width}: {text}");
        assert!(text.contains("PROJECT"), "{width}: {text}");
        assert!(text.contains("SESSION"), "{width}: {text}");
        assert!(text.contains("AGE"), "{width}: {text}");
        assert!(text.contains("[S Switch and resume]"), "{width}: {text}");
        assert!(text.contains("D dismiss"), "{width}: {text}");
        assert!(text.contains("Esc close"), "{width}: {text}");
        assert!(!text.contains('\x1b') && !text.contains('\u{202e}'));
        assert!(!text.contains("spoof"), "{width}: {text}");
        assert!(text.contains("api"), "{width}: {text}");
        assert!(!text.contains("secret-work@example.com"));
        assert!(!text.contains("+6 more"));
        let drawn = app.accounts.reminder_drawn_rows();
        assert_eq!(drawn.len(), 19);
        let first_row = drawn[0].0;
        assert_eq!(buf[(first_row.x, first_row.y)].bg, SELECTED_BG);
    }

    for _ in 0..80 {
        app.handle_key(key(KeyCode::Down), &snap);
    }
    assert_eq!(
        app.accounts.reminder_focused_uuid(),
        Some(owned_uuids[63].as_str())
    );
    let (scrolled, _) = draw_frame(&mut app, &snap, 80, 24, T0, None);
    assert!(buffer_text(&scrolled).contains("proj-63"));
    assert!(!buffer_text(&scrolled).contains("proj-64"));

    let mut pushed_entries = snap_entries.clone();
    pushed_entries[64].2 = T0 - 1;
    let pushed_snap = snapshot_sessions(&pushed_entries);
    app.handle_key(key(KeyCode::Char('s')), &pushed_snap);
    assert!(app.accounts.reminder_open());
    assert!(!app.accounts.action_busy());
    assert!(!app.accounts.switching_in_place());
    app.handle_key(key(KeyCode::Up), &pushed_snap);
    assert_eq!(
        app.accounts.reminder_focused_uuid(),
        Some(owned_uuids[62].as_str())
    );

    let (min_ok, _) = draw_frame(&mut app, &snap, 47, 6, T0, None);
    assert!(app.accounts.reminder_open());
    assert!(buffer_text(&min_ok).contains("[S Switch and resume]"));

    draw_frame(&mut app, &snap, 46, 24, T0, None);
    assert!(!app.accounts.reminder_open());
    assert!(app.accounts.has_session_reminder());

    app.handle_key(key(KeyCode::Char('o')), &snap);
    assert!(app.accounts.reminder_open());
    draw_frame(&mut app, &snap, 80, 5, T0, None);
    assert!(!app.accounts.reminder_open());
    assert!(app.accounts.has_session_reminder());

    let tiny = app
        .accounts
        .render_session_reminder_banner(&snap, 18, time_at(T0))
        .unwrap();
    let tiny_text = tiny.to_string();
    assert!(crate::tui::cells::display_width(&tiny_text) <= 18);
    assert!(tiny_text.contains('…'), "{tiny_text}");

    let (_root2, state_dir2) = temp_state();
    let (_d_csi, _l_csi) = live_launch(&state_dir2, LAUNCH_1, Some("work"), Some(UUID_A));
    let roster2 = Arc::new(Mutex::new(make_roster(
        &["work", "personal"],
        "personal",
        false,
    )));
    let mut csi_app = build_app(&["work", "personal"], "work", &state_dir2, roster2);
    csi_app.accounts.use_focused_with("personal", |_, _| Ok(()));
    wait_reminder(&mut csi_app);
    let csi_snap = snapshot_sessions(&[(
        Some("550e8400-\x1b[31me29b-41d4-a716-446655440001"),
        Some("/home/toy/csi-poison"),
        T0 - 30,
    )]);
    csi_app.usage_open = false;
    let (csi_ov, _) = draw_frame(&mut csi_app, &csi_snap, 100, 24, T0, None);
    assert!(footer_line(&csi_ov).contains("550e8400 -"));
    assert!(!footer_line(&csi_ov).contains("csi-poison"));
    csi_app.usage_open = true;
    let (csi_usage, _) = draw_frame(&mut csi_app, &csi_snap, 100, 24, T0, None);
    let csi_usage_text = buffer_text(&csi_usage);
    let csi_banner = csi_usage_text
        .lines()
        .find(|line| line.contains("still on work"))
        .expect("usage reminder line");
    assert!(csi_banner.contains("550e8400 -"), "{csi_banner}");
    assert!(!csi_banner.contains("csi-poison"), "{csi_banner}");
    let _ = locks;
}

#[test]
fn attached_demo_and_overridden_monitors_never_show_session_reminder() {
    let (_root, state_dir) = temp_state();
    let (_d1, _l1) = live_launch(&state_dir, LAUNCH_1, Some("work"), Some(UUID_A));
    let snap = snapshot_sessions(&[(Some(UUID_A), Some("/p/duolane"), T0 - 120)]);
    let registry = crate::registry::Registry::with_default_alias();

    for mut app in [
        MonitorApp::from_session(UiSession::attached("http://127.0.0.1:8787".into())),
        MonitorApp::from_session(UiSession::mock(8787, &registry)),
    ] {
        app.accounts.names = vec!["work".into(), "personal".into()];
        app.accounts.selected = "work".into();
        app.accounts.session_switch.state_dir = Some(state_dir.clone());
        app.accounts.use_focused_with("personal", |_, _| Ok(()));
        wait_reminder(&mut app);
        assert!(!app.accounts.has_session_reminder());
        app.handle_key(key(KeyCode::Char('o')), &snap);
        assert!(!app.accounts.reminder_open());
        let (ov, _) = draw_frame(&mut app, &snap, 100, 24, T0, None);
        assert!(!footer_line(&ov).contains("still on"));
    }

    let roster = Arc::new(Mutex::new(make_roster(
        &["work", "personal"],
        "personal",
        true,
    )));
    let mut overridden_app = build_app(&["work", "personal"], "work", &state_dir, roster.clone());
    overridden_app.accounts.overridden = true;
    overridden_app
        .accounts
        .use_focused_with("personal", |_, _| Ok(()));
    wait_reminder(&mut overridden_app);
    assert!(!overridden_app.accounts.has_session_reminder());

    let mut active_app = build_app(&["work", "personal"], "work", &state_dir, roster);
    active_app
        .accounts
        .use_focused_with("personal", |_, _| Ok(()));
    wait_reminder(&mut active_app);
    assert!(active_app.accounts.has_session_reminder());
    active_app.handle_key(key(KeyCode::Char('o')), &snap);
    assert!(active_app.accounts.reminder_open());

    active_app.accounts.load_roster_with(false, || {
        Ok(make_roster(&["work", "personal"], "personal", true))
    });
    wait_reminder(&mut active_app);
    assert!(!active_app.accounts.has_session_reminder());
    assert!(!active_app.accounts.reminder_open());
    let (ov, _) = draw_frame(&mut active_app, &snap, 100, 24, T0, None);
    assert!(!footer_line(&ov).contains("still on"));
}
