use super::*;
use crate::monitor::snapshot::{MonitorResponse, PROTOCOL_VERSION};
use crate::monitor::{EndpointKind, MonitorHandle};
use std::collections::BTreeSet;
use std::os::unix::fs::{PermissionsExt, symlink};

#[test]
fn unique_live_launch_proves_profile_across_all_launches_and_canonicalizes_snapshot_ids() {
    let (root, state) = temp_state();
    let uuid_other_profile = "550e8400-e29b-41d4-a716-446655440005";
    let uuid_ambig_diff = "550e8400-e29b-41d4-a716-446655440006";
    let uuid_ambig_missing = "550e8400-e29b-41d4-a716-446655440007";
    let uuid_dead_and_live = "550e8400-e29b-41d4-a716-446655440008";
    let uuid_unsafe = "550e8400-e29b-41d4-a716-446655440009";
    let uuid_missing_profile = "550e8400-e29b-41d4-a716-44665544000a";

    let (_d1, _l1) = live_launch(&state, LAUNCH_1, Some("work"), Some(&UUID_A.to_uppercase()));
    let (_d2, _l2) = live_launch(&state, LAUNCH_2, Some("work"), Some(UUID_B));
    let (_d3, _l3) = live_launch(&state, LAUNCH_3, Some("personal"), Some(uuid_other_profile));
    let (_d4, _l4) = live_launch(&state, LAUNCH_4, Some("work"), Some(uuid_ambig_diff));
    let (_d5, _l5) = live_launch(
        &state,
        "4123456789abcdef0123456789abcdef",
        Some("personal"),
        Some(&uuid_ambig_diff.to_uppercase()),
    );
    let (_d6, _l6) = live_launch(
        &state,
        "5123456789abcdef0123456789abcdef",
        Some("work"),
        Some(uuid_ambig_missing),
    );
    let (_d7, _l7) = live_launch(
        &state,
        "6123456789abcdef0123456789abcdef",
        None,
        Some(uuid_ambig_missing),
    );
    let (_d8, _l8) = live_launch(
        &state,
        "7123456789abcdef0123456789abcdef",
        Some("work"),
        Some(uuid_dead_and_live),
    );
    let (dead_dir, dead_lock) = live_launch(
        &state,
        "8123456789abcdef0123456789abcdef",
        Some("personal"),
        Some(uuid_dead_and_live),
    );
    drop(dead_lock);
    assert!(dead_dir.exists());

    let (_d9, _l9) = live_launch(
        &state,
        "9123456789abcdef0123456789abcdef",
        None,
        Some(uuid_missing_profile),
    );
    let (_d10, _l10) = live_launch(
        &state,
        "a123456789abcdef0123456789abcdef",
        Some("work"),
        Some("not-a-uuid"),
    );
    let (bad_prof_dir, _l11) = live_launch(
        &state,
        "b123456789abcdef0123456789abcdef",
        Some("BAD PROFILE!"),
        Some("550e8400-e29b-41d4-a716-44665544000b"),
    );
    assert!(bad_prof_dir.exists());

    let (loose_dir, _l12) = live_launch(
        &state,
        "c123456789abcdef0123456789abcdef",
        Some("work"),
        Some(uuid_unsafe),
    );
    std::fs::set_permissions(&loose_dir, std::fs::Permissions::from_mode(0o755)).unwrap();

    let decoy = root.path().join("decoy");
    std::fs::create_dir(&decoy).unwrap();
    symlink(
        &decoy,
        state
            .join("launches")
            .join("d123456789abcdef0123456789abcdef"),
    )
    .unwrap();

    let found = crate::intercept::unique_live_sessions_on_profile_in(&state, "work", || false)
        .unwrap()
        .unwrap();
    assert_eq!(
        found,
        vec![
            UUID_A.to_owned(),
            UUID_B.to_owned(),
            uuid_dead_and_live.to_owned(),
        ]
    );

    assert_eq!(
        crate::intercept::unique_live_sessions_on_profile_in(&state, "work", || true).unwrap(),
        None
    );

    let snap = snapshot_sessions(&[
        (
            Some(&UUID_A.to_uppercase()),
            Some("/home/toy/duolane/"),
            T0 - 120,
        ),
        (Some(UUID_B), Some("/home/toy/api"), T0 - 3900),
        (Some(UUID_C), Some("/home/toy/no-launch"), T0 - 10),
    ]);
    let rows = build_rows(&found, &snap, time_at(T0));
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0].session, UUID_A);
    assert_eq!(rows[0].project, "duolane");
    assert_eq!(rows[0].age, "2m");
    assert_eq!(rows[1].session, UUID_B);
    assert_eq!(rows[1].project, "api");
    assert_eq!(rows[1].age, "1h5m");
    assert_eq!(rows[2].session, uuid_dead_and_live);
    assert_eq!(rows[2].project, &uuid_dead_and_live[..8]);
    assert_eq!(rows[2].age, "-");

    let snap_recent = snapshot_sessions(&[(Some(UUID_A), Some("/a/b"), T0 - 15)]);
    let recent_rows = build_rows(&[UUID_A.to_owned()], &snap_recent, time_at(T0));
    assert_eq!(recent_rows[0].age, "<1m");
}

