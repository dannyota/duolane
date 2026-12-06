use super::*;
use std::time::SystemTime;

fn empty_screen() -> Screen {
    Screen {
        started: Instant::now(),
        started_wall: SystemTime::now(),
        processes_in_use: 0,
        process_limit: 50,
        projects: vec![],
        tasks: vec![],
        selected_events: None,
        pending_count: 0,
        pending_generation: 0,
        pending: None,
    }
}

#[test]
fn usage_key_opens_usage_view_and_escape_returns() {
    let screen = empty_screen();
    let mut state = Dashboard::default();
    state.key(
        KeyEvent::new(KeyCode::Char('u'), KeyModifiers::NONE),
        &screen,
        false,
    );
    let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(100, 30)).unwrap();
    let mut targets = mouse::MouseTargets::default();
    terminal
        .draw(|frame| targets = render_with_targets(frame, &screen, &mut state, false))
        .unwrap();
    assert!(targets.valid);
    assert_eq!(targets.selection.len(), 1);
    assert_eq!(targets.footer.len(), 4);
    assert!(targets.tasks.items.is_empty());
    let buffer = terminal.backend().buffer();
    let text: String = (0..30)
        .flat_map(|y| (0..100).map(move |x| buffer[(x, y)].symbol()))
        .collect();
    assert!(text.contains("Antigravity plan"));
    state.key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        &screen,
        false,
    );
    terminal
        .draw(|frame| render(frame, &screen, &mut state, false))
        .unwrap();
    let buffer = terminal.backend().buffer();
    let text: String = (0..30)
        .flat_map(|y| (0..100).map(move |x| buffer[(x, y)].symbol()))
        .collect();
    assert!(text.contains("Tasks"));
}

#[test]
fn usage_footer_opens_usage_view() {
    use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
    let screen = empty_screen();
    let mut dashboard = Dashboard::default();
    let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(100, 30)).unwrap();
    let mut targets = mouse::MouseTargets::default();
    terminal
        .draw(|frame| targets = render_with_targets(frame, &screen, &mut dashboard, false))
        .unwrap();
    let (rect, _) = targets
        .footer
        .iter()
        .find(|(_, action)| *action == mouse::FooterAction::Usage)
        .unwrap();
    let event = MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: rect.x,
        row: rect.y,
        modifiers: KeyModifiers::NONE,
    };
    let mut mouse = mouse::MouseState::default();
    mouse.targets = targets;
    mouse.dispatch(event, &mut dashboard, &screen);
    assert!(dashboard.usage_open);
}

#[test]
fn usage_pane_click_refreshes_and_drag_copies() {
    use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
    let screen = empty_screen();
    let mut dashboard = Dashboard::default();
    dashboard.key(
        KeyEvent::new(KeyCode::Char('u'), KeyModifiers::NONE),
        &screen,
        false,
    );
    dashboard.usage.set_bridge(Some(crate::agy::Bridge::new(
        PathBuf::from("/bin/false"),
        false,
        true,
    )));
    let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(100, 30)).unwrap();
    let mut targets = mouse::MouseTargets::default();
    terminal
        .draw(|frame| targets = render_with_targets(frame, &screen, &mut dashboard, false))
        .unwrap();
    targets.buffer = Some(terminal.backend().buffer().clone());
    let mut mouse = mouse::MouseState::default();
    mouse.targets = targets;
    let event = |kind, column| MouseEvent {
        kind,
        column,
        row: 2,
        modifiers: KeyModifiers::NONE,
    };
    mouse.dispatch(
        event(MouseEventKind::Down(MouseButton::Left), 1),
        &mut dashboard,
        &screen,
    );
    mouse.dispatch(
        event(MouseEventKind::Up(MouseButton::Left), 1),
        &mut dashboard,
        &screen,
    );
    assert!(matches!(
        dashboard.usage.view(SystemTime::now()),
        crate::tui::agy_usage::AgyPaneView::Refreshing
    ));
    mouse.dispatch(
        event(MouseEventKind::Down(MouseButton::Left), 1),
        &mut dashboard,
        &screen,
    );
    mouse.dispatch(
        event(MouseEventKind::Drag(MouseButton::Left), 7),
        &mut dashboard,
        &screen,
    );
    mouse.dispatch(
        event(MouseEventKind::Up(MouseButton::Left), 7),
        &mut dashboard,
        &screen,
    );
    assert!(matches!(
        mouse.selection.take_copy_intent(),
        Some(crate::tui::selection::Effect::Copy(_))
    ));
}
