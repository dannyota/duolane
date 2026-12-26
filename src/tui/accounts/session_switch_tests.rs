use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::label;
use crate::claude_accounts::profile_state::Roster;
use crate::monitor::mock_state;
use crate::monitor::snapshot::MonitorSnapshot;
use crate::tui::accounts::Accounts;
use crate::tui::mouse::MouseTargets;
use crate::tui::mouse_tests::app;
use crate::tui::tests::{buffer_text, draw};
use crate::tui::{FocusPane, MonitorApp, render, render_with_banner};

const WATCHDOG: Duration = crate::test_watchdog::TEST_WATCHDOG;
const LAUNCH_A: &str = "0123456789abcdef0123456789abcdef";
const LAUNCH_B: &str = "1123456789abcdef0123456789abcdef";
const SESSION: &str = "550e8400-e29b-41d4-a716-446655440000";
const SESSION_UPPER: &str = "550E8400-E29B-41D4-A716-446655440000";

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn temp_state() -> (tempfile::TempDir, PathBuf) {
    let root = tempfile::tempdir().unwrap();
    let state = root.path().join("state");
    std::fs::create_dir(&state).unwrap();
    std::fs::set_permissions(&state, std::fs::Permissions::from_mode(0o700)).unwrap();
    (root, state)
}

