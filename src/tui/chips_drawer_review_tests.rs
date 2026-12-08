use super::*;
use crate::monitor::snapshot::MonitorSnapshot;
use crate::monitor::{EndpointKind, RequestStatus, mock_state};
use crate::tui::request_filter::RequestFilter;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::path::PathBuf;
use std::time::UNIX_EPOCH;

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn row_text(buffer: &ratatui::buffer::Buffer, y: u16) -> String {
    (0..buffer.area.width)
        .map(|x| buffer[(x, y)].symbol())
        .collect()
}

fn frame_of(
    width: u16,
    height: u16,
    app: &mut MonitorApp,
    state: &MonitorSnapshot,
) -> (ratatui::buffer::Buffer, MouseTargets) {
    let mut targets = MouseTargets::default();
    let buffer = draw(width, height, |frame| {
        targets = render_at(frame, app, state, UNIX_EPOCH, jiff::tz::TimeZone::UTC);
    });
    (buffer, targets)
}

fn base_app() -> MonitorApp {
    MonitorApp {
        accounts: accounts::Accounts::new(false),
        usage_open: false,
        listen_url: "http://127.0.0.1:3000".into(),
        setup_text: String::new(),
        show_setup: false,
        show_help: false,
        detail: None,
        focus: FocusPane::Sessions,
        selected: 0,
        recent_selected: 0,
        request_filter: RequestFilter::All,
        drawer_open: true,
        active_resize: Default::default(),
        tick: 0,
        phase: MonitorPhase::Running,
        shutdown: None,
        shutdown_complete: None,
    }
}

