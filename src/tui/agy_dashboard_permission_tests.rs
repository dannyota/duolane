use super::*;

#[test]
fn drawer_shows_permission_outcome_and_reason_in_red() {
    let mut screen = empty_screen();
    let now = Instant::now();
    let id = Uuid::new_v4();
    screen.tasks.push(task(id, "/project", "running", now));
    screen.selected_events = Some(crate::agy::ScreenEvents {
        task_id: id,
        dropped_older: false,
        events: vec![crate::agy::ScreenEvent {
            received: now,
            event: serde_json::json!({"kind":"permission_resolved", "outcome":"rejected", "reason":"too_large"}),
        }],
    });
    let mut state = Dashboard::default();
    let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(120, 40)).unwrap();
    terminal
        .draw(|f| render(f, &screen, &mut state, false))
        .unwrap();
    let buffer = terminal.backend().buffer();
    let y = (0..40)
        .find(|&y| {
            let row: String = (0..120).map(|x| buffer[(x, y)].symbol()).collect();
            row.contains("permission · rejected · too large to review")
        })
        .unwrap();
    assert_eq!(buffer[(2, y)].fg, RED);
}

#[test]
fn drawer_shows_review_read_as_allowed_worktree_read() {
    let mut screen = empty_screen();
    let now = Instant::now();
    let id = Uuid::new_v4();
    screen.tasks.push(task(id, "/project", "running", now));
    screen.selected_events = Some(crate::agy::ScreenEvents {
        task_id: id,
        dropped_older: false,
        events: vec![crate::agy::ScreenEvent {
            received: now,
            event: serde_json::json!({"kind":"permission_resolved", "outcome":"allowed", "reason":"review_read"}),
        }],
    });
    let mut state = Dashboard::default();
    let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(120, 40)).unwrap();
    terminal
        .draw(|f| render(f, &screen, &mut state, false))
        .unwrap();
    let buffer = terminal.backend().buffer();
    let y = (0..40)
        .find(|&y| {
            let row: String = (0..120).map(|x| buffer[(x, y)].symbol()).collect();
            row.contains("permission · allowed · worktree read")
        })
        .unwrap();
    assert_eq!(buffer[(2, y)].fg, DIM_WHITE);
}