#[test]
fn monitor_snapshot_json_adds_no_profile_or_launch_fields() {
    let monitor = MonitorHandle::default();
    monitor.request_started(
        "req-1",
        Some(UUID_A.to_owned()),
        Some(1),
        EndpointKind::Messages,
    );
    monitor.provider_selected("req-1", "anthropic", "claude-sonnet-4-6", None);
    monitor.request_completed("req-1", 200, Some(10), None);
    let response = MonitorResponse::from(monitor.snapshot());
    assert_eq!(response.version, PROTOCOL_VERSION);
    assert_eq!(PROTOCOL_VERSION, 1);

    let value = serde_json::to_value(&response).unwrap();
    let forbidden = [
        "profile",
        "profiles",
        "launch",
        "launch_id",
        "launches",
        "previous_profile",
        "reminder",
        "session_reminder",
    ];
    let top_keys: BTreeSet<&str> = value
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(top_keys, BTreeSet::from(["version", "snapshot"]));

    let snap_obj = value["snapshot"].as_object().unwrap();
    for key in forbidden {
        assert!(!snap_obj.contains_key(key), "snapshot contains {key}");
    }
    let session_obj = value["snapshot"]["sessions"][0].as_object().unwrap();
    for key in forbidden {
        assert!(!session_obj.contains_key(key), "session contains {key}");
    }
    let recent_obj = value["snapshot"]["recent"][0].as_object().unwrap();
    for key in forbidden {
        assert!(!recent_obj.contains_key(key), "recent contains {key}");
    }
    let expected_session_keys = BTreeSet::from([
        "session_id",
        "project",
        "active_count",
        "request_count",
        "failure_count",
        "provider",
        "model",
        "effort",
        "last_seen",
        "input_tokens",
        "output_tokens",
        "output_token_samples",
        "generation_duration",
        "last_status",
        "throughput",
    ]);
    let actual_session_keys: BTreeSet<&str> = session_obj.keys().map(String::as_str).collect();
    assert_eq!(actual_session_keys, expected_session_keys);
}

