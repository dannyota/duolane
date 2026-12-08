use super::super::mouse_tests::app;
use super::super::pointer::Pointer;
use super::super::*;
use super::{buffer_text, draw, placeholder_position};
use crate::monitor::{EndpointKind, RequestStatus, mock_state};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use std::time::{Duration, UNIX_EPOCH};

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn mouse(kind: MouseEventKind, column: u16, row: u16) -> MouseEvent {
    MouseEvent {
        kind,
        column,
        row,
        modifiers: KeyModifiers::NONE,
    }
}

fn row_text(buffer: &ratatui::buffer::Buffer, y: u16) -> String {
    (0..buffer.area.width)
        .map(|x| buffer[(x, y)].symbol())
        .collect()
}

fn frame_of(
    w: u16,
    h: u16,
    app: &mut MonitorApp,
    state: &MonitorSnapshot,
) -> (ratatui::buffer::Buffer, MouseTargets) {
    let mut targets = MouseTargets::default();
    let buf = draw(w, h, |frame| {
        targets = render_at(
            frame,
            app,
            state,
            UNIX_EPOCH + Duration::from_secs(1_704_067_200),
            jiff::tz::TimeZone::UTC,
        );
    });
    (buf, targets)
}

#[allow(clippy::too_many_arguments)]
fn make_request(
    base: &crate::monitor::snapshot::CompletedSnapshot,
    id: &str,
    provider: &str,
    codex_source: Option<&str>,
    status: RequestStatus,
    http_status: Option<u16>,
    error: Option<&str>,
    retry_requested: bool,
) -> crate::monitor::snapshot::CompletedSnapshot {
    let mut req = base.clone();
    req.request_id = id.into();
    req.project = Some(format!("proj-{id}"));
    req.provider = Some(provider.into());
    req.codex_source = codex_source.map(str::to_owned);
    req.status = status;
    req.http_status = http_status;
    req.error = error.map(str::to_owned);
    req.retry_requested = retry_requested;
    req
}

#[test]
fn chips_render_brackets_error_count_retry_and_drop_from_end_when_narrow() {
    let mut state: MonitorSnapshot = mock_state().into();
    let base = state.recent[0].clone();
    state.recent = vec![
        make_request(
            &base,
            "r1",
            "anthropic",
            None,
            RequestStatus::Completed,
            Some(200),
            None,
            false,
        ),
        make_request(
            &base,
            "r2",
            "codex",
            Some("chatgpt"),
            RequestStatus::Failed,
            Some(502),
            Some("bad gw"),
            false,
        ),
        make_request(
            &base,
            "r3",
            "anthropic",
            None,
            RequestStatus::Completed,
            Some(429),
            None,
            false,
        ),
        make_request(
            &base,
            "r4",
            "codex",
            Some("chatgpt"),
            RequestStatus::Completed,
            Some(400),
            Some("retry"),
            true,
        ),
    ];

    let mut app = app();
    let (buf, _) = frame_of(120, 36, &mut app, &state);
    let (_, ry) = placeholder_position(&buf, "Recent requests").unwrap();
    let title = row_text(&buf, ry);
    assert!(
        title.contains("[All]")
            && title.contains("Claude")
            && title.contains("Codex")
            && title.contains("Errors 2")
            && title.contains("Retry requested: 1"),
        "{title}"
    );
    assert!(!buffer_text(&buf).contains("Events"));

    for expected in ["[Claude]", "[Codex]", "[Errors 2]", "[All]"] {
        app.handle_key(key(KeyCode::Char('f')), &state);
        let (buf, _) = frame_of(120, 36, &mut app, &state);
        let (_, ry) = placeholder_position(&buf, "Recent requests").unwrap();
        let title = row_text(&buf, ry);
        assert!(
            title.contains(expected) && title.contains("Retry requested: 1"),
            "expected {expected} in {title}"
        );
    }

    let (narrow_all, _) = frame_of(55, 24, &mut app, &state);
    let (_, ry) = placeholder_position(&narrow_all, "Recent requests").unwrap();
    let narrow_title = row_text(&narrow_all, ry);
    assert!(
        narrow_title.contains("[All]")
            && narrow_title.contains("Retry requested: 1")
            && !narrow_title.contains("Errors 2"),
        "{narrow_title}"
    );

    app.handle_key(key(KeyCode::Char('f')), &state);
    app.handle_key(key(KeyCode::Char('f')), &state);
    app.handle_key(key(KeyCode::Char('f')), &state);
    let (narrow_err, _) = frame_of(55, 24, &mut app, &state);
    let (_, ry) = placeholder_position(&narrow_err, "Recent requests").unwrap();
    let err_title = row_text(&narrow_err, ry);
    assert!(
        err_title.contains("[Errors 2]")
            && err_title.contains("Retry requested: 1")
            && !err_title.contains("Codex"),
        "{err_title}"
    );
}

