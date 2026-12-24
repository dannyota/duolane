use super::*;
use crate::claude_accounts::profile_state::Roster;
use crate::monitor::mock_state;
use crate::monitor::snapshot::MonitorSnapshot;
use crate::tui::mouse::MouseTargets;
use crate::tui::mouse_tests::app_for_accounts_test;
use crate::tui::tests::{buffer_text, draw};
use crate::tui::{
    MonitorApp, MonitorPhase, PANEL_BG, SELECTED_BG, TEAL, YELLOW, render_with_banner_at,
};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use jiff::tz::{TimeZone, offset};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

impl Accounts {
    pub(super) fn reminder_enabled(&self) -> bool {
        self.session_reminder.enabled
    }

    pub(super) fn set_test_reminder_enabled(&mut self, enabled: bool) {
        self.session_reminder.enabled = enabled;
    }

    pub(super) fn reminder_profile(&self) -> Option<&str> {
        self.session_reminder
            .active
            .as_ref()
            .map(|active| active.profile.as_str())
    }

    pub(super) fn reminder_focused_uuid(&self) -> Option<&str> {
        self.session_reminder
            .active
            .as_ref()
            .and_then(|active| active.focused_uuid.as_deref())
    }

    pub(super) fn reminder_probe_busy(&self) -> bool {
        self.session_reminder.worker.is_some()
    }

    pub(super) fn reminder_probe_starts(&self) -> usize {
        self.session_reminder.probe_starts.load(Ordering::SeqCst)
    }

    pub(super) fn reminder_drawn_rows(&self) -> Vec<(Rect, String)> {
        self.session_reminder
            .active
            .as_ref()
            .map(|active| active.drawn_rows.clone())
            .unwrap_or_default()
    }

    pub(super) fn reminder_drawn_buttons(&self) -> Vec<(Rect, KeyCode)> {
        self.session_reminder
            .active
            .as_ref()
            .map(|active| active.drawn_buttons.clone())
            .unwrap_or_default()
    }
}

#[path = "session_reminder_probe_tests.rs"]
mod probe;
#[path = "session_reminder_ui_tests.rs"]
mod ui;

pub(super) const T0: u64 = 1_798_113_600;
pub(super) const WATCHDOG: Duration = Duration::from_secs(15);
pub(super) const UUID_A: &str = "550e8400-e29b-41d4-a716-446655440001";
pub(super) const UUID_B: &str = "550e8400-e29b-41d4-a716-446655440002";
pub(super) const UUID_C: &str = "550e8400-e29b-41d4-a716-446655440003";
pub(super) const UUID_D: &str = "550e8400-e29b-41d4-a716-446655440004";
pub(super) const LAUNCH_1: &str = "0123456789abcdef0123456789abcdef";
pub(super) const LAUNCH_2: &str = "1123456789abcdef0123456789abcdef";
pub(super) const LAUNCH_3: &str = "2123456789abcdef0123456789abcdef";
pub(super) const LAUNCH_4: &str = "3123456789abcdef0123456789abcdef";

pub(super) fn time_at(secs: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(secs)
}

pub(super) fn tz(hours: i8) -> TimeZone {
    TimeZone::fixed(offset(hours))
}

pub(super) fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

pub(super) fn click(column: u16, row: u16) -> MouseEvent {
    MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column,
        row,
        modifiers: KeyModifiers::NONE,
    }
}

pub(super) fn temp_state() -> (tempfile::TempDir, PathBuf) {
    let root = tempfile::tempdir().unwrap();
    let state = root.path().join("state");
    std::fs::create_dir(&state).unwrap();
    std::fs::set_permissions(&state, std::fs::Permissions::from_mode(0o700)).unwrap();
    (root, state)
}

pub(super) fn write_private(path: &Path, text: &str) {
    std::fs::write(path, text).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
}

