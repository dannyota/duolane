use super::*;
use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
use std::time::{Duration, SystemTime};

type Term = Terminal<ratatui::backend::TestBackend>;

fn screen_with(paths: &[&str]) -> Screen {
    let now = Instant::now();
    Screen {
        started: now,
        started_wall: SystemTime::now(),
        processes_in_use: 0,
        process_limit: 50,
        projects: paths
            .iter()
            .map(|path| ScreenProject {
                path: path.into(),
                running: 1,
                done: 0,
                failed: 0,
                cancelled: 0,
                last_activity: Some(now),
            })
            .collect(),
        tasks: paths
            .iter()
            .enumerate()
            .map(|(n, path)| ScreenTask {
                id: Uuid::new_v4(),
                project: path.into(),
                session_id: format!("session-{n}"),
                title: Some(format!("Title{n}")),
                model: None,
                status: "running".into(),
                outcome_message: None,
                started: now + Duration::from_secs(n as u64),
                ended: None,
                last_event: None,
            })
            .collect(),
        selected_events: None,
        pending_count: 0,
        pending_generation: 0,
        pending: None,
    }
}

struct View {
    terminal: Term,
    mouse: mouse::MouseState,
}

impl View {
    fn new(width: u16, height: u16) -> Self {
        Self {
            terminal: Terminal::new(ratatui::backend::TestBackend::new(width, height)).unwrap(),
            mouse: mouse::MouseState::default(),
        }
    }

    fn draw(&mut self, state: &mut Dashboard, screen: &Screen) -> Vec<String> {
        let targets = &mut self.mouse.targets;
        self.terminal
            .draw(|frame| *targets = render_with_targets(frame, screen, state, false))
            .unwrap();
        let buffer = self.terminal.backend().buffer();
        (0..buffer.area.height)
            .map(|y| {
                (0..buffer.area.width)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect()
            })
            .collect()
    }

    fn click(&mut self, state: &mut Dashboard, screen: &Screen, column: u16, row: u16) {
        self.mouse.dispatch(
            MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column,
                row,
                modifiers: KeyModifiers::NONE,
            },
            state,
            screen,
        );
    }

    fn click_text(&mut self, state: &mut Dashboard, screen: &Screen, needle: &str) {
        let rows = self.draw(state, screen);
        let (y, byte) = rows
            .iter()
            .enumerate()
            .find_map(|(y, row)| row.find(needle).map(|byte| (y, byte)))
            .unwrap_or_else(|| panic!("no {needle:?} in:\n{}", rows.join("\n")));
        let x = rows[y][..byte].chars().count();
        self.click(state, screen, x as u16, y as u16);
    }
}

fn press(state: &mut Dashboard, screen: &Screen, code: KeyCode) {
    state.key(KeyEvent::new(code, KeyModifiers::NONE), screen, false);
}

fn line<'a>(rows: &'a [String], needle: &str) -> &'a str {
    rows.iter()
        .find(|row| row.contains(needle))
        .unwrap_or_else(|| panic!("no {needle:?} in:\n{}", rows.join("\n")))
}

#[test]
fn clicking_all_projects_shows_every_task_and_keeps_the_chip() {
    let screen = screen_with(&["/work/a", "/work/b"]);
    let mut state = Dashboard {
        task_filter: TaskFilter::Running,
        ..Dashboard::default()
    };
    let mut view = View::new(100, 30);
    view.click_text(&mut state, &screen, "/work/a");
    let text = view.draw(&mut state, &screen).join("\n");
    assert!(!text.contains("Title1"), "{text}");
    view.click_text(&mut state, &screen, "All projects");
    let text = view.draw(&mut state, &screen).join("\n");
    assert!(text.contains("Title0") && text.contains("Title1"), "{text}");
    assert!(state.task_filter == TaskFilter::Running);
    assert!(state.focus == Focus::Tasks);
}

