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
        pending: None,
    }
}
fn task(id: Uuid, project: &str, status: &str, started: Instant) -> ScreenTask {
    ScreenTask {
        id,
        project: project.into(),
        session_id: "12345678-abc".into(),
        title: None,
        model: None,
        status: status.into(),
        outcome_message: (status != "running").then(|| "failed safely".into()),
        started,
        ended: (status != "running").then_some(started),
        last_event: None,
    }
}
fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}
#[test]
fn selection_tracks_task_id_and_prompt_has_one_layer() {
    let mut screen = empty_screen();
    let now = Instant::now();
    let a = Uuid::new_v4();
    let b = Uuid::new_v4();
    screen.tasks = vec![task(a, "/a", "running", now), task(b, "/b", "running", now)];
    let mut state = Dashboard::default();
    state.sync(&screen);
    let selected = state.selected.unwrap();
    screen.tasks.reverse();
    screen
        .tasks
        .iter_mut()
        .find(|task| task.id != selected)
        .unwrap()
        .started = now + std::time::Duration::from_secs(1);
    state.sync(&screen);
    assert_eq!(state.selected, Some(selected));
    assert_eq!(
        state.key(key(KeyCode::Char('c')), &screen, false),
        Action::None
    );
    assert_eq!(
        state.key(key(KeyCode::Char('?')), &screen, false),
        Action::None
    );
    assert!(!state.help);
    state.key(key(KeyCode::Char('?')), &screen, false);
    assert!(state.help);
    state.key(key(KeyCode::Char('q')), &screen, false);
    assert!(state.help);
    state.key(key(KeyCode::Esc), &screen, false);
    assert!(!state.help);
    state.key(key(KeyCode::Char('c')), &screen, false);
    let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(120, 40)).unwrap();
    terminal
        .draw(|frame| render(frame, &screen, &mut state, false))
        .unwrap();
    assert_eq!(
        state.key(key(KeyCode::Char('y')), &screen, false),
        Action::Cancel(selected)
    );
    screen.tasks.retain(|t| t.id != selected);
    state.sync(&screen);
    assert_ne!(state.selected, Some(selected));
}
#[test]
fn project_focus_filters_tasks_and_escape_clears_filter() {
    let mut screen = empty_screen();
    let now = Instant::now();
    screen.projects = ["/a", "/b"]
        .into_iter()
        .map(|path| ScreenProject {
            path: path.into(),
            running: 1,
            done: 0,
            failed: 0,
            cancelled: 0,
            last_activity: Some(now),
        })
        .collect();
    let a = Uuid::new_v4();
    let b = Uuid::new_v4();
    screen.tasks = vec![task(a, "/a", "running", now), task(b, "/b", "running", now)];
    let mut state = Dashboard::default();
    state.sync(&screen);
    state.key(key(KeyCode::Tab), &screen, false);
    assert!(state.focus == Focus::Projects);
    state.key(key(KeyCode::Down), &screen, false);
    state.key(key(KeyCode::Enter), &screen, false);
    assert!(state.focus == Focus::Tasks);
    assert_eq!(state.filter.as_deref(), Some(Path::new("/b")));
    assert_eq!(state.selected, Some(b));
    state.key(key(KeyCode::Char('p')), &screen, false);
    assert!(state.filter.is_none());
    state.key(key(KeyCode::Char('p')), &screen, false);
    state.key(key(KeyCode::Esc), &screen, false);
    assert!(state.filter.is_none());
}
#[test]
fn renders_sorted_rows_and_sanitizes_hostile_text() {
    let mut screen = empty_screen();
    let now = Instant::now();
    for n in 0..6 {
        screen.projects.push(ScreenProject {
            path: format!("/project/{n}").into(),
            running: if n == 5 { 2 } else { 0 },
            done: 0,
            failed: if n == 5 { 1 } else { 0 },
            cancelled: 0,
            last_activity: Some(now),
        });
    }
    let mut bad = task(Uuid::new_v4(), "/project/5", "failed", now);
    bad.outcome_message = Some("error \u{1b}[31mBAD\u{202e}".into());
    screen.tasks.push(bad);
    screen
        .tasks
        .push(task(Uuid::new_v4(), "/project/5", "running", now));
    let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(120, 40)).unwrap();
    let mut state = Dashboard::default();
    terminal
        .draw(|frame| render(frame, &screen, &mut state, false))
        .unwrap();
    let buffer = terminal.backend().buffer();
    let lines: Vec<String> = (0..40)
        .map(|y| (0..120).map(|x| buffer[(x, y)].symbol()).collect())
        .collect();
    let text = lines.join("\n");
    assert!(text.contains("1–5 of 6"));
    assert!(text.contains("!1"));
    assert!(text.contains('·'));
    assert!(text.contains("(untitled · 12345678)"));
    assert!(text.contains('…'));
    assert!(text.contains("error BAD"));
    assert!(!text.contains('\u{1b}'));
    assert!(!text.contains('\u{202e}'));
    assert!(
        lines.iter().position(|l| l.contains("/project/5")).unwrap()
            < lines.iter().position(|l| l.contains("/project/0")).unwrap()
    );
    state.key(key(KeyCode::Tab), &screen, false);
    for _ in 0..5 {
        state.key(key(KeyCode::Down), &screen, false);
    }
    terminal
        .draw(|frame| render(frame, &screen, &mut state, false))
        .unwrap();
    let buffer = terminal.backend().buffer();
    let text: String = (0..40)
        .flat_map(|y| (0..120).map(move |x| buffer[(x, y)].symbol()))
        .collect();
    assert!(text.contains("2–6 of 6"));
    assert!(text.contains("/project/4"));
}
#[test]
fn cancel_prompt_keeps_id_and_confirmation_visible_with_long_labels() {
    let mut screen = empty_screen();
    let id = Uuid::new_v4();
    let mut entry = task(
        id,
        &format!("/{}", "p".repeat(180)),
        "running",
        Instant::now(),
    );
    entry.title = Some("s".repeat(180));
    screen.tasks.push(entry);
    let mut state = Dashboard::default();
    state.sync(&screen);
    state.key(key(KeyCode::Char('c')), &screen, false);
    let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(100, 30)).unwrap();
    terminal
        .draw(|frame| render(frame, &screen, &mut state, false))
        .unwrap();
    let row: String = (0..100)
        .map(|x| terminal.backend().buffer()[(x, 29)].symbol())
        .collect();
    assert!(row.contains(&id.to_string()[..8]));
    assert!(row.contains("? y/N"));
    assert_eq!(
        state.key(key(KeyCode::Char('y')), &screen, false),
        Action::Cancel(id)
    );
    state.key(key(KeyCode::Char('c')), &screen, false);
    let mut small = Terminal::new(ratatui::backend::TestBackend::new(12, 30)).unwrap();
    small
        .draw(|frame| render(frame, &screen, &mut state, false))
        .unwrap();
    assert_eq!(
        state.key(key(KeyCode::Char('y')), &screen, false),
        Action::None
    );
}

