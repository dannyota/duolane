use super::*;
use std::os::unix::fs::PermissionsExt;

const SESSION: &str = "550e8400-e29b-41d4-a716-446655440000";

fn rig(selected: &str, used: &[(&str, u8)]) -> Rig {
    let names: Vec<&str> = used.iter().map(|(name, _)| *name).collect();
    let mut rig = Rig::new(&names, selected);
    let accounts: Vec<(&str, &str)> = names.iter().map(|name| (*name, *name)).collect();
    rig.set_verified_details(&accounts);
    for (name, percent) in used {
        rig.set_avail(name, name, T0_SECS, *percent);
    }
    rig.refresh_all_at(T0_SECS);
    rig
}

fn launched_on_default(rig: &mut Rig) -> (tempfile::TempDir, std::fs::File) {
    let root = tempfile::tempdir().unwrap();
    let state = root.path().join("state");
    let dir = state.join("launches/0123456789abcdef0123456789abcdef");
    std::fs::create_dir_all(&dir).unwrap();
    for path in [&state, &state.join("launches"), &dir] {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    for (name, text) in [
        ("session", SESSION),
        ("profile", "default"),
        ("liveness.lock", ""),
    ] {
        std::fs::write(dir.join(name), text).unwrap();
        std::fs::set_permissions(dir.join(name), std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    let lock = std::fs::File::options()
        .read(true)
        .write(true)
        .open(dir.join("liveness.lock"))
        .unwrap();
    rustix::fs::flock(&lock, rustix::fs::FlockOperation::NonBlockingLockExclusive).unwrap();
    let accounts = &mut rig.app.accounts;
    accounts.session_switch.state_dir = Some(state);
    let roster = (
        accounts.names.clone(),
        accounts.identities.clone(),
        accounts.selected.clone(),
        false,
    );
    accounts.session_switch.roster_loader = Some(Arc::new(move || Ok(roster.clone())));
    (root, lock)
}

fn finish(rig: &mut Rig) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while rig.app.accounts.action_busy() && Instant::now() < deadline {
        rig.tick_at(T0_SECS);
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn target(rig: &Rig) -> Option<&str> {
    let pending = rig.app.accounts.pending.as_ref();
    pending.map(|(name, ..)| name.as_str())
}

#[test]
fn the_session_switch_never_focuses_a_profile_without_room() {
    let used = [
        ("default", 85),
        ("backup", 100),
        ("work", 90),
        ("spare", 50),
    ];
    let mut shown = rig("default", &used);
    let _launch = launched_on_default(&mut shown);
    shown.app.accounts.switch_session(Some(SESSION), None);
    finish(&mut shown);
    assert!(target(&shown) == Some("spare"));
    shown.app.usage_open = true;
    shown.press(KeyCode::Char('n'));
    assert!(target(&shown) == Some("spare"));
}

#[test]
fn the_session_switch_offers_near_limit_profiles_when_no_target_has_room() {
    let used = [
        ("default", 75),
        ("backup", 100),
        ("work", 95),
        ("spare", 90),
    ];
    let mut rig = rig("default", &used);
    let _launch = launched_on_default(&mut rig);
    rig.app.accounts.switch_session(Some(SESSION), None);
    finish(&mut rig);
    assert!(target(&rig) == Some("spare"));
    rig.app.usage_open = true;
    for name in ["work", "spare"] {
        rig.press(KeyCode::Char('n'));
        assert!(target(&rig) == Some(name), "{name}");
    }
}

#[test]
fn a_session_switch_with_nothing_left_says_why_and_what_to_press() {
    let limited: &[(&str, u8)] = &[("default", 50), ("backup", 100)];
    let out: &[(&str, u8)] = &[("default", 50), ("backup", 10)];
    let alone: &[(&str, u8)] = &[("default", 50)];
    let cases = [
        (
            limited,
            "Other profiles are at their limit; press u for Usage",
            "Other profiles are at their limit; press r to refresh",
        ),
        (
            out,
            "Other profiles need sign-in; press u, then l",
            "Other profiles need sign-in; press l on one",
        ),
        (
            alone,
            "No other account configured; press u, then a to add one",
            "No other account configured; press a to add one",
        ),
    ];
    for (case, (used, overview, usage)) in cases.into_iter().enumerate() {
        for from_usage in [false, true] {
            let mut shown = rig("default", used);
            if case == 1 {
                shown.set_details(&[
                    (
                        "default",
                        r#"{"loggedIn":true,"email":"default","orgId":"org"}"#,
                    ),
                    ("backup", r#"{"loggedIn":false}"#),
                ]);
            }
            let _launch = launched_on_default(&mut shown);
            shown.app.usage_open = from_usage;
            shown
                .app
                .accounts
                .switch_session_from_reminder(SESSION, None, "default", from_usage);
            finish(&mut shown);
            assert!(target(&shown).is_none(), "{case}");
            let buffer = shown.draw_frame(60, 30, T0_SECS, tz(0), None).0;
            let text = crate::tui::tests::buffer_text(&buffer);
            let expected = if from_usage { usage } else { overview };
            assert!(text.contains(expected), "{case} {from_usage}");
        }
    }
}

#[test]
fn the_reminder_still_offers_the_exhausted_profile_saved_by_hand() {
    let mut rig = rig("backup", &[("default", 50), ("backup", 100), ("spare", 10)]);
    let _launch = launched_on_default(&mut rig);
    rig.app
        .accounts
        .switch_session_from_reminder(SESSION, None, "default", false);
    finish(&mut rig);
    assert!(target(&rig) == Some("backup"));
}

#[test]
fn the_limit_notice_never_offers_a_profile_without_more_room() {
    let used = [("default", 90), ("work", 90), ("side", 100)];
    let mut rig = rig("work", &used);
    let text = |rig: &mut Rig| {
        let buffer = rig.draw_frame(120, 30, T0_SECS, tz(0), None).0;
        crate::tui::tests::buffer_text(&buffer)
    };
    let shown = text(&mut rig);
    assert!(shown.contains("side limited") && !shown.contains("switch to"));
}

#[test]
fn chips_without_chatgpt_views_drop_the_bar_and_then_the_chip() {
    let mut rig = rig("abcdefghijklmnop", &[("abcdefghijklmnop", 40)]);
    rig.app.usage_open = true;
    rig.press(KeyCode::Char('%'));
    let header = |rig: &mut Rig, width| {
        let buffer = rig.draw_frame(width, 30, T0_SECS, tz(0), None).0;
        let text = crate::tui::tests::buffer_text(&buffer);
        text.lines().next().unwrap_or_default().to_owned()
    };
    let narrow = header(&mut rig, 60);
    assert!(
        narrow.contains("Claude abcdefghijklmnop  5h 60% left"),
        "60"
    );
    assert!(!narrow.contains('█'), "60");
    assert!(!header(&mut rig, 36).contains("Claude"), "36");
}

#[test]
fn the_poll_keeps_the_pane_without_the_chatgpt_views() {
    for (from, names, to) in [
        (2, vec!["default"], 1),
        (2, vec!["default", "work", "spare"], 3),
        (1, vec!["default"], 0),
    ] {
        let mut rig = rig("default", &[("default", 10), ("work", 10)]);
        let accounts = &mut rig.app.accounts;
        accounts.focus = from;
        let roster: Vec<String> = names.iter().map(|name| (*name).to_owned()).collect();
        accounts.test_roster =
            crate::tui::accounts::quick::TestRoster::Custom(Box::new(move || {
                Ok((roster.clone(), Default::default(), "default".into(), false))
            }));
        accounts.identity_checked = None;
        accounts.poll_live_at(time_at(T0_SECS));
        assert!(rig.app.accounts.focus == to, "{from} {}", names.len());
    }
}