#[test]
fn enter_on_all_projects_clears_the_filter_and_the_marker_follows() {
    let screen = screen_with(&["/work/a", "/work/b"]);
    let mut state = Dashboard::default();
    let mut view = View::new(100, 30);
    let rows = view.draw(&mut state, &screen);
    assert!(line(&rows, "All projects").contains('▸'));
    press(&mut state, &screen, KeyCode::Tab);
    press(&mut state, &screen, KeyCode::Down);
    press(&mut state, &screen, KeyCode::Enter);
    let rows = view.draw(&mut state, &screen);
    assert!(line(&rows, "/work/a").contains('▸'), "{rows:#?}");
    assert!(!line(&rows, "All projects").contains('▸'), "{rows:#?}");
    press(&mut state, &screen, KeyCode::Tab);
    press(&mut state, &screen, KeyCode::Up);
    press(&mut state, &screen, KeyCode::Enter);
    let rows = view.draw(&mut state, &screen);
    assert!(state.filter.is_none());
    assert!(state.focus == Focus::Tasks);
    assert!(line(&rows, "All projects").contains('▸'), "{rows:#?}");
    assert!(!line(&rows, "/work/a").contains('▸'), "{rows:#?}");
}

#[test]
fn all_projects_row_stays_pinned_and_row_targets_match_while_scrolled() {
    let screen = screen_with(&["/p/0", "/p/1", "/p/2", "/p/3", "/p/4", "/p/5"]);
    let mut state = Dashboard::default();
    let mut view = View::new(100, 30);
    view.draw(&mut state, &screen);
    press(&mut state, &screen, KeyCode::Tab);
    for _ in 0..6 {
        press(&mut state, &screen, KeyCode::Down);
    }
    let rows = view.draw(&mut state, &screen);
    let all = rows
        .iter()
        .position(|row| row.contains("All projects"))
        .unwrap();
    assert!(rows.join("\n").contains("2–6 of 6"));
    for (offset, path) in ["/p/1", "/p/2", "/p/3", "/p/4", "/p/5"]
        .into_iter()
        .enumerate()
    {
        let y = all + 1 + offset;
        assert!(rows[y].contains(path), "{}", rows[y]);
        state.project = Some("/p/5".into());
        state.filter = None;
        view.draw(&mut state, &screen);
        view.click(&mut state, &screen, 10, y as u16);
        assert_eq!(state.filter.as_deref(), Some(Path::new(path)));
    }
    view.draw(&mut state, &screen);
    view.click(&mut state, &screen, 10, all as u16);
    assert!(state.filter.is_none());
}

#[test]
fn collapsed_summary_clears_the_project_filter_only_on_its_text() {
    let screen = screen_with(&["/work/a", "/work/b"]);
    let mut state = Dashboard::default();
    let mut view = View::new(60, 16);
    let rows = view.draw(&mut state, &screen);
    let y = rows
        .iter()
        .position(|row| row.starts_with("Projects 2"))
        .unwrap();
    view.click(&mut state, &screen, 0, y as u16);
    assert!(state.filter.is_none() && state.details.is_none());

    state.filter = Some("/work/a".into());
    state.task_filter = TaskFilter::Running;
    let rows = view.draw(&mut state, &screen);
    let text = "‹ All projects 2 · 2 running · !0 failed";
    assert!(rows[y].starts_with(text), "{}", rows[y]);
    let end = text.chars().count() as u16;
    view.click(&mut state, &screen, end, y as u16);
    assert!(state.filter.is_some());
    view.draw(&mut state, &screen);
    view.click(&mut state, &screen, end - 1, y as u16);
    assert!(state.filter.is_none());
    assert!(state.task_filter == TaskFilter::Running);
}

#[test]
fn a_filter_ends_when_its_project_closes() {
    let screen = screen_with(&["/work/a", "/work/b"]);
    let mut state = Dashboard::default();
    let mut view = View::new(100, 30);
    view.click_text(&mut state, &screen, "/work/a");
    view.draw(&mut state, &screen);
    assert_eq!(state.filter.as_deref(), Some(Path::new("/work/a")));
    let rows = view.draw(&mut state, &screen_with(&["/work/b"]));
    assert!(state.filter.is_none());
    assert!(line(&rows, "All projects").contains('▸'), "{rows:#?}");
}
