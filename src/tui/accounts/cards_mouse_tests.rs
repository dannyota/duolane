use super::super::*;
use crate::tui::mouse::{CardKind, CardRefresh};
use crate::tui::{MonitorPhase, render_with_banner};
use crossterm::event::{
    Event, KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

fn mouse(kind: MouseEventKind, column: u16, row: u16) -> MouseEvent {
    MouseEvent {
        kind,
        column,
        row,
        modifiers: KeyModifiers::NONE,
    }
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn press(app: &mut MonitorApp, state: &MonitorSnapshot, targets: &MouseTargets, x: u16, y: u16) {
    app.handle_mouse(
        mouse(MouseEventKind::Down(MouseButton::Left), x, y),
        state,
        targets,
    );
}

fn drag(app: &mut MonitorApp, state: &MonitorSnapshot, targets: &MouseTargets, x: u16, y: u16) {
    app.handle_mouse(
        mouse(MouseEventKind::Drag(MouseButton::Left), x, y),
        state,
        targets,
    );
}

fn release(app: &mut MonitorApp, state: &MonitorSnapshot, targets: &MouseTargets, x: u16, y: u16) {
    app.handle_mouse(
        mouse(MouseEventKind::Up(MouseButton::Left), x, y),
        state,
        targets,
    );
}

fn click(app: &mut MonitorApp, state: &MonitorSnapshot, targets: &MouseTargets, x: u16, y: u16) {
    press(app, state, targets, x, y);
    release(app, state, targets, x, y);
}

#[cfg(unix)]
fn click_sized(
    app: &mut MonitorApp,
    state: &MonitorSnapshot,
    targets: &MouseTargets,
    size: (u16, u16),
    x: u16,
    y: u16,
) {
    app.handle_mouse_sized(
        mouse(MouseEventKind::Down(MouseButton::Left), x, y),
        state,
        targets,
        size,
    );
    app.handle_mouse_sized(
        mouse(MouseEventKind::Up(MouseButton::Left), x, y),
        state,
        targets,
        size,
    );
}

fn frame_at(
    w: u16,
    h: u16,
    app: &mut MonitorApp,
    state: &MonitorSnapshot,
    now: SystemTime,
) -> (ratatui::buffer::Buffer, MouseTargets) {
    let mut targets = MouseTargets::default();
    let buf = draw(w, h, |frame| {
        targets = render_at(frame, app, state, now, jiff::tz::TimeZone::UTC);
    });
    (buf, targets)
}

#[cfg(unix)]
fn counting_live_app(now: SystemTime) -> (MonitorApp, Arc<Mutex<Vec<String>>>, Arc<AtomicUsize>) {
    use crate::claude_accounts::live_usage::{LiveClaudeUsage, LiveWindow};
    use crate::providers::codex::live_usage::{LiveChatGptUsage, LiveChatGptWindow};

    let claude_calls = Arc::new(Mutex::new(Vec::<String>::new()));
    let chat_calls = Arc::new(AtomicUsize::new(0));
    let claude_log = claude_calls.clone();
    let chat_count = chat_calls.clone();
    let observed = jiff::Timestamp::try_from(now - Duration::from_secs(120)).unwrap();
    let reset_5h = jiff::Timestamp::try_from(now + Duration::from_secs(7200)).unwrap();
    let reset_7d = jiff::Timestamp::try_from(now + Duration::from_secs(3 * 86_400)).unwrap();
    let reset_5h_secs = u64::try_from(reset_5h.as_second()).unwrap();
    let reset_7d_secs = u64::try_from(reset_7d.as_second()).unwrap();

    let mut app = live_monitor_app(
        now,
        &["default", "work"],
        "default",
        move |name| {
            claude_log.lock().unwrap().push(name.to_owned());
            Ok(LiveClaudeUsage {
                five_hour: Some(LiveWindow {
                    used_percent: 32,
                    resets_at: Some(reset_5h),
                }),
                seven_day: Some(LiveWindow {
                    used_percent: 54,
                    resets_at: Some(reset_7d),
                }),
                observed,
            })
        },
        move || {
            chat_count.fetch_add(1, Ordering::SeqCst);
            Ok(LiveChatGptUsage {
                account_tag: "acct-chat".into(),
                observed_at: now - Duration::from_secs(180),
                primary: Some(LiveChatGptWindow {
                    used_percent: Some(25.0),
                    window_seconds: 18_000,
                    reset_at: reset_5h_secs,
                }),
                secondary: Some(LiveChatGptWindow {
                    used_percent: Some(45.0),
                    window_seconds: 604_800,
                    reset_at: reset_7d_secs,
                }),
            })
        },
        &[("default", "a@example.com"), ("work", "b@example.com")],
    );
    app.accounts.live.as_mut().unwrap().expire_cooldowns();
    claude_calls.lock().unwrap().clear();
    chat_calls.store(0, Ordering::SeqCst);
    (app, claude_calls, chat_calls)
}

#[cfg(unix)]
fn drain_live(app: &mut MonitorApp, now: SystemTime) {
    let deadline = Instant::now() + crate::test_watchdog::TEST_WATCHDOG;
    loop {
        app.accounts.poll_live_at(now);
        if app.accounts.live_active_workers() == 0 {
            return;
        }
        assert!(Instant::now() < deadline, "live workers did not finish");
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[cfg(unix)]
fn button_rect(
    targets: &MouseTargets,
    matches: impl Fn(&CardRefresh) -> bool,
) -> ratatui::layout::Rect {
    targets
        .card_buttons
        .iter()
        .find(|button| matches(&button.source))
        .unwrap()
        .area
}

#[cfg(unix)]
#[test]
fn claude_card_button_refreshes_profile_only_and_armed_press_cancels_on_interrupts() {
    let now = fixed_now();
    let state: MonitorSnapshot = mock_state().into();
    let (mut app, claude_calls, chat_calls) = counting_live_app(now);

    let (buf, mut targets) = frame_at(120, 36, &mut app, &state, now);
    let claude_btn = button_rect(&targets, |src| matches!(src, CardRefresh::Claude(_)));
    let codex_btn = button_rect(&targets, |src| matches!(src, CardRefresh::Codex));
    let drawn_claude: String = (claude_btn.left()..claude_btn.right())
        .map(|x| buf[(x, claude_btn.y)].symbol())
        .collect();
    assert!(
        drawn_claude.starts_with("[↻") && drawn_claude.ends_with(']'),
        "{drawn_claude}"
    );
    let (bx, by) = (claude_btn.x, claude_btn.y);

    press(&mut app, &state, &targets, bx, by);
    drag(&mut app, &state, &targets, bx + 1, by);
    drag(&mut app, &state, &targets, bx, by);
    release(&mut app, &state, &targets, bx, by);
    drain_live(&mut app, now);
    assert!(claude_calls.lock().unwrap().is_empty());
    assert_eq!(chat_calls.load(Ordering::SeqCst), 0);
    assert!(app.active_resize.selection.selection.region().is_none());

    press(&mut app, &state, &targets, bx, by);
    app.handle_mouse(mouse(MouseEventKind::Moved, bx, by), &state, &targets);
    release(&mut app, &state, &targets, bx, by);
    drain_live(&mut app, now);
    assert!(claude_calls.lock().unwrap().is_empty());

    press(&mut app, &state, &targets, bx, by);
    app.handle_key(key(KeyCode::Char('j')), &state);
    release(&mut app, &state, &targets, bx, by);
    drain_live(&mut app, now);
    assert!(claude_calls.lock().unwrap().is_empty());

    press(&mut app, &state, &targets, bx, by);
    app.handle_terminal_change(&Event::FocusLost);
    release(&mut app, &state, &targets, bx, by);
    drain_live(&mut app, now);
    assert!(claude_calls.lock().unwrap().is_empty());

    press(&mut app, &state, &targets, bx, by);
    app.handle_terminal_change(&Event::Resize(130, 36));
    release(&mut app, &state, &targets, bx, by);
    drain_live(&mut app, now);
    assert!(claude_calls.lock().unwrap().is_empty());

    app.handle_mouse_sized(
        mouse(MouseEventKind::Down(MouseButton::Left), bx, by),
        &state,
        &targets,
        (120, 36),
    );
    app.handle_mouse_sized(
        mouse(MouseEventKind::Up(MouseButton::Left), bx, by),
        &state,
        &targets,
        (121, 36),
    );
    app.handle_mouse_sized(
        mouse(MouseEventKind::Up(MouseButton::Left), bx, by),
        &state,
        &targets,
        (120, 36),
    );
    drain_live(&mut app, now);
    assert!(claude_calls.lock().unwrap().is_empty());

    press(&mut app, &state, &targets, bx, by);
    app.show_help = true;
    frame_at(120, 36, &mut app, &state, now);
    app.show_help = false;
    release(&mut app, &state, &targets, bx, by);
    drain_live(&mut app, now);
    assert!(claude_calls.lock().unwrap().is_empty());

    press(&mut app, &state, &targets, bx, by);
    app.accounts.selected = "work".into();
    let (_, swapped) = frame_at(120, 36, &mut app, &state, now);
    release(&mut app, &state, &swapped, bx, by);
    drain_live(&mut app, now);
    assert!(claude_calls.lock().unwrap().is_empty());
    app.accounts.selected = "default".into();
    (_, targets) = frame_at(120, 36, &mut app, &state, now);

    click(&mut app, &state, &targets, bx, by);
    drain_live(&mut app, now);
    assert_eq!(*claude_calls.lock().unwrap(), vec!["default".to_owned()]);
    assert_eq!(chat_calls.load(Ordering::SeqCst), 0);

    click(&mut app, &state, &targets, bx, by);
    drain_live(&mut app, now);
    assert_eq!(claude_calls.lock().unwrap().len(), 1);

    app.accounts.live.as_mut().unwrap().expire_cooldowns();
    claude_calls.lock().unwrap().clear();
    chat_calls.store(0, Ordering::SeqCst);
    click(&mut app, &state, &targets, codex_btn.x, codex_btn.y);
    drain_live(&mut app, now);
    assert!(claude_calls.lock().unwrap().is_empty());
    assert_eq!(chat_calls.load(Ordering::SeqCst), 1);

    let mut attached = crate::tui::mouse_tests::app();
    let (_, attached_targets) = frame_at(120, 36, &mut attached, &state, now);
    assert!(attached_targets.card_buttons.is_empty());
}

#[test]
fn card_body_click_opens_usage_drag_selects_and_connections_body_does_nothing() {
    let now = fixed_now();
    let state: MonitorSnapshot = mock_state().into();
    let mut app = app();
    let (buf, mut targets) = frame_at(120, 36, &mut app, &state, now);
    let find_card = |t: &MouseTargets, kind: CardKind| {
        t.card_bodies
            .iter()
            .find(|card| card.card == kind)
            .copied()
            .unwrap()
    };
    let claude = find_card(&targets, CardKind::Claude);
    let codex = find_card(&targets, CardKind::Codex);
    let connections = find_card(&targets, CardKind::Connections);

    let (cx, cy) = (claude.body.x, claude.body.y);
    press(&mut app, &state, &targets, cx, cy);
    drag(&mut app, &state, &targets, cx + 5, cy);
    release(&mut app, &state, &targets, cx + 5, cy);
    assert!(!app.usage_open);
    assert_eq!(
        app.active_resize.selection.pending.as_deref(),
        Some("Unknow")
    );
    let (held, next_targets) = frame_at(120, 36, &mut app, &state, now);
    targets = next_targets;
    assert!(row_text(&held, claude.border.bottom() - 1).contains("SELECTED · frozen"));
    assert!(!row_text(&held, claude.border.y).contains("SELECTED · frozen"));
    assert!(row_text(&held, claude.border.y).contains("Claude"));
    app.handle_key(key(KeyCode::Esc), &state);

    let (qx, qy) = placeholder_position(&buf, "queue").unwrap();
    assert!(
        connections
            .body
            .contains(ratatui::layout::Position::new(qx, qy))
    );
    click(&mut app, &state, &targets, qx, qy);
    assert!(!app.usage_open);
    assert!(app.active_resize.selection.pending.is_none());

    press(&mut app, &state, &targets, qx, qy);
    drag(&mut app, &state, &targets, qx + 4, qy);
    release(&mut app, &state, &targets, qx + 4, qy);
    assert!(!app.usage_open);
    assert_eq!(
        app.active_resize.selection.pending.as_deref(),
        Some("queue")
    );
    app.handle_key(key(KeyCode::Esc), &state);

    (_, targets) = frame_at(120, 36, &mut app, &state, now);
    press(&mut app, &state, &targets, cx, cy);
    assert!(!app.usage_open);
    release(&mut app, &state, &targets, cx, cy);
    assert!(app.usage_open);

    app.handle_key(key(KeyCode::Esc), &state);
    assert!(!app.usage_open);
    (_, targets) = frame_at(120, 36, &mut app, &state, now);
    click(&mut app, &state, &targets, codex.body.x, codex.body.y);
    assert!(app.usage_open);
}

#[cfg(unix)]
#[test]
fn one_line_band_segment_click_slot_button_and_frozen_selection_mark() {
    let now = fixed_now();
    let state: MonitorSnapshot = mock_state().into();
    let (mut app, claude_calls, chat_calls) = counting_live_app(now);

    let (buf, mut targets) = frame_at(100, 30, &mut app, &state, now);
    let slot_start = 100 - 18;
    let slot_btn = button_rect(&targets, |src| matches!(src, CardRefresh::All));
    assert!(slot_btn.x >= slot_start && slot_btn.y == 1);

    click(&mut app, &state, &targets, slot_btn.x, slot_btn.y);
    drain_live(&mut app, now);
    assert_eq!(*claude_calls.lock().unwrap(), vec!["default".to_owned()]);
    assert_eq!(chat_calls.load(Ordering::SeqCst), 1);

    let line_before = row_text(&buf, 1);
    let text_before: String = line_before.chars().take(usize::from(slot_start)).collect();
    let (cl_x, cl_y) = placeholder_position(&buf, "Claude ·").unwrap();
    assert_eq!(cl_y, 1);
    press(&mut app, &state, &targets, cl_x, cl_y);
    drag(&mut app, &state, &targets, 98, cl_y);
    let (selecting, next_targets) = frame_at(100, 30, &mut app, &state, now);
    targets = next_targets;
    let sel_row = row_text(&selecting, 1);
    let sel_left: String = sel_row.chars().take(usize::from(slot_start)).collect();
    let sel_slot: String = sel_row.chars().skip(usize::from(slot_start)).collect();
    assert_eq!(sel_left, text_before);
    assert!(sel_slot.contains("SELECTING · frozen"), "{sel_slot}");
    assert!(!sel_slot.contains("[↻"), "{sel_slot}");

    release(&mut app, &state, &targets, 98, cl_y);
    assert!(!app.usage_open);
    let copied = app.active_resize.selection.pending.clone().unwrap();
    assert!(
        copied.contains("Claude") && !copied.contains("[↻"),
        "{copied}"
    );
    let (held, next_targets) = frame_at(100, 30, &mut app, &state, now);
    targets = next_targets;
    let held_row = row_text(&held, 1);
    let held_left: String = held_row.chars().take(usize::from(slot_start)).collect();
    let held_slot: String = held_row.chars().skip(usize::from(slot_start)).collect();
    assert_eq!(held_left, text_before);
    assert!(held_slot.contains("SELECTED · frozen"), "{held_slot}");
    assert!(!held_slot.contains("[↻"), "{held_slot}");

    app.accounts.live.as_mut().unwrap().expire_cooldowns();
    claude_calls.lock().unwrap().clear();
    chat_calls.store(0, Ordering::SeqCst);
    click(&mut app, &state, &targets, slot_btn.x, slot_btn.y);
    drain_live(&mut app, now);
    assert!(claude_calls.lock().unwrap().is_empty());
    assert_eq!(chat_calls.load(Ordering::SeqCst), 0);
    assert!(app.active_resize.selection.selection.region().is_none());

    let (buf, targets) = frame_at(100, 30, &mut app, &state, now);
    press(&mut app, &state, &targets, slot_start, 1);
    drag(&mut app, &state, &targets, slot_start + 5, 1);
    release(&mut app, &state, &targets, slot_start + 5, 1);
    assert!(app.active_resize.selection.selection.region().is_none());
    assert!(app.active_resize.selection.pending.is_none());

    let (qx, qy) = placeholder_position(&buf, "queue").unwrap();
    click(&mut app, &state, &targets, qx, qy);
    assert!(!app.usage_open);

    click(&mut app, &state, &targets, cl_x, cl_y);
    assert!(app.usage_open);

    app.handle_key(key(KeyCode::Esc), &state);
    assert!(!app.usage_open);
    let (buf, targets) = frame_at(100, 30, &mut app, &state, now);
    let (cx, cy) = placeholder_position(&buf, "Codex").unwrap();
    click(&mut app, &state, &targets, cx, cy);
    assert!(app.usage_open);
}

#[cfg(unix)]
#[test]
fn blocking_layers_ignore_card_button_body_and_hint_clicks() {
    let now = fixed_now();
    let state: MonitorSnapshot = mock_state().into();
    let (mut app, claude_calls, chat_calls) = counting_live_app(now);

    let (buf, targets) = frame_at(120, 36, &mut app, &state, now);
    let btn = button_rect(&targets, |src| matches!(src, CardRefresh::Claude(_)));
    let body = targets
        .card_bodies
        .iter()
        .find(|card| card.card == CardKind::Claude)
        .unwrap()
        .body;
    let (ux, uy) = placeholder_position(&buf, "u usage").unwrap();

    let try_clicks = |app: &mut MonitorApp, size: (u16, u16), hits: &MouseTargets| {
        click_sized(app, &state, hits, size, btn.x, btn.y);
        click_sized(app, &state, hits, size, body.x, body.y);
        app.handle_mouse_sized(
            mouse(MouseEventKind::Down(MouseButton::Left), ux, uy),
            &state,
            hits,
            size,
        );
        drain_live(app, now);
    };

    app.show_help = true;
    try_clicks(&mut app, (120, 36), &targets);
    assert!(!app.usage_open && claude_calls.lock().unwrap().is_empty());
    app.show_help = false;

    app.show_setup = true;
    try_clicks(&mut app, (120, 36), &targets);
    assert!(!app.usage_open && claude_calls.lock().unwrap().is_empty());
    app.show_setup = false;

    app.phase = MonitorPhase::ConfirmingShutdown;
    try_clicks(&mut app, (120, 36), &targets);
    assert!(!app.usage_open && claude_calls.lock().unwrap().is_empty());

    app.phase = MonitorPhase::ShuttingDown;
    try_clicks(&mut app, (120, 36), &targets);
    assert!(!app.usage_open && claude_calls.lock().unwrap().is_empty());
    app.phase = MonitorPhase::Running;

    app.accounts.pending = Some(("work".into(), "default".into(), None));
    try_clicks(&mut app, (120, 36), &targets);
    assert!(!app.usage_open && claude_calls.lock().unwrap().is_empty());
    app.accounts.cancel();

    app.accounts.open_picker();
    assert!(app.accounts.picker_open());
    try_clicks(&mut app, (120, 36), &targets);
    assert!(!app.usage_open && claude_calls.lock().unwrap().is_empty());
    app.handle_key(key(KeyCode::Esc), &state);
    assert!(!app.accounts.picker_open());

    app.accounts.action_key('a');
    assert!(app.accounts.typing());
    try_clicks(&mut app, (120, 36), &targets);
    assert!(!app.usage_open && claude_calls.lock().unwrap().is_empty());
    app.accounts.cancel();

    try_clicks(&mut app, (119, 36), &targets);
    assert!(!app.usage_open && claude_calls.lock().unwrap().is_empty());

    let mut banner_targets = MouseTargets::default();
    draw(120, 36, |frame| {
        banner_targets = render_with_banner(frame, &mut app, &state, Some("offline"));
    });
    app.handle_mouse_sized(
        mouse(MouseEventKind::Down(MouseButton::Left), ux, uy),
        &state,
        &banner_targets,
        (120, 36),
    );
    drain_live(&mut app, now);
    assert!(!app.usage_open && claude_calls.lock().unwrap().is_empty());
    assert_eq!(chat_calls.load(Ordering::SeqCst), 0);

    click_sized(&mut app, &state, &banner_targets, (120, 36), body.x, body.y);
    assert!(app.usage_open);
}

#[cfg(unix)]
#[test]
fn inert_card_borders_do_nothing_while_active_resize_border_still_resizes() {
    let now = fixed_now();
    let state: MonitorSnapshot = mock_state().into();
    let (mut app, claude_calls, chat_calls) = counting_live_app(now);

    let (buf, targets) = frame_at(120, 48, &mut app, &state, now);
    let claude = targets
        .card_bodies
        .iter()
        .find(|card| card.card == CardKind::Claude)
        .copied()
        .unwrap();
    let connections = targets
        .card_bodies
        .iter()
        .find(|card| card.card == CardKind::Connections)
        .copied()
        .unwrap();
    let btn = button_rect(&targets, |src| matches!(src, CardRefresh::Claude(_)));

    let inert_cells = [
        (claude.border.x, claude.border.y),
        (claude.border.x + 2, claude.border.y),
        (btn.x - 1, claude.border.y),
        (btn.right(), claude.border.y),
        (claude.border.right() - 1, claude.border.y),
        (claude.border.x, claude.border.y + 2),
        (claude.border.right() - 1, claude.border.y + 2),
        (claude.border.x + 3, claude.border.bottom() - 1),
        (connections.border.x + 2, connections.border.y),
        (connections.border.x + 2, connections.border.bottom() - 1),
    ];
    for (x, y) in inert_cells {
        press(&mut app, &state, &targets, x, y);
        drag(&mut app, &state, &targets, x + 1, y);
        release(&mut app, &state, &targets, x + 1, y);
        click(&mut app, &state, &targets, x, y);
    }
    drain_live(&mut app, now);
    assert!(!app.usage_open);
    assert!(claude_calls.lock().unwrap().is_empty());
    assert_eq!(chat_calls.load(Ordering::SeqCst), 0);
    assert!(app.active_resize.selection.selection.region().is_none());

    let (_, active_y) = placeholder_position(&buf, "Active requests").unwrap();
    let (_, recent_y) = placeholder_position(&buf, "Recent requests").unwrap();
    let before_height = recent_y - active_y;
    press(&mut app, &state, &targets, 10, recent_y - 1);
    drag(&mut app, &state, &targets, 10, recent_y + 2);
    release(&mut app, &state, &targets, 10, recent_y + 2);
    let (after, _) = frame_at(120, 48, &mut app, &state, now);
    let (_, after_active_y) = placeholder_position(&after, "Active requests").unwrap();
    let (_, after_recent_y) = placeholder_position(&after, "Recent requests").unwrap();
    assert_eq!(after_recent_y - after_active_y, before_height + 3);
}