#[test]
fn selection_change_starts_reminder_clamps_focus_and_clears_when_done() {
    let (_root, state_dir) = temp_state();
    let (_d1, lock1) = live_launch(&state_dir, LAUNCH_1, Some("work"), Some(UUID_A));
    let (_d2, lock2) = live_launch(&state_dir, LAUNCH_2, Some("work"), Some(UUID_B));
    let (_d3, lock3) = live_launch(&state_dir, LAUNCH_3, Some("work"), Some(UUID_C));
    let snap = snapshot_sessions(&[
        (Some(UUID_C), Some("/p/gamma"), T0 - 60),
        (Some(UUID_B), Some("/p/beta"), T0 - 120),
        (Some(UUID_A), Some("/p/alpha"), T0 - 180),
    ]);

    let roster = Arc::new(Mutex::new(make_roster(
        &["work", "personal", "backup"],
        "work",
        false,
    )));
    let mut app = build_app(
        &["work", "personal", "backup"],
        "",
        &state_dir,
        roster.clone(),
    );

    app.accounts.load_roster_with(false, || {
        Ok(make_roster(&["work", "personal", "backup"], "work", false))
    });
    wait_reminder(&mut app);
    assert!(!app.accounts.has_session_reminder());
    assert_eq!(app.accounts.reminder_probe_starts(), 0);

    app.accounts.use_focused_with("work", |_, _| Ok(()));
    wait_reminder(&mut app);
    assert!(!app.accounts.has_session_reminder());

    app.accounts
        .load_roster_with(false, || Err(anyhow::anyhow!("boom")));
    app.accounts.load_roster_with(false, || {
        Ok(make_roster(
            &["work", "personal", "backup"],
            "personal",
            false,
        ))
    });
    wait_reminder(&mut app);
    assert!(!app.accounts.has_session_reminder());

    app.accounts.selected = "work".into();
    app.accounts.use_focused_with("personal", |_, _| Ok(()));
    assert_eq!(app.accounts.status, "personal saved for the next launch");
    wait_reminder(&mut app);
    assert!(app.accounts.has_session_reminder());
    assert_eq!(app.accounts.reminder_profile(), Some("work"));
    assert!(app.accounts.status.is_empty());

    app.accounts
        .load_roster_with(false, || Err(anyhow::anyhow!("transient")));
    let probes_before_recover = app.accounts.reminder_probe_starts();
    app.accounts.load_roster_with(false, || {
        Ok(make_roster(
            &["work", "personal", "backup"],
            "backup",
            false,
        ))
    });
    wait_reminder(&mut app);
    assert!(!app.accounts.has_session_reminder());
    assert_eq!(app.accounts.reminder_probe_starts(), probes_before_recover);

    app.accounts.selected = "work".into();
    app.accounts.say(
        crate::claude_accounts::profile_state::Tone::Bad,
        "Login failed".into(),
    );
    app.accounts.load_roster_with(false, || {
        Ok(make_roster(
            &["work", "personal", "backup"],
            "personal",
            false,
        ))
    });
    wait_reminder(&mut app);
    assert!(app.accounts.has_session_reminder());
    app.usage_open = true;
    let (usage_buf, _) = draw_frame(&mut app, &snap, 100, 24, T0, None);
    let usage_text = buffer_text(&usage_buf);
    assert!(usage_text.contains("Login failed"), "{usage_text}");
    assert!(!usage_text.contains("sessions still on work"));

    app.accounts.controls.clear_message();
    app.accounts.status = "Selection not saved; reload and retry".into();
    app.accounts.plain_selection_status = false;
    let (usage_buf, _) = draw_frame(&mut app, &snap, 100, 24, T0, None);
    let usage_text = buffer_text(&usage_buf);
    assert!(usage_text.contains("Selection not saved; reload and retry"));
    assert!(!usage_text.contains("sessions still on work"));

    app.accounts.status.clear();
    let (usage_buf, _) = draw_frame(&mut app, &snap, 100, 24, T0, None);
    let usage_text = buffer_text(&usage_buf);
    assert!(usage_text.contains("! 3 sessions still on work"));

    let probes_before_usage_r = app.accounts.reminder_probe_starts();
    app.handle_key(key(KeyCode::Char('r')), &snap);
    wait_reminder(&mut app);
    assert!(app.accounts.reminder_probe_starts() > probes_before_usage_r);

    app.usage_open = false;
    app.active_resize
        .selection
        .set_notice("Copy sent to terminal");
    let (copy_buf, _) = draw_frame(&mut app, &snap, 100, 24, T0, None);
    assert!(footer_line(&copy_buf).contains("Copy sent to terminal"));

    app.handle_key(key(KeyCode::Char('o')), &snap);
    assert!(app.accounts.reminder_open());
    wait_reminder(&mut app);
    let (overlay_buf, _) = draw_frame(&mut app, &snap, 100, 24, T0, None);
    assert!(!footer_line(&overlay_buf).contains("Copy sent to terminal"));
    assert_eq!(app.accounts.reminder_focused_uuid(), Some(UUID_C));
    app.handle_key(key(KeyCode::Down), &snap);
    assert_eq!(app.accounts.reminder_focused_uuid(), Some(UUID_B));

    let reordered = snapshot_sessions(&[
        (Some(UUID_B), Some("/p/beta"), T0 - 10),
        (Some(UUID_C), Some("/p/gamma"), T0 - 60),
        (Some(UUID_A), Some("/p/alpha"), T0 - 180),
    ]);
    draw_frame(&mut app, &reordered, 100, 24, T0, None);
    assert_eq!(app.accounts.reminder_focused_uuid(), Some(UUID_B));

    draw_frame(&mut app, &snap, 100, 24, T0, None);
    assert_eq!(app.accounts.reminder_focused_uuid(), Some(UUID_B));
    app.handle_key(key(KeyCode::Up), &snap);
    assert_eq!(app.accounts.reminder_focused_uuid(), Some(UUID_C));
    drop(lock3);

    let probes_before = app.accounts.reminder_probe_starts();
    app.accounts.test_now = Some(time_at(T0 + 1));
    app.poll_accounts();
    assert_eq!(app.accounts.reminder_probe_starts(), probes_before);

    app.accounts.test_now = Some(time_at(T0 + 2));
    wait_reminder(&mut app);
    assert!(app.accounts.reminder_probe_starts() > probes_before);
    draw_frame(&mut app, &snap, 100, 24, T0 + 2, None);
    assert_eq!(app.accounts.reminder_focused_uuid(), Some(UUID_B));

    app.handle_key(key(KeyCode::Down), &snap);
    assert_eq!(app.accounts.reminder_focused_uuid(), Some(UUID_A));
    drop(lock1);

    let probes_before_r = app.accounts.reminder_probe_starts();
    app.handle_key(key(KeyCode::Esc), &snap);
    app.handle_key(key(KeyCode::Char('r')), &snap);
    wait_reminder(&mut app);
    assert!(app.accounts.reminder_probe_starts() > probes_before_r);
    app.handle_key(key(KeyCode::Char('o')), &snap);
    assert!(app.accounts.reminder_open());
    wait_reminder(&mut app);
    draw_frame(&mut app, &snap, 100, 24, T0 + 2, None);
    assert_eq!(app.accounts.reminder_focused_uuid(), Some(UUID_B));

    drop(lock2);
    app.accounts.test_now = Some(time_at(T0 + 4));
    wait_reminder(&mut app);
    assert!(!app.accounts.has_session_reminder());
    assert!(!app.accounts.reminder_open());

    let (_d4, _lock4) = live_launch(&state_dir, LAUNCH_4, Some("personal"), Some(UUID_D));
    app.accounts.focus = 2;
    app.accounts.confirm_with(|_, _| Ok(()));
    draw_frame(&mut app, &snap, 100, 24, T0 + 4, None);
    app.accounts.confirmation_visible = true;
    app.accounts.confirm_with(|_, _| Ok(()));
    wait_reminder(&mut app);
    assert!(app.accounts.has_session_reminder());
    assert_eq!(app.accounts.reminder_profile(), Some("personal"));
    assert!(app.accounts.status.is_empty());

    let recover_gate = Arc::new(AtomicBool::new(false));
    let recover_entered = Arc::new(AtomicBool::new(false));
    let (rg, re) = (recover_gate.clone(), recover_entered.clone());
    app.accounts.session_reminder.test_probe = Some(Arc::new(move |_profile, _cancel| {
        re.store(true, Ordering::SeqCst);
        while !rg.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(1));
        }
        Ok(Some(vec![UUID_D.to_owned()]))
    }));
    app.accounts.selected = "work".into();
    app.accounts.use_focused_with("personal", |_, _| Ok(()));
    let deadline = Instant::now() + WATCHDOG;
    while !recover_entered.load(Ordering::SeqCst) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(1));
    }
    app.accounts
        .load_roster_with(false, || Err(anyhow::anyhow!("transient")));
    app.accounts.load_roster_with(false, || {
        Ok(make_roster(&["work", "personal", "backup"], "work", false))
    });
    recover_gate.store(true, Ordering::SeqCst);
    wait_reminder(&mut app);
    assert!(!app.accounts.has_session_reminder());

    let drop_gate = Arc::new(AtomicBool::new(false));
    let drop_entered = Arc::new(AtomicBool::new(false));
    let drop_done = Arc::new(AtomicBool::new(false));
    let (dg, de, dd) = (drop_gate.clone(), drop_entered.clone(), drop_done.clone());
    app.accounts.session_reminder.test_probe = Some(Arc::new(move |_profile, _cancel| {
        de.store(true, Ordering::SeqCst);
        while !dg.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(1));
        }
        dd.store(true, Ordering::SeqCst);
        Ok(Some(vec![UUID_D.to_owned()]))
    }));
    app.accounts.selected = "work".into();
    app.accounts.use_focused_with("personal", |_, _| Ok(()));
    let deadline = Instant::now() + WATCHDOG;
    while !drop_entered.load(Ordering::SeqCst) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(1));
    }
    app.accounts.selected = "work".into();
    drop_gate.store(true, Ordering::SeqCst);
    let deadline = Instant::now() + WATCHDOG;
    while !drop_done.load(Ordering::SeqCst) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(1));
    }
    std::thread::sleep(Duration::from_millis(5));
    wait_reminder(&mut app);
    assert!(!app.accounts.has_session_reminder());
    assert_eq!(app.accounts.status, "personal saved for the next launch");

    let live_list = Arc::new(Mutex::new(vec![
        UUID_A.to_owned(),
        UUID_B.to_owned(),
        UUID_C.to_owned(),
        UUID_D.to_owned(),
    ]));
    let live_probe = live_list.clone();
    app.accounts.session_reminder.test_probe = Some(Arc::new(move |_profile, _cancel| {
        Ok(Some(live_probe.lock().unwrap().clone()))
    }));
    let snap4 = snapshot_sessions(&[
        (Some(UUID_D), Some("/p/delta"), T0 - 30),
        (Some(UUID_C), Some("/p/gamma"), T0 - 60),
        (Some(UUID_B), Some("/p/beta"), T0 - 120),
        (Some(UUID_A), Some("/p/alpha"), T0 - 180),
    ]);
    app.accounts.selected = "work".into();
    app.accounts.use_focused_with("personal", |_, _| Ok(()));
    app.accounts.test_now = Some(time_at(T0 + 6));
    wait_reminder(&mut app);
    app.handle_key(key(KeyCode::Char('o')), &snap4);
    wait_reminder(&mut app);
    draw_frame(&mut app, &snap4, 100, 24, T0 + 6, None);
    assert_eq!(app.accounts.reminder_focused_uuid(), Some(UUID_D));
    app.handle_key(key(KeyCode::Down), &snap4);
    draw_frame(&mut app, &snap4, 100, 24, T0 + 6, None);
    assert_eq!(app.accounts.reminder_focused_uuid(), Some(UUID_C));
    live_list.lock().unwrap().retain(|uuid| uuid != UUID_C);
    app.accounts.test_now = Some(time_at(T0 + 8));
    wait_reminder(&mut app);
    app.handle_key(key(KeyCode::Down), &snap4);
    assert_eq!(app.accounts.reminder_focused_uuid(), Some(UUID_B));
    draw_frame(&mut app, &snap4, 100, 24, T0 + 8, None);
    assert_eq!(app.accounts.reminder_focused_uuid(), Some(UUID_B));

    app.handle_key(key(KeyCode::Down), &snap4);
    draw_frame(&mut app, &snap4, 100, 24, T0 + 8, None);
    assert_eq!(app.accounts.reminder_focused_uuid(), Some(UUID_A));
    live_list.lock().unwrap().retain(|uuid| uuid != UUID_A);
    app.accounts.test_now = Some(time_at(T0 + 10));
    wait_reminder(&mut app);
    app.handle_key(key(KeyCode::Up), &snap4);
    assert_eq!(app.accounts.reminder_focused_uuid(), Some(UUID_B));
    draw_frame(&mut app, &snap4, 100, 24, T0 + 10, None);
    assert_eq!(app.accounts.reminder_focused_uuid(), Some(UUID_B));

    app.handle_key(key(KeyCode::Up), &snap4);
    let (_, targets4) = draw_frame(&mut app, &snap4, 100, 24, T0 + 10, None);
    let beta_row = app.accounts.reminder_drawn_rows()[1].0;
    live_list.lock().unwrap().retain(|uuid| uuid != UUID_B);
    app.accounts.test_now = Some(time_at(T0 + 12));
    wait_reminder(&mut app);
    app.handle_mouse_sized(
        click(beta_row.x + 1, beta_row.y),
        &snap4,
        &targets4,
        (100, 24),
    );
    assert_eq!(app.accounts.reminder_focused_uuid(), Some(UUID_D));
    app.handle_key(key(KeyCode::Esc), &snap4);

    let survive_gate = Arc::new(AtomicBool::new(false));
    let survive_entered = Arc::new(AtomicBool::new(false));
    let (sg, se) = (survive_gate.clone(), survive_entered.clone());
    app.accounts.session_reminder.test_probe = Some(Arc::new(move |profile, _cancel| {
        if profile == "work" {
            se.store(true, Ordering::SeqCst);
            while !sg.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(1));
            }
            Ok(Some(vec![UUID_A.to_owned()]))
        } else {
            Ok(Some(vec![UUID_D.to_owned()]))
        }
    }));
    app.accounts.selected = "work".into();
    app.accounts.use_focused_with("personal", |_, _| Ok(()));
    let deadline = Instant::now() + WATCHDOG;
    while !survive_entered.load(Ordering::SeqCst) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(1));
    }
    app.accounts.use_focused_with("work", |_, _| Ok(()));
    app.accounts.load_roster_with(false, || {
        Ok(make_roster(&["work", "personal", "backup"], "work", false))
    });
    app.poll_accounts();
    app.accounts.use_focused_with("work", |_, _| Ok(()));
    survive_gate.store(true, Ordering::SeqCst);
    wait_reminder(&mut app);
    assert!(app.accounts.has_session_reminder());
    assert_eq!(app.accounts.reminder_profile(), Some("personal"));

    let q_gate = Arc::new(AtomicBool::new(false));
    let q_entered = Arc::new(AtomicBool::new(false));
    let (qg, qe) = (q_gate.clone(), q_entered.clone());
    app.accounts.session_reminder.test_probe = Some(Arc::new(move |_profile, _cancel| {
        qe.store(true, Ordering::SeqCst);
        while !qg.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(1));
        }
        Ok(Some(vec![UUID_D.to_owned()]))
    }));
    app.accounts.selected = "work".into();
    app.accounts.use_focused_with("personal", |_, _| Ok(()));
    let deadline = Instant::now() + WATCHDOG;
    while !q_entered.load(Ordering::SeqCst) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(1));
    }
    app.accounts.use_focused_with("backup", |_, _| Ok(()));
    app.accounts.selected = "personal".into();
    let probes_while_queued = app.accounts.reminder_probe_starts();
    q_gate.store(true, Ordering::SeqCst);
    wait_reminder(&mut app);
    assert_eq!(app.accounts.reminder_probe_starts(), probes_while_queued);
    assert!(!app.accounts.has_session_reminder());

    app.accounts.selected = "personal".into();
    let gate = Arc::new(AtomicBool::new(false));
    let entered = Arc::new(AtomicBool::new(false));
    let cancelled_seen = Arc::new(AtomicBool::new(false));
    let (g, e, c) = (gate.clone(), entered.clone(), cancelled_seen.clone());
    app.accounts.session_reminder.test_probe = Some(Arc::new(move |_profile, cancel| {
        e.store(true, Ordering::SeqCst);
        while !g.load(Ordering::SeqCst) {
            if cancel.load(Ordering::Acquire) {
                c.store(true, Ordering::SeqCst);
                return Ok(None);
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        Ok(Some(vec![UUID_D.to_owned()]))
    }));
    app.accounts.use_focused_with("backup", |_, _| Ok(()));
    assert!(!app.accounts.reminder_open());
    let deadline = Instant::now() + WATCHDOG;
    while !entered.load(Ordering::SeqCst) && Instant::now() < deadline {
        app.poll_accounts();
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(entered.load(Ordering::SeqCst));
    app.begin_shutdown();
    assert!(cancelled_seen.load(Ordering::SeqCst));
    assert!(!app.accounts.reminder_probe_busy());
}

#[test]
fn stale_reminder_row_refuses_switch_and_reprobes() {
    let (_root, state_dir) = temp_state();
    let (dir1, _l1) = live_launch(&state_dir, LAUNCH_1, Some("work"), Some(UUID_A));
    let (dir2, _l2) = live_launch(&state_dir, LAUNCH_2, Some("work"), Some(UUID_B));
    let (dir3, _l3) = live_launch(&state_dir, LAUNCH_3, Some("work"), Some(UUID_C));
    let snap = snapshot_sessions(&[
        (Some(UUID_A), Some("/p/duolane"), T0 - 60),
        (Some(UUID_B), Some("/p/api"), T0 - 120),
        (Some(UUID_C), Some("/p/web"), T0 - 180),
    ]);
    let roster = Arc::new(Mutex::new(make_roster(
        &["work", "personal", "backup"],
        "personal",
        false,
    )));
    let mut app = build_app(&["work", "personal", "backup"], "work", &state_dir, roster);
    set_verified_accounts(
        &mut app,
        &[
            ("work", "work@example.com"),
            ("personal", "personal@example.com"),
            ("backup", "backup@example.com"),
        ],
    );

    app.accounts.use_focused_with("personal", |_, _| Ok(()));
    wait_reminder(&mut app);
    assert!(app.accounts.has_session_reminder());

    app.handle_key(key(KeyCode::Char('o')), &snap);
    draw_frame(&mut app, &snap, 100, 24, T0, None);
    write_private(&dir1.join("profile"), "personal");

    let probes_before = app.accounts.reminder_probe_starts();
    app.handle_key(key(KeyCode::Char('s')), &snap);
    wait_switch(&mut app);
    assert!(!app.usage_open);
    assert!(!app.accounts.confirming());
    assert_eq!(
        app.accounts.overview_banner(),
        Some("duolane is no longer on work")
    );
    wait_reminder(&mut app);
    assert!(app.accounts.reminder_probe_starts() > probes_before);
    assert!(app.accounts.has_session_reminder());

    app.open_usage();
    app.handle_key(key(KeyCode::Char('o')), &snap);
    draw_frame(&mut app, &snap, 100, 24, T0, None);
    write_private(&dir2.join("profile"), "personal");

    app.handle_key(key(KeyCode::Char('s')), &snap);
    wait_switch(&mut app);
    assert!(!app.accounts.confirming());
    assert!(app.accounts.overview_banner().is_none());
    let (usage_buf, _) = draw_frame(&mut app, &snap, 100, 24, T0, None);
    let usage_text = buffer_text(&usage_buf);
    assert!(
        usage_text.contains("api is no longer on work"),
        "{usage_text}"
    );
    wait_reminder(&mut app);
    assert!(app.accounts.has_session_reminder());

    app.handle_key(key(KeyCode::Char('o')), &snap);
    draw_frame(&mut app, &snap, 100, 24, T0, None);
    app.handle_key(key(KeyCode::Char('s')), &snap);
    wait_switch(&mut app);
    assert!(app.accounts.switching_in_place());
    draw_frame(&mut app, &snap, 100, 24, T0, None);
    write_private(&dir3.join("profile"), "backup");

    app.handle_key_sized(key(KeyCode::Enter), &snap, (100, 24), (100, 24));
    wait_switch(&mut app);
    assert!(
        app.accounts.status.contains("is no longer on work"),
        "{}",
        app.accounts.status
    );
    assert!(
        crate::intercept::test_read_request_in(&state_dir, LAUNCH_3)
            .unwrap()
            .is_none()
    );
    wait_reminder(&mut app);
    assert!(!app.accounts.has_session_reminder());
}