fn assert_clean_buffer(buffer: &ratatui::buffer::Buffer) {
    let text = buffer_text(buffer);
    assert!(
        buffer.content().iter().all(|cell| {
            cell.symbol().chars().all(|ch| {
                !ch.is_control() && !matches!(ch, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
            })
        }),
        "unsafe character remained in buffer:\n{text:?}"
    );
    for leaked in ["[2J", "[31m", "0;title"] {
        assert!(
            !text.contains(leaked),
            "escape payload {leaked:?} leaked:\n{text}"
        );
    }
}

#[test]
fn snapshot_filtering_strips_escapes_bidi_and_controls_across_all_panes() {
    let mut state: MonitorSnapshot = mock_state().into();
    state.sessions.truncate(1);
    state.active.truncate(1);
    state.recent.truncate(1);

    let dirty_project = "proj\x1b[2J\u{202e}\x07name";
    let dirty_model = "mod\x1b]0;title\x07\u{2066}\x07el";
    let dirty_error = "err\x1b[31m\u{202e}\x07msg";
    let dirty_req_id = "req\x1b[2J\u{202e}\x07id";
    let dirty_status = "stat\x1b[31m\u{202e}\x07us";
    let dirty_capture = "/tmp/cap\x1b[2J\u{202e}\x07.json";

    state.sessions[0].project = Some(dirty_project.into());
    state.sessions[0].model = Some(dirty_model.into());
    state.sessions[0].last_status = dirty_status.into();

    state.active[0].request_id = dirty_req_id.into();
    state.active[0].project = Some(dirty_project.into());
    state.active[0].model = Some(dirty_model.into());
    state.active[0].error = Some(dirty_error.into());
    state.active[0].traffic_capture_path = Some(PathBuf::from(dirty_capture));

    state.recent[0].request_id = dirty_req_id.into();
    state.recent[0].project = Some(dirty_project.into());
    state.recent[0].model = Some(dirty_model.into());
    state.recent[0].error = Some(dirty_error.into());
    state.recent[0].status = RequestStatus::Failed;
    state.recent[0].http_status = Some(502);
    state.recent[0].retry_requested = false;
    state.recent[0].traffic_capture_path = Some(PathBuf::from(dirty_capture));

    let filtered = state.for_terminal();
    assert_eq!(
        filtered.active[0].traffic_capture_path,
        Some(PathBuf::from("/tmp/cap.json"))
    );

    let mut app = base_app();
    app.focus = FocusPane::Sessions;
    let (sessions_overview, _) = frame_of(220, 44, &mut app, &state);
    assert_clean_buffer(&sessions_overview);
    let recent_y = placeholder_position(&sessions_overview, "Recent requests")
        .unwrap()
        .1;
    let drawer_y = placeholder_position(&sessions_overview, "╭ Detail")
        .unwrap()
        .1;
    let recent_text: String = (recent_y..drawer_y)
        .map(|y| row_text(&sessions_overview, y))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(recent_text.contains("projname"), "{recent_text}");
    assert!(recent_text.contains("model"), "{recent_text}");
    assert!(recent_text.contains("errmsg"), "{recent_text}");
    let session_drawer: String = (drawer_y..43)
        .map(|y| row_text(&sessions_overview, y))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(session_drawer.contains("projname"), "{session_drawer}");
    assert!(session_drawer.contains("model"), "{session_drawer}");
    assert!(session_drawer.contains("status"), "{session_drawer}");

    app.focus = FocusPane::Recent;
    let (recent_overview, _) = frame_of(220, 44, &mut app, &state);
    assert_clean_buffer(&recent_overview);
    let drawer_y = placeholder_position(&recent_overview, "╭ Detail")
        .unwrap()
        .1;
    let request_drawer: String = (drawer_y..43)
        .map(|y| row_text(&recent_overview, y))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(request_drawer.contains("reqid"), "{request_drawer}");
    assert!(request_drawer.contains("model"), "{request_drawer}");
    assert!(request_drawer.contains("errmsg"), "{request_drawer}");
    assert!(request_drawer.contains("/tmp/cap.json"), "{request_drawer}");

    app.detail = Some(DetailView::Request(DetailSelection::Pinned(
        state.recent[0].request_id.clone(),
    )));
    let (req_detail, _) = frame_of(180, 44, &mut app, &state);
    assert_clean_buffer(&req_detail);
    let req_text = buffer_text(&req_detail);
    assert!(req_text.contains("Request detail"), "{req_text}");
    assert!(req_text.contains("reqid"), "{req_text}");
    assert!(req_text.contains("model"), "{req_text}");
    assert!(req_text.contains("errmsg"), "{req_text}");
    assert!(req_text.contains("/tmp/cap.json"), "{req_text}");

    app.detail = Some(DetailView::Session(DetailSelection::Pinned(
        state.sessions[0].session_id.clone(),
    )));
    let (sess_detail, _) = frame_of(180, 44, &mut app, &state);
    assert_clean_buffer(&sess_detail);
    let sess_text = buffer_text(&sess_detail);
    assert!(sess_text.contains("Session detail"), "{sess_text}");
    assert!(sess_text.contains("projname"), "{sess_text}");
    assert!(sess_text.contains("model"), "{sess_text}");
    assert!(sess_text.contains("status"), "{sess_text}");

    app.detail = None;
    app.usage_open = true;
    let (usage_buf, _) = frame_of(180, 44, &mut app, &state);
    assert_clean_buffer(&usage_buf);
}

#[test]
fn recent_filter_uses_raw_snapshot_consistently_and_keeps_row_by_raw_index() {
    let mut state: MonitorSnapshot = mock_state().into();
    let template = state.recent[0].clone();
    let mut dirty_codex = template.clone();
    dirty_codex.request_id = "dirty-codex".into();
    dirty_codex.provider = Some("codex\x07".into());
    dirty_codex.codex_source = None;
    dirty_codex.model = Some("dirty-model".into());
    dirty_codex.status = RequestStatus::Completed;
    dirty_codex.http_status = Some(200);
    dirty_codex.error = None;
    dirty_codex.retry_requested = false;

    let mut clean_codex = dirty_codex.clone();
    clean_codex.request_id = "clean-codex".into();
    clean_codex.provider = Some("codex".into());
    clean_codex.model = Some("clean-model".into());

    let mut ctrl_source = dirty_codex.clone();
    ctrl_source.request_id = "ctrl-source".into();
    ctrl_source.provider = Some("other".into());
    ctrl_source.codex_source = Some("\x07".into());
    ctrl_source.model = Some("ctrl-src-model".into());

    state.recent = vec![dirty_codex, clean_codex, ctrl_source];
    state.active.clear();

    let mut app = base_app();
    app.focus = FocusPane::Recent;
    app.request_filter = RequestFilter::Codex;
    app.recent_selected = 0;

    let (buf, _) = frame_of(180, 44, &mut app, &state);
    let recent_y = placeholder_position(&buf, "Recent requests").unwrap().1;
    let drawer_y = placeholder_position(&buf, "╭ Detail").unwrap().1;
    let recent_text: String = (recent_y..drawer_y)
        .map(|y| row_text(&buf, y))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(!recent_text.contains("dirty-model"), "{recent_text}");
    assert!(recent_text.contains("clean-model"), "{recent_text}");
    assert!(recent_text.contains("ctrl-src-model"), "{recent_text}");
    let drawer_text: String = (drawer_y..43)
        .map(|y| row_text(&buf, y))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(drawer_text.contains("clean-codex"), "{drawer_text}");

    app.handle_key(key(KeyCode::Enter), &state);
    let (detail_buf, _) = frame_of(180, 44, &mut app, &state);
    assert!(buffer_text(&detail_buf).contains("clean-codex"));

    app.handle_key(key(KeyCode::Esc), &state);
    app.handle_key(key(KeyCode::Char('j')), &state);
    assert_eq!(app.recent_selected, 1);
    let (buf2, _) = frame_of(180, 44, &mut app, &state);
    let drawer_y = placeholder_position(&buf2, "╭ Detail").unwrap().1;
    let drawer_text: String = (drawer_y..43)
        .map(|y| row_text(&buf2, y))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(drawer_text.contains("ctrl-source"), "{drawer_text}");

    app.handle_key(key(KeyCode::Enter), &state);
    let (detail_buf2, _) = frame_of(180, 44, &mut app, &state);
    assert!(buffer_text(&detail_buf2).contains("ctrl-source"));

    let mut dup_ok = template.clone();
    dup_ok.request_id = "dup-id".into();
    dup_ok.provider = Some("codex".into());
    dup_ok.codex_source = None;
    dup_ok.status = RequestStatus::Completed;
    dup_ok.http_status = Some(200);
    dup_ok.error = None;
    dup_ok.retry_requested = false;
    dup_ok.endpoint = EndpointKind::Messages;

    let mut dup_err = dup_ok.clone();
    dup_err.status = RequestStatus::Failed;
    dup_err.http_status = Some(502);
    dup_err.error = Some("second-row".into());

    state.recent = vec![dup_ok, dup_err];
    let mut app = base_app();
    app.focus = FocusPane::Recent;
    app.request_filter = RequestFilter::All;
    app.recent_selected = 1;
    app.set_request_filter(RequestFilter::Codex, &state);
    assert_eq!(app.recent_selected, 1);
    app.set_request_filter(RequestFilter::Errors, &state);
    assert_eq!(app.recent_selected, 0);
}

#[test]
fn narrow_recent_title_keeps_current_chip_and_hit_target_over_retry_count() {
    let mut state: MonitorSnapshot = mock_state().into();
    let mut err = state.recent[0].clone();
    err.status = RequestStatus::Failed;
    err.http_status = Some(502);
    err.error = Some("boom".into());
    err.retry_requested = false;
    let mut err2 = err.clone();
    err2.request_id = "err-2".into();
    let mut retry = err.clone();
    retry.request_id = "retry-1".into();
    retry.retry_requested = true;
    state.recent = vec![err, err2, retry];

    let mut app = base_app();
    app.request_filter = RequestFilter::Errors;

    for width in 44..=52 {
        let (buf, targets) = frame_of(width, 36, &mut app, &state);
        let title_y = placeholder_position(&buf, "Recent requests").unwrap().1;
        let title = row_text(&buf, title_y);
        assert!(
            title.contains("[Errors 2]"),
            "width {width} overwrote active chip: {title:?}"
        );
        let current = targets
            .filter_chips
            .iter()
            .find(|chip| chip.filter == RequestFilter::Errors)
            .unwrap_or_else(|| panic!("width {width} dropped [Errors 2] target: {title:?}"));
        let hit_text: String = (current.area.x..current.area.right())
            .map(|x| buf[(x, current.area.y)].symbol())
            .collect();
        assert_eq!(hit_text, "[Errors 2]", "width {width}: {title:?}");
        if width <= 50 {
            assert!(
                !title.contains("Retry requested: 1"),
                "width {width} should hide retry label: {title:?}"
            );
        } else {
            assert!(
                title.contains("Retry requested: 1"),
                "width {width} should show retry label alongside active chip: {title:?}"
            );
        }
    }
}

#[test]
fn footer_uses_short_profile_and_session_labels_with_two_spaces_at_120_and_fallback_narrow() {
    let state: MonitorSnapshot = mock_state().into();
    let mut app = base_app();
    app.accounts.local = true;
    app.focus = FocusPane::Sessions;

    let (overview_120, _) = frame_of(120, 36, &mut app, &state);
    let footer_120 = row_text(&overview_120, 35);
    assert!(
        footer_120.contains(
            "q detach  ? help  b setup  ↑↓/j/k move  Tab pane  Enter open  u usage  f filter  l detail  n profile  s session"
        ),
        "{footer_120:?}"
    );
    assert!(!footer_120.contains("switch profile"), "{footer_120:?}");
    assert!(!footer_120.contains("switch session"), "{footer_120:?}");

    let (overview_106, _) = frame_of(106, 36, &mut app, &state);
    let footer_106 = row_text(&overview_106, 35);
    assert!(
        footer_106.contains(
            "q detach ? help b setup ↑↓/j/k move Tab pane Enter open u usage f filter l detail n profile s session"
        ),
        "{footer_106:?}"
    );

    app.usage_open = true;
    let (usage_120, _) = frame_of(120, 36, &mut app, &state);
    let usage_footer = row_text(&usage_120, 35);
    assert!(
        usage_footer.contains("Esc back  n profile"),
        "{usage_footer:?}"
    );
    assert!(!usage_footer.contains("s session"), "{usage_footer:?}");
    assert!(!usage_footer.contains("switch profile"), "{usage_footer:?}");
}
