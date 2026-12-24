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
fn stale_reminder_row_refuses_switch_and_reprobes() {
    let (_root, state_dir) = temp_state();
    let (dir1, _l1) = live_launch(&state_dir, LAUNCH_1, Some("work"), Some(UUID_A));
    let (dir2, _l2) = live_launch(&state_dir, LAUNCH_2, Some("work"), Some(UUID_B));
    let snap = snapshot_sessions(&[
        (Some(UUID_A), Some("/p/duolane"), T0 - 60),
        (Some(UUID_B), Some("/p/api"), T0 - 120),
    ]);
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
    assert!(!app.accounts.has_session_reminder());
}
