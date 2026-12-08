use super::*;
use crate::monitor::RequestStatus;
use crate::tui::{DetailSelection, DetailView, FocusPane};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};

#[path = "cards_mouse_tests.rs"]
mod mouse_tests;

#[cfg(unix)]
#[path = "cards_review_tests.rs"]
mod review_tests;

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

#[test]
fn heights_keep_four_recent_rows_and_detail_thresholds_control_card_band() {
    let now = fixed_now();
    let mut state: MonitorSnapshot = mock_state().into();
    state.recent.truncate(1);
    state.recent[0].status = RequestStatus::Failed;
    state.recent[0].error = Some("boom".into());
    state.recent[0].traffic_capture_path = Some("/tmp/cap.json".into());

    let mut app = app();
    let small = draw(80, 20, |frame| {
        render_at(frame, &mut app, &state, now, jiff::tz::TimeZone::UTC)
    });
    let (_, active_y) = placeholder_position(&small, "Active requests").unwrap();
    let (_, recent_y) = placeholder_position(&small, "Recent requests").unwrap();
    assert!(placeholder_position(&small, "Events").is_none());
    assert!(placeholder_position(&small, "Detail").is_none());
    assert!(
        (20 - 1) - recent_y >= 4,
        "recent height {}",
        (20 - 1) - recent_y
    );
    assert!(recent_y - active_y < 10 && recent_y - active_y >= 3);

    app.detail = Some(DetailView::Request(DetailSelection::Keyboard));
    let d: u16 = 21;

    let full = draw(120, d + 15, |frame| {
        render_at(frame, &mut app, &state, now, jiff::tz::TimeZone::UTC)
    });
    assert_eq!(placeholder_position(&full, "Connections").unwrap().1, 1);
    assert_eq!(placeholder_position(&full, "Request detail").unwrap().1, 7);

    let one_line = draw(120, d + 10, |frame| {
        render_at(frame, &mut app, &state, now, jiff::tz::TimeZone::UTC)
    });
    assert!(placeholder_position(&one_line, "Connections").is_none());
    assert!(row_text(&one_line, 1).contains("Claude"));
    assert_eq!(
        placeholder_position(&one_line, "Request detail").unwrap().1,
        2
    );

    let hidden = draw(120, d + 9, |frame| {
        render_at(frame, &mut app, &state, now, jiff::tz::TimeZone::UTC)
    });
    assert_eq!(
        placeholder_position(&hidden, "Request detail").unwrap().1,
        1
    );
    let (_, a_y) = placeholder_position(&hidden, "Active requests").unwrap();
    let (_, r_y) = placeholder_position(&hidden, "Recent requests").unwrap();
    assert_eq!(a_y - 1, d);
    assert_eq!(r_y - a_y, 3);
    assert_eq!((d + 9 - 1) - r_y, 4);

    let tight = draw(120, d + 7, |frame| {
        render_at(frame, &mut app, &state, now, jiff::tz::TimeZone::UTC)
    });
    let (_, ta_y) = placeholder_position(&tight, "Active requests").unwrap();
    let (_, tr_y) = placeholder_position(&tight, "Recent requests").unwrap();
    assert_eq!(ta_y - 1, d - 2);
    assert_eq!(tr_y - ta_y, 3);
    assert_eq!((d + 7 - 1) - tr_y, 4);
}

#[test]
fn keys_and_footers_drop_tabs_use_u_and_esc_and_show_exact_hints() {
    let now = fixed_now();
    let state: MonitorSnapshot = mock_state().into();
    let mut app = app();

    app.handle_key(key(KeyCode::Char('1')), &state);
    assert!(!app.usage_open);
    app.handle_key(key(KeyCode::Char('2')), &state);
    assert!(!app.usage_open);

    let mut targets = MouseTargets::default();
    let overview_buf = draw(120, 36, |frame| {
        targets = render_at(frame, &mut app, &state, now, jiff::tz::TimeZone::UTC);
    });
    let header = row_text(&overview_buf, 0);
    assert!(
        !header.contains("1 Overview") && !header.contains("2 Usage"),
        "{header}"
    );
    assert!(!header.contains("Usage"), "{header}");
    let footer = row_text(&overview_buf, 35);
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
    assert!(
        !footer.contains("1 overview")
            && !footer.contains("2 usage")
            && !footer.contains("r refresh")
            && !footer.contains("Esc")
            && !footer.contains("n switch profile"),
        "{footer}"
    );

    let (ux, uy) = placeholder_position(&overview_buf, "u usage").unwrap();
    app.handle_mouse(
        MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: ux,
            row: uy,
            modifiers: KeyModifiers::NONE,
        },
        &state,
        &targets,
    );
    assert!(app.usage_open);

    app.handle_key(key(KeyCode::Char('1')), &state);
    assert!(app.usage_open);
    app.handle_key(key(KeyCode::Char('2')), &state);
    assert!(app.usage_open);

    let usage_buf = draw(120, 36, |frame| {
        targets = render_at(frame, &mut app, &state, now, jiff::tz::TimeZone::UTC);
    });
    let u_header = row_text(&usage_buf, 0);
    assert!(u_header.contains("Usage"), "{u_header}");
    assert!(targets.keys.iter().all(|(rect, _)| rect.y != 0));
    let u_footer = row_text(&usage_buf, 35);
    assert!(
        u_footer.contains("q detach")
            && u_footer.contains("? help")
            && u_footer.contains("b setup")
            && u_footer.contains("Enter use")
            && u_footer.contains("r refresh")
            && u_footer.contains("Esc back"),
        "{u_footer}"
    );
    assert!(
        !u_footer.contains("1 overview")
            && !u_footer.contains("2 usage")
            && !u_footer.contains("Tab")
            && !u_footer.contains("u usage")
            && !u_footer.contains("n switch profile"),
        "{u_footer}"
    );

    app.show_help = true;
    app.handle_key(key(KeyCode::Esc), &state);
    assert!(!app.show_help && app.usage_open);

    let (ex, ey) = placeholder_position(&usage_buf, "Esc back").unwrap();
    app.handle_mouse(
        MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: ex,
            row: ey,
            modifiers: KeyModifiers::NONE,
        },
        &state,
        &targets,
    );
    assert!(!app.usage_open);

    app.handle_key(key(KeyCode::Char('u')), &state);
    assert!(app.usage_open);
    app.handle_key(key(KeyCode::Esc), &state);
    assert!(!app.usage_open);

    #[cfg(unix)]
    {
        let mut local = app;
        local.accounts = Accounts::new(true);
        local.accounts.test_roster = quick::TestRoster::InMemory;
        local.accounts.names = vec!["default".into()];
        local.accounts.selected = "default".into();
        local.focus = FocusPane::Sessions;
        let local_overview = draw(120, 36, |frame| {
            render_at(frame, &mut local, &state, now, jiff::tz::TimeZone::UTC);
        });
        let lf = row_text(&local_overview, 35);
        assert!(
            lf.contains("n switch profile") && lf.contains("s switch session"),
            "{lf}"
        );
        local.usage_open = true;
        let local_usage = draw(120, 36, |frame| {
            render_at(frame, &mut local, &state, now, jiff::tz::TimeZone::UTC);
        });
        let luf = row_text(&local_usage, 35);
        assert!(
            luf.contains("n switch profile") && !luf.contains("s switch session"),
            "{luf}"
        );
    }
}