#[test]
fn errors_chip_matches_events_rule_without_retries_and_codex_includes_api_key() {
    let mut state: MonitorSnapshot = mock_state().into();
    let base = state.recent[0].clone();
    let mut recent = vec![
        make_request(
            &base,
            "cl-ok",
            "anthropic",
            None,
            RequestStatus::Completed,
            Some(200),
            None,
            false,
        ),
        make_request(
            &base,
            "cx-chat",
            "codex",
            Some("chatgpt"),
            RequestStatus::Completed,
            Some(200),
            None,
            false,
        ),
        make_request(
            &base,
            "cx-key",
            "codex",
            Some("api key"),
            RequestStatus::Completed,
            Some(200),
            None,
            false,
        ),
        make_request(
            &base,
            "retry-1",
            "codex",
            Some("chatgpt"),
            RequestStatus::Failed,
            Some(400),
            Some("thread retry"),
            true,
        ),
        make_request(
            &base,
            "err-msg",
            "anthropic",
            None,
            RequestStatus::Completed,
            Some(200),
            Some("soft error"),
            false,
        ),
    ];
    for i in 0..14 {
        recent.push(make_request(
            &base,
            &format!("err-{i:02}"),
            "codex",
            Some("chatgpt"),
            RequestStatus::Failed,
            Some(500),
            Some("boom"),
            false,
        ));
    }
    state.recent = recent;

    let mut app = app();
    app.handle_key(key(KeyCode::Char('f')), &state);
    let (buf, _) = frame_of(160, 48, &mut app, &state);
    let claude_text = buffer_text(&buf);
    assert!(claude_text.contains("proj-cl-ok") && claude_text.contains("proj-err-msg"));
    assert!(!claude_text.contains("proj-cx-chat") && !claude_text.contains("proj-cx-key"));

    app.handle_key(key(KeyCode::Char('f')), &state);
    let (buf, _) = frame_of(160, 48, &mut app, &state);
    let codex_text = buffer_text(&buf);
    assert!(codex_text.contains("proj-cx-chat") && codex_text.contains("proj-cx-key"));
    assert!(!codex_text.contains("proj-cl-ok"));

    app.handle_key(key(KeyCode::Char('f')), &state);
    let (buf, _) = frame_of(160, 52, &mut app, &state);
    let err_text = buffer_text(&buf);
    assert!(err_text.contains("[Errors 15]"), "{err_text}");
    assert!(err_text.contains("proj-err-msg") && err_text.contains("proj-err-13"));
    assert!(!err_text.contains("proj-retry-1") && !err_text.contains("proj-cl-ok"));
}