fn live_launch(state: &Path, id: &str, profile: &str, session: &str) -> (PathBuf, std::fs::File) {
    let launches = state.join("launches");
    let dir = launches.join(id);
    std::fs::create_dir_all(&dir).unwrap();
    for path in [&launches, &dir] {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let write = |name: &str, text: &str| {
        let path = dir.join(name);
        std::fs::write(&path, text).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    };
    write("session", session);
    write("profile", profile);
    write("liveness.lock", "");
    let lock = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(dir.join("liveness.lock"))
        .unwrap();
    rustix::fs::flock(&lock, rustix::fs::FlockOperation::NonBlockingLockExclusive).unwrap();
    (dir, lock)
}

fn snapshot_with_session(session_id: Option<&str>, project: Option<&str>) -> MonitorSnapshot {
    let mut state: MonitorSnapshot = mock_state().into();
    state.sessions.truncate(1);
    state.sessions[0].session_id = session_id.map(str::to_owned);
    state.sessions[0].project = project.map(str::to_owned);
    state
}

type RosterData = (Vec<String>, BTreeMap<String, String>, String, bool);

fn roster_data(
    names: &[&str],
    identities: &[(&str, &str)],
    selected: &str,
    overridden: bool,
) -> RosterData {
    (
        names.iter().map(|name| (*name).to_owned()).collect(),
        identities
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect(),
        selected.to_owned(),
        overridden,
    )
}

fn configure_accounts(accounts: &mut Accounts, state_dir: &Path, roster: Arc<Mutex<RosterData>>) {
    let (names, identities, selected, overridden) = roster.lock().unwrap().clone();
    accounts.local = true;
    accounts.names = names;
    accounts.identities = identities;
    accounts.selected = selected;
    accounts.overridden = overridden;
    accounts.session_switch.state_dir = Some(state_dir.to_path_buf());
    accounts.session_switch.answer_wait = Some(Duration::from_secs(10));
    accounts.session_switch.roster_loader =
        Some(Arc::new(move || Ok(roster.lock().unwrap().clone())));
}

fn wait_worker(app: &mut MonitorApp) {
    let deadline = Instant::now() + WATCHDOG;
    while Instant::now() < deadline {
        app.poll_accounts();
        if !app.accounts.action_busy() {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("session switch worker did not finish");
}

#[test]
fn session_switch_shortcut_scope_and_non_clickable_hint() {
    let (_root, state_dir) = temp_state();
    let roster = Arc::new(Mutex::new(roster_data(
        &["default", "backup"],
        &[("default", "id-default"), ("backup", "id-backup")],
        "default",
        false,
    )));
    let state = snapshot_with_session(Some(SESSION), Some("/home/toy/shop"));
    let mut app = app();
    configure_accounts(&mut app.accounts, &state_dir, roster.clone());

    let mut targets = MouseTargets::default();
    let screen = draw(160, 30, |frame| targets = render(frame, &mut app, &state));
    let text = buffer_text(&screen);
    assert!(text.contains("s session"));
    assert!(
        !targets
            .keys
            .iter()
            .any(|(_, code)| *code == KeyCode::Char('s'))
    );

    app.focus = FocusPane::Recent;
    let text = buffer_text(&draw(160, 30, |frame| {
        render(frame, &mut app, &state);
    }));
    assert!(!text.contains("s session"));
    app.handle_key(key(KeyCode::Char('s')), &state);
    assert!(app.accounts.overview_banner().is_none() && !app.usage_open);

    app.focus = FocusPane::Sessions;
    let empty = MonitorSnapshot {
        sessions: Vec::new(),
        ..state.clone()
    };
    let text = buffer_text(&draw(160, 30, |frame| {
        render(frame, &mut app, &empty);
    }));
    assert!(!text.contains("s session"));
    app.handle_key(key(KeyCode::Char('s')), &empty);
    assert!(app.accounts.overview_banner().is_none());

    app.show_help = true;
    let text = buffer_text(&draw(160, 30, |frame| {
        render(frame, &mut app, &state);
    }));
    assert!(!text.contains("s session"));
    app.handle_key(key(KeyCode::Char('s')), &state);
    assert!(app.accounts.overview_banner().is_none());
    app.show_help = false;

    app.accounts.overridden = true;
    let text = buffer_text(&draw(160, 30, |frame| {
        render(frame, &mut app, &state);
    }));
    assert!(!text.contains("s session"));
    app.accounts.overridden = false;

    app.accounts.local = false;
    let text = buffer_text(&draw(160, 30, |frame| {
        render(frame, &mut app, &state);
    }));
    assert!(!text.contains("s session"));
    app.handle_key(key(KeyCode::Char('s')), &state);
    assert!(app.accounts.overview_banner().is_none() && !app.usage_open);
}

#[test]
fn overview_banner_refusal_stays_in_overview_clears_on_view_change_and_yields_to_connection_error()
{
    let (_root, state_dir) = temp_state();
    let roster = Arc::new(Mutex::new(roster_data(
        &["default"],
        &[("default", "id-default")],
        "default",
        false,
    )));
    let mut app = app();
    configure_accounts(&mut app.accounts, &state_dir, roster.clone());

    let bad_uuid = snapshot_with_session(Some("not-a-uuid"), Some("/home/toy/shop"));
    app.handle_key(key(KeyCode::Char('s')), &bad_uuid);
    assert!(!app.usage_open && !app.accounts.confirming());
    assert!(
        app.accounts
            .overview_banner()
            .unwrap()
            .contains("valid UUID")
    );

    let missing = snapshot_with_session(Some(SESSION), Some("/home/toy/shop"));
    app.handle_key(key(KeyCode::Char('s')), &missing);
    wait_worker(&mut app);
    assert!(!app.usage_open && !app.accounts.confirming());
    assert!(
        app.accounts
            .overview_banner()
            .unwrap()
            .contains("not started by duolane claude")
    );

    let (_dir_a, _live_a) = live_launch(&state_dir, LAUNCH_A, "default", SESSION);
    let (_dir_b, _live_b) = live_launch(&state_dir, LAUNCH_B, "default", SESSION);
    app.handle_key(key(KeyCode::Char('s')), &missing);
    wait_worker(&mut app);
    assert!(!app.usage_open && !app.accounts.confirming());
    assert!(
        app.accounts
            .overview_banner()
            .unwrap()
            .contains("Multiple live launches")
    );
    drop(_live_b);

    app.handle_key(key(KeyCode::Char('s')), &missing);
    wait_worker(&mut app);
    assert!(!app.usage_open && !app.accounts.confirming());
    assert!(
        app.accounts
            .overview_banner()
            .unwrap()
            .contains("No other account")
    );

    let mut targets = MouseTargets::default();
    let screen = draw(120, 24, |frame| {
        targets = render_with_banner(frame, &mut app, &missing, None);
    });
    assert!(buffer_text(&screen).contains("No other account"));
    assert!(!targets.keys.iter().any(|(rect, _)| rect.y == 23));

    let err_screen = draw(120, 24, |frame| {
        render_with_banner(frame, &mut app, &missing, Some("proxy offline"));
    });
    let err_text = buffer_text(&err_screen);
    assert!(err_text.contains("Reconnecting; showing last snapshot: proxy offline"));
    assert!(!err_text.contains("No other account"));

    app.handle_key(key(KeyCode::Char('u')), &missing);
    assert!(app.usage_open && app.accounts.overview_banner().is_none());
    app.handle_key(key(KeyCode::Esc), &missing);
    assert!(!app.usage_open && app.accounts.overview_banner().is_none());

    assert_eq!(label(Some("/home/toy/duolane/"), "abc"), "duolane");
    assert_eq!(label(Some("toy\u{1b}[2J"), "abc"), "toy");
    assert_eq!(label(None, "0b9c2f7e-1d3a"), "0b9c2f7e");
}

#[test]
fn new_target_after_n_needs_its_own_confirming_key() {
    use crate::tui::input::script::{Script, key as event};
    let (_root, state_dir) = temp_state();
    let (_dir, _live) = live_launch(&state_dir, LAUNCH_A, "default", SESSION);
    let roster = Arc::new(Mutex::new(roster_data(
        &["default", "backup", "work"],
        &[
            ("default", "default"),
            ("backup", "id-backup"),
            ("work", "id-work"),
        ],
        "default",
        false,
    )));
    let state = snapshot_with_session(Some(SESSION), Some("/home/toy/shop"));
    let mut app = app();
    configure_accounts(&mut app.accounts, &state_dir, roster);
    app.handle_key(key(KeyCode::Char('s')), &state);
    wait_worker(&mut app);
    let target = |app: &MonitorApp| app.accounts.pending.as_ref().map(|(name, ..)| name.clone());
    let first = target(&app);
    let play = |app: &mut MonitorApp, events: &[(u64, KeyCode)]| {
        let mut input = Script::new(events.iter().map(|(at, code)| (*at, event(*code))));
        loop {
            draw(120, 44, |frame| render(frame, app, &state));
            let read = app.next_input(&mut input, Duration::from_millis(250));
            match read.unwrap() {
                Some(crossterm::event::Event::Key(key)) => {
                    app.handle_key(key, &state);
                }
                _ if input.left() == 0 => return,
                _ => {}
            }
        }
    };
    play(
        &mut app,
        &[(400, KeyCode::Char('n')), (400, KeyCode::Enter)],
    );
    let second = target(&app);
    assert!(first.is_some() && second.is_some() && second != first);
    assert!(app.accounts.confirming() && !app.accounts.action_busy());
    play(&mut app, &[(400, KeyCode::Enter)]);
    assert!(!app.accounts.confirming());
}

#[test]
fn targets_and_n_cycle_use_launch_profile_not_saved_selection_and_update_identity() {
    let (_root, state_dir) = temp_state();
    let (_dir, _live) = live_launch(&state_dir, LAUNCH_A, "default", SESSION);
    let roster = Arc::new(Mutex::new(roster_data(
        &["default", "same", "out", "backup", "work"],
        &[
            ("default", "default"),
            ("same", "test"),
            ("out", "test"),
            ("backup", "id-backup"),
            ("work", "id-work"),
        ],
        "work",
        false,
    )));
    let state = snapshot_with_session(Some(SESSION_UPPER), Some("/home/toy/shop"));
    let mut app = app();
    configure_accounts(&mut app.accounts, &state_dir, roster);
    let details = Roster::from_status(&[
        (
            "default",
            r#"{"loggedIn":true,"email":"a@x","orgId":"org1"}"#,
        ),
        ("same", r#"{"loggedIn":true,"email":"a@x","orgId":"org1"}"#),
        ("out", r#"{"loggedIn":false}"#),
        (
            "backup",
            r#"{"loggedIn":true,"email":"b@x","orgId":"org2"}"#,
        ),
        ("work", r#"{"loggedIn":true,"email":"c@x","orgId":"org3"}"#),
    ]);
    app.accounts.details.set_checked(details);

    app.handle_key(key(KeyCode::Char('s')), &state);
    wait_worker(&mut app);

    assert!(app.usage_open);
    assert!(app.accounts.confirming());
    assert_eq!(
        app.accounts
            .pending
            .as_ref()
            .map(|(name, ..)| name.as_str()),
        Some("backup")
    );
    assert_eq!(
        app.accounts
            .session_switch
            .in_place
            .as_ref()
            .and_then(|value| value.target_identity.as_deref()),
        Some("id-backup")
    );

    let text = buffer_text(&draw(80, 24, |frame| {
        app.accounts.render_confirmation(frame, frame.area());
    }));
    assert!(text.contains("Switch session"));
    assert!(text.contains("Resume shop under"));
    assert!(text.contains("backup"));
    assert!(text.contains(SESSION));

    app.handle_key(key(KeyCode::Char('n')), &state);
    assert_eq!(
        app.accounts
            .pending
            .as_ref()
            .map(|(name, ..)| name.as_str()),
        Some("work")
    );
    assert_eq!(
        app.accounts
            .session_switch
            .in_place
            .as_ref()
            .and_then(|value| value.target_identity.as_deref()),
        Some("id-work")
    );

    app.handle_key(key(KeyCode::Char('n')), &state);
    assert_eq!(
        app.accounts
            .pending
            .as_ref()
            .map(|(name, ..)| name.as_str()),
        Some("backup")
    );
    assert_eq!(
        app.accounts
            .session_switch
            .in_place
            .as_ref()
            .and_then(|value| value.target_identity.as_deref()),
        Some("id-backup")
    );
}

#[test]
fn enter_rechecks_terminal_size_live_launch_roster_and_identity_before_publishing() {
    let (_root, state_dir) = temp_state();
    let (dir, _live) = live_launch(&state_dir, LAUNCH_A, "default", SESSION);
    let roster = Arc::new(Mutex::new(roster_data(
        &["default", "backup"],
        &[("default", "id-default"), ("backup", "id-backup-1")],
        "default",
        false,
    )));
    let state = snapshot_with_session(Some(SESSION), Some("/home/toy/shop"));
    let mut app = app();
    configure_accounts(&mut app.accounts, &state_dir, roster.clone());

    app.handle_key(key(KeyCode::Char('s')), &state);
    wait_worker(&mut app);
    draw(80, 24, |frame| {
        app.accounts.render_confirmation(frame, frame.area());
    });
    assert!(app.accounts.confirmation_visible());

    app.handle_key_sized(key(KeyCode::Enter), &state, (90, 24), (80, 24));
    assert!(app.accounts.confirming());
    assert!(!dir.join("request").exists());

    roster
        .lock()
        .unwrap()
        .1
        .insert("backup".into(), "id-backup-2".into());
    app.handle_key_sized(key(KeyCode::Enter), &state, (80, 24), (80, 24));
    wait_worker(&mut app);
    assert!(!dir.join("request").exists());
    assert!(
        app.accounts
            .status
            .contains("changed since it was confirmed")
    );

    app.handle_key(key(KeyCode::Esc), &state);
    app.handle_key(key(KeyCode::Char('s')), &state);
    wait_worker(&mut app);
    draw(80, 24, |frame| {
        app.accounts.render_confirmation(frame, frame.area());
    });
    let (_dir_b, _live_b) = live_launch(&state_dir, LAUNCH_B, "default", SESSION);
    app.handle_key_sized(key(KeyCode::Enter), &state, (80, 24), (80, 24));
    wait_worker(&mut app);
    assert!(!dir.join("request").exists());
    assert!(app.accounts.status.contains("multiple live launches"));
    drop(_live_b);

    app.handle_key(key(KeyCode::Esc), &state);
    app.handle_key(key(KeyCode::Char('s')), &state);
    wait_worker(&mut app);
    draw(80, 24, |frame| {
        app.accounts.render_confirmation(frame, frame.area());
    });
    let (published_tx, published_rx) = mpsc::channel();
    app.accounts.session_switch.on_published = Some(published_tx);
    app.handle_key_sized(key(KeyCode::Enter), &state, (80, 24), (80, 24));
    assert_eq!(app.accounts.status, "Switching shop to backup…");

    published_rx.recv_timeout(WATCHDOG).unwrap();
    let req = crate::intercept::test_read_request_in(&state_dir, LAUNCH_A)
        .unwrap()
        .unwrap();
    assert_eq!(req.target, "backup");
    assert_eq!(req.session.as_deref(), Some(SESSION));
    assert_eq!(req.identity.as_deref(), Some("id-backup-2"));
    assert_eq!(app.accounts.selected, "default");

    crate::intercept::test_publish_result_in(
        &state_dir,
        LAUNCH_A,
        &req.id,
        crate::intercept::SwitchStatus::Accepted,
        "Switching",
    )
    .unwrap();

    wait_worker(&mut app);
    assert_eq!(
        app.accounts.status,
        "shop switching to backup in its terminal"
    );
    assert_eq!(app.accounts.selected, "default");
}

#[test]
fn worker_is_single_active_action_and_cancelled_and_joined_on_monitor_exit() {
    let (_root, state_dir) = temp_state();
    let (dir, _live) = live_launch(&state_dir, LAUNCH_A, "default", SESSION);
    let roster = Arc::new(Mutex::new(roster_data(
        &["default", "backup", "third"],
        &[
            ("default", "id-default"),
            ("backup", "id-backup"),
            ("third", "id-third"),
        ],
        "default",
        false,
    )));
    let state = snapshot_with_session(Some(SESSION), Some("/home/toy/shop"));
    let mut app = app();
    configure_accounts(&mut app.accounts, &state_dir, roster);
    app.accounts.session_switch.answer_wait = Some(Duration::from_secs(600));

    app.handle_key(key(KeyCode::Char('s')), &state);
    wait_worker(&mut app);
    draw(80, 24, |frame| {
        app.accounts.render_confirmation(frame, frame.area());
    });
    let (published_tx, published_rx) = mpsc::channel();
    app.accounts.session_switch.on_published = Some(published_tx);
    app.handle_key_sized(key(KeyCode::Enter), &state, (80, 24), (80, 24));
    assert!(app.accounts.action_busy());

    published_rx.recv_timeout(WATCHDOG).unwrap();
    assert!(
        crate::intercept::test_read_request_in(&state_dir, LAUNCH_A)
            .unwrap()
            .is_some()
    );

    app.accounts.read_details();
    app.accounts.action_key('l');
    assert!(app.accounts.controls.message().unwrap().contains("Busy:"));
    app.accounts.open_picker();
    assert!(!app.accounts.picker_open());

    app.accounts.focus = 2;
    app.handle_key(key(KeyCode::Enter), &state);
    assert!(!app.accounts.confirming());
    assert!(app.accounts.controls.message().unwrap().contains("Busy:"));
    assert_eq!(app.accounts.selected, "default");
    app.handle_key(key(KeyCode::Enter), &state);
    assert!(!app.accounts.confirming());
    assert_eq!(app.accounts.selected, "default");

    app.accounts.pending = Some(("third".into(), "default".into(), None));
    app.accounts.confirmation_visible = true;
    app.accounts
        .confirm_with(|_, _| panic!("selection save must not run while switch worker is busy"));
    assert!(!app.accounts.confirming());
    assert!(app.accounts.controls.message().unwrap().contains("Busy:"));
    assert_eq!(app.accounts.selected, "default");

    let started = Instant::now();
    app.begin_shutdown();
    assert!(started.elapsed() < Duration::from_secs(30));
    assert!(!app.accounts.action_busy());
    assert!(dir.join("request").exists());
}