pub(super) fn live_launch(
    state: &Path,
    id: &str,
    profile: Option<&str>,
    session: Option<&str>,
) -> (PathBuf, std::fs::File) {
    let launches = state.join("launches");
    let dir = launches.join(id);
    std::fs::create_dir_all(&dir).unwrap();
    for path in [&launches, &dir] {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    if let Some(session) = session {
        write_private(&dir.join("session"), session);
    }
    if let Some(profile) = profile {
        write_private(&dir.join("profile"), profile);
    }
    write_private(&dir.join("liveness.lock"), "");
    let lock = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(dir.join("liveness.lock"))
        .unwrap();
    rustix::fs::flock(&lock, rustix::fs::FlockOperation::NonBlockingLockExclusive).unwrap();
    (dir, lock)
}

pub(super) fn snapshot_sessions(rows: &[(Option<&str>, Option<&str>, u64)]) -> MonitorSnapshot {
    let mut snap: MonitorSnapshot = mock_state().into();
    let template = snap.sessions[0].clone();
    snap.sessions = rows
        .iter()
        .map(|(session_id, project, last_seen)| {
            let mut row = template.clone();
            row.session_id = session_id.map(str::to_owned);
            row.project = project.map(str::to_owned);
            row.last_seen = time_at(*last_seen);
            row
        })
        .collect();
    snap
}

pub(super) type RosterTuple = (Vec<String>, BTreeMap<String, String>, String, bool);

pub(super) fn make_roster(names: &[&str], selected: &str, overridden: bool) -> RosterTuple {
    (
        names.iter().map(|n| (*n).to_owned()).collect(),
        names
            .iter()
            .map(|n| {
                let id = if *n == "default" { "default" } else { "test" };
                ((*n).to_owned(), id.to_owned())
            })
            .collect(),
        selected.to_owned(),
        overridden,
    )
}

pub(super) fn build_app(
    names: &[&str],
    selected: &str,
    state_dir: &Path,
    roster: Arc<Mutex<RosterTuple>>,
) -> MonitorApp {
    let mut accounts = Accounts::new(true);
    accounts.set_test_reminder_enabled(true);
    accounts.test_roster = super::super::quick::TestRoster::InMemory;
    accounts.identity_checked = Some(Instant::now() + Duration::from_secs(3600));
    accounts.names = names.iter().map(|n| (*n).to_owned()).collect();
    accounts.selected = selected.to_owned();
    accounts.identities = names
        .iter()
        .map(|n| {
            let id = if *n == "default" { "default" } else { "test" };
            ((*n).to_owned(), id.to_owned())
        })
        .collect();
    accounts.test_now = Some(time_at(T0));
    accounts.session_switch.state_dir = Some(state_dir.to_path_buf());
    accounts.session_switch.answer_wait = Some(Duration::from_secs(5));
    accounts.session_switch.roster_loader =
        Some(Arc::new(move || Ok(roster.lock().unwrap().clone())));
    let mut app = app_for_accounts_test(accounts);
    let (tx, _rx) = tokio::sync::oneshot::channel();
    app.shutdown = Some(tx);
    app.usage_open = false;
    app
}

pub(super) fn set_verified_accounts(app: &mut MonitorApp, profiles: &[(&str, &str)]) {
    let owned: Vec<(String, String)> = profiles
        .iter()
        .map(|(name, email)| {
            (
                (*name).to_owned(),
                format!(r#"{{"loggedIn":true,"email":"{email}","orgId":"org"}}"#),
            )
        })
        .collect();
    let refs: Vec<(&str, &str)> = owned
        .iter()
        .map(|(name, json)| (name.as_str(), json.as_str()))
        .collect();
    app.accounts.details.set_checked(Roster::from_status(&refs));
}

pub(super) fn wait_reminder(app: &mut MonitorApp) {
    let deadline = Instant::now() + WATCHDOG;
    while Instant::now() < deadline {
        app.poll_accounts();
        if !app.accounts.reminder_probe_busy() {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("reminder probe did not finish");
}

pub(super) fn wait_switch(app: &mut MonitorApp) {
    let deadline = Instant::now() + WATCHDOG;
    while Instant::now() < deadline {
        app.poll_accounts();
        if !app.accounts.action_busy() {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("session switch worker did not finish");
}

pub(super) fn footer_line(buffer: &Buffer) -> String {
    let y = buffer.area.bottom().saturating_sub(1);
    (buffer.area.left()..buffer.area.right())
        .map(|x| buffer[(x, y)].symbol())
        .collect::<String>()
}

pub(super) fn draw_frame(
    app: &mut MonitorApp,
    state: &MonitorSnapshot,
    width: u16,
    height: u16,
    now_secs: u64,
    error: Option<&str>,
) -> (Buffer, MouseTargets) {
    app.accounts.test_now = Some(time_at(now_secs));
    let mut targets = MouseTargets::default();
    let buffer = draw(width, height, |frame| {
        targets = render_with_banner_at(frame, app, state, error, time_at(now_secs), tz(0));
    });
    (buffer, targets)
}

#[test]
fn o_opens_overlay_and_s_switches_from_overview_and_usage_preferring_saved_selection() {
    let (_root, state_dir) = temp_state();
    let (_d1, _l1) = live_launch(&state_dir, LAUNCH_1, Some("work"), Some(UUID_A));
    let (_d2, l2) = live_launch(&state_dir, LAUNCH_2, Some("work"), Some(UUID_B));
    let snap = snapshot_sessions(&[
        (Some(UUID_A), Some("/p/duolane"), T0 - 120),
        (Some(UUID_B), Some("/p/api"), T0 - 900),
    ]);
    let roster = Arc::new(Mutex::new(make_roster(
        &["work", "personal", "backup"],
        "personal",
        false,
    )));
    let mut app = build_app(
        &["work", "personal", "backup"],
        "work",
        &state_dir,
        roster.clone(),
    );
    set_verified_accounts(
        &mut app,
        &[
            ("work", "work@example.com"),
            ("personal", "personal@example.com"),
            ("backup", "backup@example.com"),
        ],
    );
    app.accounts.live = Some(super::super::live_usage::LiveUsage::new(
        |name, _| {
            Ok(crate::claude_accounts::live_usage::LiveAccount {
                email: format!("{name}@example.com"),
                organization: "org".into(),
            })
        },
        |name, _, _| {
            let pct = match name {
                "backup" => 10,
                "personal" => 50,
                _ => 90,
            };
            Ok(crate::claude_accounts::live_usage::LiveClaudeUsage {
                observed: jiff::Timestamp::from_second(T0 as i64).unwrap(),
                five_hour: Some(crate::claude_accounts::live_usage::LiveWindow {
                    used_percent: pct,
                    resets_at: None,
                }),
                seven_day: None,
            })
        },
        |_| Err(crate::providers::codex::live_usage::LiveChatGptFailure::NotConfigured.into()),
    ));
    let names = app.accounts.names.clone();
    let identities = app.accounts.identities.clone();
    app.accounts
        .live
        .as_mut()
        .unwrap()
        .open(&names, &identities, time_at(T0));
    let deadline = Instant::now() + WATCHDOG;
    while Instant::now() < deadline {
        app.accounts.refresh_if_due_at(time_at(T0));
        if app.accounts.current_states_at(time_at(T0))[2].suggested {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(app.accounts.current_states_at(time_at(T0))[2].suggested);
    app.accounts.close();

    app.handle_key(key(KeyCode::Char('o')), &snap);
    assert!(!app.accounts.reminder_open());

    app.show_help = true;
    let (help_buf, _) = draw_frame(&mut app, &snap, 80, 24, T0, None);
    let help_text = buffer_text(&help_buf);
    assert!(help_text.contains(" o "), "{help_text}");
    assert!(help_text.contains("Esc"), "{help_text}");
    app.show_help = false;

    app.accounts.use_focused_with("personal", |_, _| Ok(()));
    wait_reminder(&mut app);
    assert!(app.accounts.has_session_reminder());

    for block in [0u8, 1, 2, 3] {
        match block {
            0 => app.show_help = true,
            1 => app.show_setup = true,
            2 => app.accounts.open_picker(),
            _ => {
                app.usage_open = true;
                app.accounts.action_key('a');
            }
        }
        app.handle_key(key(KeyCode::Char('o')), &snap);
        assert!(!app.accounts.reminder_open());
        app.show_help = false;
        app.show_setup = false;
        if app.accounts.picker_open() || app.accounts.typing() {
            app.handle_key(key(KeyCode::Esc), &snap);
        }
        app.usage_open = false;
    }

    app.handle_key(key(KeyCode::Char('O')), &snap);
    assert!(app.accounts.reminder_open());
    assert_eq!(
        app.mouse_layer(),
        crate::tui::monitor_selection::MonitorLayer::Blocked
    );
    app.handle_key(key(KeyCode::Char('s')), &snap);
    assert!(app.accounts.reminder_open());
    assert!(!app.accounts.action_busy());
    assert!(!app.accounts.switching_in_place());

    let (_, targets) = draw_frame(&mut app, &snap, 100, 24, T0, None);
    let rows = app.accounts.reminder_drawn_rows();
    assert_eq!(rows.len(), 2);
    app.handle_mouse_sized(click(0, 0), &snap, &targets, (100, 24));
    assert!(app.accounts.reminder_open());
    assert_eq!(app.accounts.reminder_focused_uuid(), Some(UUID_A));

    let row2 = rows[1].0;
    app.handle_mouse_sized(click(row2.x + 1, row2.y), &snap, &targets, (99, 24));
    assert_eq!(app.accounts.reminder_focused_uuid(), Some(UUID_A));
    app.handle_mouse_sized(click(row2.x + 1, row2.y), &snap, &targets, (100, 24));
    assert_eq!(app.accounts.reminder_focused_uuid(), Some(UUID_B));

    app.handle_key(key(KeyCode::Char('k')), &snap);
    assert_eq!(app.accounts.reminder_focused_uuid(), Some(UUID_A));
    app.handle_key(key(KeyCode::Char('j')), &snap);
    assert_eq!(app.accounts.reminder_focused_uuid(), Some(UUID_B));

    app.show_help = true;
    app.handle_key(key(KeyCode::Char('d')), &snap);
    assert!(app.accounts.has_session_reminder() && app.accounts.reminder_open());
    app.handle_key(key(KeyCode::Esc), &snap);
    assert!(!app.show_help && app.accounts.reminder_open());

    let switch_rect = app
        .accounts
        .reminder_drawn_buttons()
        .into_iter()
        .find(|(_, code)| *code == KeyCode::Char('s'))
        .unwrap()
        .0;
    app.handle_mouse_sized(
        click(switch_rect.x + 1, switch_rect.y),
        &snap,
        &targets,
        (100, 24),
    );
    assert!(!app.accounts.reminder_open());
    wait_switch(&mut app);
    assert!(app.usage_open);
    assert!(app.accounts.switching_in_place());
    assert_eq!(
        app.accounts
            .pending
            .as_ref()
            .map(|(target, _)| target.as_str()),
        Some("personal")
    );
    app.handle_key(key(KeyCode::Esc), &snap);
    assert!(!app.accounts.confirming());

    app.handle_key(key(KeyCode::Char('o')), &snap);
    assert!(app.accounts.reminder_open());
    app.handle_key(key(KeyCode::Char('s')), &snap);
    assert!(app.accounts.reminder_open());
    assert!(!app.accounts.action_busy());
    assert!(!app.accounts.switching_in_place());
    draw_frame(&mut app, &snap, 100, 24, T0, None);
    let gate = Arc::new(AtomicBool::new(false));
    let gate_clone = gate.clone();
    let roster_clone = roster.clone();
    app.accounts.session_switch.roster_loader = Some(Arc::new(move || {
        while !gate_clone.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(1));
        }
        Ok(roster_clone.lock().unwrap().clone())
    }));
    app.handle_key(key(KeyCode::Char('S')), &snap);
    assert!(!app.accounts.reminder_open());
    assert!(app.accounts.overview_banner().is_none());
    app.handle_key(key(KeyCode::Char('o')), &snap);
    assert!(!app.accounts.reminder_open());
    let (checking_buf, _) = draw_frame(&mut app, &snap, 100, 24, T0, None);
    assert!(buffer_text(&checking_buf).contains("Checking api…"));
    gate.store(true, Ordering::SeqCst);
    wait_switch(&mut app);
    assert!(app.usage_open && app.accounts.switching_in_place());
    assert_eq!(
        app.accounts
            .pending
            .as_ref()
            .map(|(target, _)| target.as_str()),
        Some("personal")
    );

    let (confirm_buf, _) = draw_frame(&mut app, &snap, 100, 24, T0, None);
    assert!(buffer_text(&confirm_buf).contains("Switch session"));
    let (pub_tx, pub_rx) = mpsc::channel();
    app.accounts.session_switch.on_published = Some(pub_tx);
    let roster_submit = roster.clone();
    app.accounts.session_switch.roster_loader =
        Some(Arc::new(move || Ok(roster_submit.lock().unwrap().clone())));
    let probes_before = app.accounts.reminder_probe_starts();
    app.handle_key_sized(key(KeyCode::Enter), &snap, (100, 24), (100, 24));
    pub_rx.recv_timeout(WATCHDOG).unwrap();
    let req = crate::intercept::test_read_request_in(&state_dir, LAUNCH_2)
        .unwrap()
        .unwrap();
    crate::intercept::test_publish_result_in(
        &state_dir,
        LAUNCH_2,
        &req.id,
        crate::intercept::SwitchStatus::Accepted,
        "switching",
    )
    .unwrap();
    wait_switch(&mut app);
    wait_reminder(&mut app);
    assert!(app.accounts.reminder_probe_starts() > probes_before);

    let tx_drop = app.accounts.set_test_submit_worker(Some("Checking api"));
    drop(tx_drop);
    app.poll_accounts();
    assert!(app.accounts.overview_banner().is_none());
    let (disc_buf, _) = draw_frame(&mut app, &snap, 100, 24, T0, None);
    assert!(buffer_text(&disc_buf).contains("Session switch failed unexpectedly"));

    set_verified_accounts(
        &mut app,
        &[
            ("work", "same@example.com"),
            ("personal", "same@example.com"),
            ("backup", "backup@example.com"),
        ],
    );
    app.handle_key(key(KeyCode::Char('o')), &snap);
    draw_frame(&mut app, &snap, 100, 24, T0, None);
    app.handle_key(key(KeyCode::Char('s')), &snap);
    wait_switch(&mut app);
    assert!(app.usage_open && app.accounts.switching_in_place());
    assert_eq!(
        app.accounts
            .pending
            .as_ref()
            .map(|(target, _)| target.as_str()),
        Some("backup")
    );
    app.handle_key(key(KeyCode::Esc), &snap);

    app.handle_key(key(KeyCode::Char('o')), &snap);
    draw_frame(&mut app, &snap, 100, 24, T0, None);
    let block_gate = Arc::new(AtomicBool::new(false));
    let block_gate_clone = block_gate.clone();
    let roster_block = roster.clone();
    app.accounts.session_switch.roster_loader = Some(Arc::new(move || {
        while !block_gate_clone.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(1));
        }
        Ok(roster_block.lock().unwrap().clone())
    }));
    app.handle_key(key(KeyCode::Char('s')), &snap);
    app.show_help = true;
    block_gate.store(true, Ordering::SeqCst);
    wait_switch(&mut app);
    assert!(!app.accounts.confirming());
    app.show_help = false;

    app.accounts.session_switch.roster_loader =
        Some(Arc::new(move || Ok(roster.lock().unwrap().clone())));
    app.handle_key(key(KeyCode::Char('o')), &snap);
    wait_reminder(&mut app);
    let (_, targets) = draw_frame(&mut app, &snap, 100, 24, T0, None);
    let stale_switch_rect = app
        .accounts
        .reminder_drawn_buttons()
        .into_iter()
        .find(|(_, code)| *code == KeyCode::Char('s'))
        .unwrap()
        .0;
    assert_eq!(app.accounts.reminder_focused_uuid(), Some(UUID_B));
    drop(l2);
    app.accounts.test_now = Some(time_at(T0 + 2));
    wait_reminder(&mut app);
    app.handle_key(key(KeyCode::Char('s')), &snap);
    assert!(app.accounts.reminder_open());
    assert!(!app.accounts.action_busy());
    assert!(!app.accounts.switching_in_place());
    app.handle_mouse_sized(
        click(stale_switch_rect.x + 1, stale_switch_rect.y),
        &snap,
        &targets,
        (100, 24),
    );
    assert!(app.accounts.reminder_open());
    assert!(!app.accounts.action_busy());
    assert!(!app.accounts.switching_in_place());
    draw_frame(&mut app, &snap, 100, 24, T0 + 2, None);
    assert_eq!(app.accounts.reminder_focused_uuid(), Some(UUID_A));
    app.handle_key(key(KeyCode::Char('s')), &snap);
    assert!(!app.accounts.reminder_open());
    wait_switch(&mut app);
    assert!(app.accounts.switching_in_place());
}