#[test]
fn chip_keyboard_cycle_armed_click_drag_cancel_and_active_resize_separation() {
    let state: MonitorSnapshot = mock_state().into();
    let mut app = app();
    let (buf, targets) = frame_of(120, 48, &mut app, &state);
    let (_, active_y) = placeholder_position(&buf, "Active requests").unwrap();
    let (_, recent_y) = placeholder_position(&buf, "Recent requests").unwrap();
    let recent_title = row_text(&buf, recent_y);
    let codex_col = recent_title.find("Codex").unwrap() as u16;

    let mut pointer = Pointer::new(true);
    let mut osc = Vec::new();
    app.handle_mouse_query(
        mouse(MouseEventKind::Moved, codex_col, recent_y),
        &state,
        &targets,
        || Ok((120, 48)),
    );
    app.refresh_pointer(&mut pointer, &mut osc, &targets);
    assert!(!String::from_utf8_lossy(&osc).contains("ns-resize"));

    app.handle_mouse(
        mouse(MouseEventKind::Down(MouseButton::Left), codex_col, recent_y),
        &state,
        &targets,
    );
    app.handle_mouse(
        mouse(
            MouseEventKind::Drag(MouseButton::Left),
            codex_col + 2,
            recent_y,
        ),
        &state,
        &targets,
    );
    app.handle_mouse(
        mouse(MouseEventKind::Up(MouseButton::Left), codex_col, recent_y),
        &state,
        &targets,
    );
    assert!(app.active_resize.selection.selection.region().is_none());
    let (after_drag, _) = frame_of(120, 48, &mut app, &state);
    assert!(row_text(&after_drag, recent_y).contains("[All]"));
    assert_eq!(
        placeholder_position(&after_drag, "Recent requests")
            .unwrap()
            .1,
        recent_y
    );

    app.handle_mouse(
        mouse(MouseEventKind::Down(MouseButton::Left), codex_col, recent_y),
        &state,
        &targets,
    );
    app.handle_key(key(KeyCode::Char('j')), &state);
    app.handle_mouse(
        mouse(MouseEventKind::Up(MouseButton::Left), codex_col, recent_y),
        &state,
        &targets,
    );
    let (after_key, _) = frame_of(120, 48, &mut app, &state);
    assert!(row_text(&after_key, recent_y).contains("[All]"));

    app.handle_mouse(
        mouse(MouseEventKind::Down(MouseButton::Left), codex_col, recent_y),
        &state,
        &targets,
    );
    let (before_up, _) = frame_of(120, 48, &mut app, &state);
    assert!(row_text(&before_up, recent_y).contains("[All]"));
    app.handle_mouse(
        mouse(MouseEventKind::Up(MouseButton::Left), codex_col, recent_y),
        &state,
        &targets,
    );
    let (after_click, targets) = frame_of(120, 48, &mut app, &state);
    assert!(row_text(&after_click, recent_y).contains("[Codex]"));

    let before_height = recent_y - active_y;
    app.handle_mouse(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            codex_col,
            recent_y - 1,
        ),
        &state,
        &targets,
    );
    app.handle_mouse(
        mouse(
            MouseEventKind::Drag(MouseButton::Left),
            codex_col,
            recent_y + 2,
        ),
        &state,
        &targets,
    );
    app.handle_mouse(
        mouse(
            MouseEventKind::Up(MouseButton::Left),
            codex_col,
            recent_y + 2,
        ),
        &state,
        &targets,
    );
    let (resized, _) = frame_of(120, 48, &mut app, &state);
    let (_, new_active_y) = placeholder_position(&resized, "Active requests").unwrap();
    let (_, new_recent_y) = placeholder_position(&resized, "Recent requests").unwrap();
    assert_eq!(new_recent_y - new_active_y, before_height + 3);
    assert!(row_text(&resized, new_recent_y).contains("[Codex]"));
}

#[test]
fn chip_change_keeps_shown_row_resets_hidden_row_and_keeps_open_request_detail() {
    let mut state: MonitorSnapshot = mock_state().into();
    let base = state.recent[0].clone();
    state.recent = vec![
        make_request(
            &base,
            "cl-1",
            "anthropic",
            None,
            RequestStatus::Completed,
            Some(200),
            None,
            false,
        ),
        make_request(
            &base,
            "cx-1",
            "codex",
            Some("chatgpt"),
            RequestStatus::Completed,
            Some(200),
            None,
            false,
        ),
        make_request(
            &base,
            "cx-2",
            "codex",
            Some("api key"),
            RequestStatus::Completed,
            Some(200),
            None,
            false,
        ),
        make_request(
            &base,
            "cl-2",
            "anthropic",
            None,
            RequestStatus::Completed,
            Some(200),
            None,
            false,
        ),
    ];

    let mut app = app();
    app.focus = FocusPane::Recent;
    app.recent_selected = 2;

    let (buf, targets) = frame_of(120, 48, &mut app, &state);
    let (_, ry) = placeholder_position(&buf, "Recent requests").unwrap();
    let cx_col = row_text(&buf, ry).find("Codex").unwrap() as u16;
    app.handle_mouse(
        mouse(MouseEventKind::Down(MouseButton::Left), cx_col, ry),
        &state,
        &targets,
    );
    app.handle_mouse(
        mouse(MouseEventKind::Up(MouseButton::Left), cx_col, ry),
        &state,
        &targets,
    );
    assert_eq!(app.recent_selected, 1);
    let (codex_buf, targets) = frame_of(120, 48, &mut app, &state);
    let detail_y = placeholder_position(&codex_buf, "Detail").unwrap().1;
    let drawer_body: String = (detail_y + 1..detail_y + 4)
        .map(|y| row_text(&codex_buf, y))
        .collect();
    assert!(drawer_body.contains("cx-2"), "{drawer_body}");

    let cl_col = row_text(&codex_buf, ry).find("Claude").unwrap() as u16;
    app.handle_mouse(
        mouse(MouseEventKind::Down(MouseButton::Left), cl_col, ry),
        &state,
        &targets,
    );
    app.handle_mouse(
        mouse(MouseEventKind::Up(MouseButton::Left), cl_col, ry),
        &state,
        &targets,
    );
    assert_eq!(app.recent_selected, 0);

    app.handle_key(key(KeyCode::Enter), &state);
    let (opened, _) = frame_of(120, 48, &mut app, &state);
    assert!(buffer_text(&opened).contains("Request detail"));
    assert!(buffer_text(&opened).contains("cl-1"));

    app.handle_key(key(KeyCode::Char('f')), &state);
    let (after_chip, _) = frame_of(120, 48, &mut app, &state);
    let text = buffer_text(&after_chip);
    assert!(
        text.contains("Request detail") && text.contains("cl-1"),
        "{text}"
    );

    app.handle_key(key(KeyCode::Esc), &state);
    let (filtered_buf, targets) = frame_of(160, 48, &mut app, &state);
    let (px, py) = placeholder_position(&filtered_buf, "proj-cx-2").unwrap();
    app.handle_mouse(
        mouse(MouseEventKind::Down(MouseButton::Left), px, py),
        &state,
        &targets,
    );
    let (clicked, _) = frame_of(160, 48, &mut app, &state);
    assert!(buffer_text(&clicked).contains("Request detail"));
    assert!(buffer_text(&clicked).contains("cx-2"));
}