#[test]
fn hidden_drawer_does_not_request_events() {
    let mut screen = empty_screen();
    let id = Uuid::new_v4();
    screen.tasks.push(task(id, "/a", "running", Instant::now()));
    let mut state = Dashboard::default();
    state.sync(&screen);
    assert_eq!(state.events_selection(120, 40), Some(id));
    state.key(key(KeyCode::Char('l')), &screen, false);
    assert_eq!(state.events_selection(120, 40), None);
    state.key(key(KeyCode::Char('l')), &screen, false);
    assert_eq!(state.events_selection(120, 29), None);
}

#[test]
fn footer_dims_cancel_for_finished_task_and_shows_both_quit_keys() {
    let mut screen = empty_screen();
    screen
        .tasks
        .push(task(Uuid::new_v4(), "/a", "completed", Instant::now()));
    let mut state = Dashboard::default();
    let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(120, 40)).unwrap();
    terminal
        .draw(|frame| render(frame, &screen, &mut state, false))
        .unwrap();
    let buffer = terminal.backend().buffer();
    let row: String = (0..120).map(|x| buffer[(x, 39)].symbol()).collect();
    let offset = row.find("c cancel").unwrap();
    let c = row[..offset].chars().count() as u16;
    assert_eq!(buffer[(c, 39)].fg, DIM);
    assert!(row.contains("q / Ctrl+C"));
}

#[test]
fn quit_prompt_dismisses_when_running_tasks_change() {
    let mut screen = empty_screen();
    let now = Instant::now();
    let first = Uuid::new_v4();
    screen.tasks.push(task(first, "/a", "running", now));
    let mut state = Dashboard::default();
    assert_eq!(
        state.key(key(KeyCode::Char('q')), &screen, false),
        Action::None
    );
    assert!(state.prompt.is_some());
    screen.tasks[0].status = "completed".into();
    state.sync(&screen);
    assert!(state.prompt.is_none());
    assert_eq!(
        state.key(key(KeyCode::Char('q')), &screen, false),
        Action::Quit
    );
    screen.tasks[0].status = "running".into();
    state.key(key(KeyCode::Char('q')), &screen, false);
    screen
        .tasks
        .push(task(Uuid::new_v4(), "/b", "running", now));
    assert_eq!(
        state.key(key(KeyCode::Char('y')), &screen, false),
        Action::None
    );
    assert!(state.prompt.is_none());
    state.key(key(KeyCode::Char('q')), &screen, false);
    screen.tasks[0].status = "completed".into();
    screen
        .tasks
        .push(task(Uuid::new_v4(), "/c", "running", now));
    assert_eq!(
        state.key(key(KeyCode::Char('y')), &screen, false),
        Action::None
    );
}

#[test]
fn dashboard_displays_mode_and_capacity() {
    let screen = empty_screen();
    let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(120, 40)).unwrap();
    let mut state = Dashboard::default();
    terminal
        .draw(|frame| render(frame, &screen, &mut state, false))
        .unwrap();
    let buffer = terminal.backend().buffer();
    let row: String = (0..120).map(|x| buffer[(x, 0)].symbol()).collect();
    assert!(row.contains("BYPASS"));
    assert!(row.contains("agy 0/50"));
}