#[test]
fn detail_drawer_fields_order_empty_state_visibility_freeze_click_and_min_recent() {
    let monitor = MonitorHandle::new(10);
    monitor.request_started(
        "req-1",
        Some("sess-1".into()),
        Some(3),
        EndpointKind::Messages,
    );
    monitor.provider_selected("req-1", "anthropic", "claude-opus-5-5", Some("high".into()));
    monitor.request_completed("req-1", 200, Some(120), Some(40));
    let mut state: MonitorSnapshot = monitor.snapshot().into();

    let mut app = app();
    app.focus = FocusPane::Recent;
    let (buf, targets) = frame_of(120, 36, &mut app, &state);
    let (_, detail_y) = placeholder_position(&buf, "Detail").unwrap();
    assert_eq!(detail_y, 30);
    let drawer_text: String = (detail_y + 1..detail_y + 4)
        .map(|y| row_text(&buf, y))
        .collect::<Vec<_>>()
        .join("\n");
    let expected_order = [
        "request req-1",
        "session sess-1",
        "session seq 3",
        "endpoint messages",
        "started ",
        "finished ",
        "status completed",
        "http status 200",
        "provider claude",
        "model claude-opus-5-5",
    ];
    let mut last = 0usize;
    for pair in expected_order {
        let pos = drawer_text
            .find(pair)
            .unwrap_or_else(|| panic!("missing {pair:?} in:\n{drawer_text}"));
        assert!(pos >= last, "{pair} out of order in:\n{drawer_text}");
        last = pos + pair.len();
    }

    let (rx, ry) = placeholder_position(&buf, "req-1").unwrap();
    app.handle_mouse(
        mouse(MouseEventKind::Down(MouseButton::Left), rx, ry),
        &state,
        &targets,
    );
    app.handle_mouse(
        mouse(MouseEventKind::Up(MouseButton::Left), rx, ry),
        &state,
        &targets,
    );
    assert!(app.detail.is_none() && !app.usage_open);

    app.handle_mouse(
        mouse(MouseEventKind::Down(MouseButton::Left), rx, ry),
        &state,
        &targets,
    );
    app.handle_mouse(
        mouse(MouseEventKind::Drag(MouseButton::Left), rx + 4, ry),
        &state,
        &targets,
    );
    app.handle_mouse(
        mouse(MouseEventKind::Up(MouseButton::Left), rx + 4, ry),
        &state,
        &targets,
    );
    assert_eq!(
        app.active_resize.selection.pending.as_deref(),
        Some("req-1")
    );
    state.recent[0].request_id = "req-updated".into();
    let (frozen, _) = frame_of(120, 36, &mut app, &state);
    let frozen_drawer: String = (detail_y..detail_y + 4)
        .map(|y| row_text(&frozen, y))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        frozen_drawer.contains("SELECTED · frozen")
            && frozen_drawer.contains("req-1")
            && !frozen_drawer.contains("req-updated"),
        "{frozen_drawer}"
    );
    app.handle_key(key(KeyCode::Esc), &state);
    let (unfrozen, _) = frame_of(120, 36, &mut app, &state);
    assert!(buffer_text(&unfrozen).contains("req-updated"));

    for (w, h) in [(119, 36), (120, 35)] {
        let (small, _) = frame_of(w, h, &mut app, &state);
        assert!(placeholder_position(&small, "Detail").is_none(), "{w}x{h}");
    }

    app.handle_key(key(KeyCode::Enter), &state);
    let (with_full_detail, _) = frame_of(120, 36, &mut app, &state);
    assert!(placeholder_position(&with_full_detail, "Detail").is_none());
    app.handle_key(key(KeyCode::Esc), &state);

    app.handle_key(key(KeyCode::Char('l')), &state);
    let (toggled_off, _) = frame_of(120, 36, &mut app, &state);
    assert!(placeholder_position(&toggled_off, "Detail").is_none());
    app.handle_key(key(KeyCode::Char('l')), &state);
    let (toggled_on, _) = frame_of(120, 36, &mut app, &state);
    assert!(placeholder_position(&toggled_on, "Detail").is_some());

    state.recent.clear();
    let (empty_buf, _) = frame_of(120, 36, &mut app, &state);
    assert!(buffer_text(&empty_buf).contains("No request selected"));

    let mut long_state: MonitorSnapshot = mock_state().into();
    long_state.recent.truncate(1);
    long_state.recent[0].error = Some("z".repeat(160));
    let (long_buf, _) = frame_of(120, 36, &mut app, &long_state);
    let (_, long_dy) = placeholder_position(&long_buf, "Detail").unwrap();
    let long_drawer: String = (long_dy + 1..long_dy + 4)
        .map(|y| row_text(&long_buf, y))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        long_drawer.contains("detail zzz") && long_drawer.contains('…'),
        "{long_drawer}"
    );

    let mut busy: MonitorSnapshot = mock_state().into();
    busy.sessions = vec![busy.sessions[0].clone(); 30];
    let (tight, _) = frame_of(120, 36, &mut app, &busy);
    let (_, recent_y) = placeholder_position(&tight, "Recent requests").unwrap();
    let (_, drawer_y) = placeholder_position(&tight, "Detail").unwrap();
    assert!(
        drawer_y - recent_y >= 4,
        "recent height {}",
        drawer_y - recent_y
    );
    assert_eq!(35 - drawer_y, 5);
    let _ = targets;
}

#[test]
fn overview_footer_shows_f_and_l_hints_and_clicking_them_acts_as_keys() {
    let state: MonitorSnapshot = mock_state().into();
    let mut app = app();
    let (buf, targets) = frame_of(120, 36, &mut app, &state);
    let footer = row_text(&buf, 35);
    assert!(
        footer.contains("q detach")
            && footer.contains("? help")
            && footer.contains("b setup")
            && footer.contains("Tab pane")
            && footer.contains("Enter open")
            && footer.contains("u usage")
            && footer.contains("f filter")
            && footer.contains("l detail"),
        "{footer}"
    );

    let (fx, fy) = placeholder_position(&buf, "f filter").unwrap();
    app.handle_mouse(
        mouse(MouseEventKind::Down(MouseButton::Left), fx, fy),
        &state,
        &targets,
    );
    let (after_f, targets) = frame_of(120, 36, &mut app, &state);
    let (_, ry) = placeholder_position(&after_f, "Recent requests").unwrap();
    assert!(row_text(&after_f, ry).contains("[Claude]"));

    let (lx, ly) = placeholder_position(&after_f, "l detail").unwrap();
    app.handle_mouse(
        mouse(MouseEventKind::Down(MouseButton::Left), lx, ly),
        &state,
        &targets,
    );
    let (after_l, targets) = frame_of(120, 36, &mut app, &state);
    assert!(placeholder_position(&after_l, "Detail").is_none());

    app.handle_mouse(
        mouse(MouseEventKind::Down(MouseButton::Left), lx, ly),
        &state,
        &targets,
    );
    let (restored, _) = frame_of(120, 36, &mut app, &state);
    assert!(placeholder_position(&restored, "Detail").is_some());
}
