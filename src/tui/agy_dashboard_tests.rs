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
fn small_dashboard_collapses_projects_and_hides_model_and_drawer() {
    let mut screen = empty_screen();
    let id = Uuid::new_v4();
    screen
        .tasks
        .push(task(id, "/project", "running", Instant::now()));
    screen.projects.push(ScreenProject {
        path: "/project".into(),
        running: 1,
        done: 0,
        failed: 0,
        cancelled: 0,
        last_activity: None,
    });
    let mut state = Dashboard {
        focus: Focus::Projects,
        ..Dashboard::default()
    };
    let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(99, 30)).unwrap();
    terminal
        .draw(|frame| render(frame, &screen, &mut state, false))
        .unwrap();
    let buffer = terminal.backend().buffer();
    let text: String = (0..30)
        .flat_map(|y| (0..99).map(move |x| buffer[(x, y)].symbol()))
        .collect();
    assert!(text.contains("Projects 1 · 1 running"));
    assert!(!text.contains("Model"));
    assert!(!text.contains("Live"));
    assert!(state.focus == Focus::Tasks);
}

#[test]
fn tiny_dashboard_shows_terminal_size_notice() {
    let screen = empty_screen();
    let mut state = Dashboard::default();
    let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(59, 16)).unwrap();
    terminal
        .draw(|frame| render(frame, &screen, &mut state, false))
        .unwrap();
    let buffer = terminal.backend().buffer();
    let text: String = (0..16)
        .flat_map(|y| (0..59).map(move |x| buffer[(x, y)].symbol()))
        .collect();
    assert!(text.contains("59×16"));
    assert!(text.contains("60×16"));
    assert!(!text.contains("Tasks"));
}

#[test]
fn tiny_review_keeps_waiting_count_and_deadline_visible() {
    let mut screen = empty_screen();
    screen.pending_count = 2;
    screen.pending = Some(crate::agy::PendingPermission {
        id: Uuid::new_v4(),
        details: "action".into(),
        workspace: "/project".into(),
        session_id: "session".into(),
        deadline: Instant::now() + std::time::Duration::from_secs(52),
    });
    let mut state = Dashboard::default();
    let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(59, 16)).unwrap();
    terminal
        .draw(|frame| render(frame, &screen, &mut state, true))
        .unwrap();
    let buffer = terminal.backend().buffer();
    let text: String = (0..16)
        .flat_map(|y| (0..59).map(move |x| buffer[(x, y)].symbol()))
        .collect();
    assert!(text.contains("2 waiting"));
    assert!(text.contains("oldest expires in"));
}

#[test]
fn process_limit_explains_operations_fail_until_a_slot_is_free() {
    let mut screen = empty_screen();
    screen.processes_in_use = 50;
    let mut state = Dashboard::default();
    let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(100, 30)).unwrap();
    terminal
        .draw(|frame| render(frame, &screen, &mut state, false))
        .unwrap();
    let buffer = terminal.backend().buffer();
    let text: String = (0..100).map(|x| buffer[(x, 29)].symbol()).collect();
    assert!(text.contains("new operations fail until a slot is free"));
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
    for _ in 0..6 {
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
    assert_eq!(state.events_selection(120, 40, &screen), Some(id));
    state.key(key(KeyCode::Char('l')), &screen, false);
    assert_eq!(state.events_selection(120, 40, &screen), None);
    state.key(key(KeyCode::Char('l')), &screen, false);
    assert_eq!(state.events_selection(120, 29, &screen), None);
}

#[test]
fn footer_dims_cancel_for_finished_task_and_shows_quit_hint() {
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
    assert!(row.contains("q quit"));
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
fn details_keys_and_prompt_use_the_bound_task() {
    let mut screen = empty_screen();
    let id = Uuid::new_v4();
    screen.tasks.push(task(id, "/a", "running", Instant::now()));
    let mut state = Dashboard::default();
    state.sync(&screen);
    state.key(key(KeyCode::Enter), &screen, false);
    assert_eq!(state.events_selection(120, 40, &screen), Some(id));
    assert!(state.details.is_some());
    assert_eq!(state.events_selection(120, 8, &screen), None);
    state.key(key(KeyCode::Char('c')), &screen, false);
    state.key(key(KeyCode::Esc), &screen, false);
    assert!(state.details.is_some());
    state.key(key(KeyCode::Char('c')), &screen, false);
    let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(120, 40)).unwrap();
    terminal
        .draw(|frame| render(frame, &screen, &mut state, false))
        .unwrap();
    assert_eq!(
        state.key(key(KeyCode::Char('y')), &screen, false),
        Action::Cancel(id)
    );
    state.key(key(KeyCode::Char('?')), &screen, false);
    state.key(key(KeyCode::Esc), &screen, false);
    assert!(state.details.is_some());
    state.key(key(KeyCode::Esc), &screen, false);
    assert!(state.details.is_none());
}

#[test]
fn permission_dialog_takes_keys_and_dismisses_details_prompts() {
    let mut screen = empty_screen();
    let now = Instant::now();
    let id = Uuid::new_v4();
    screen.tasks.push(task(id, "/a", "running", now));
    screen.selected_events = Some(crate::agy::ScreenEvents {
        task_id: id, dropped_older: false,
        events: (0..60).map(|n| crate::agy::ScreenEvent { received: now, event: serde_json::json!({"kind":"agent_message_chunk", "text":format!("event {n} {}", "x".repeat(140))}) }).collect(),
    });
    let mut state = Dashboard::default();
    state.sync(&screen);
    state.key(key(KeyCode::Enter), &screen, false);
    let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(120, 40)).unwrap();
    terminal
        .draw(|frame| render(frame, &screen, &mut state, true))
        .unwrap();
    state.key(key(KeyCode::Up), &screen, false);
    let request = Uuid::new_v4();
    let mut confirming = super::super::QuitPrompt::default();
    for prompt in ['c', 'q'] {
        state.key(key(KeyCode::Char(prompt)), &screen, false);
        assert!(state.prompt.is_some());
        confirming.open(None);
        confirming.bind_running(vec![id]);
        super::super::reconcile_prompts(&mut state, &mut confirming, &screen, Some(request));
        assert!(state.prompt.is_none());
        assert!(!confirming.is_open());
    }
    terminal
        .draw(|frame| render(frame, &screen, &mut state, true))
        .unwrap();
    let before = terminal.backend().buffer().clone();
    for code in [KeyCode::Char('f'), KeyCode::Char('w'), KeyCode::Up] {
        assert_eq!(
            super::super::key_action(key(code), true, true, false, 1),
            super::super::KeyAction::Review
        );
        assert_eq!(state.key(key(code), &screen, true), Action::None);
    }
    terminal
        .draw(|frame| render(frame, &screen, &mut state, true))
        .unwrap();
    assert_eq!(&before, terminal.backend().buffer());
    terminal
        .draw(|frame| {
            render(frame, &screen, &mut state, true);
            let area = frame.area();
            let dialog = Rect::new(area.x, area.y + 2, area.width, area.height - 3);
            assert!(
                crate::tui::agy::render_dialog(
                    frame,
                    dialog,
                    crate::tui::agy::Dialog {
                        id: request,
                        workspace: Path::new("/a"),
                        session: "session",
                        details: "tool action",
                        remaining: std::time::Duration::from_secs(52),
                        count: 1,
                        generation: 0,
                        code: "AC34",
                        typed: "",
                    },
                )
                .is_some()
            );
        })
        .unwrap();
    let buffer = terminal.backend().buffer();
    let row: String = (0..120).map(|x| buffer[(x, 2)].symbol()).collect();
    assert!(row.contains("Permission request 1 of 1"));
}

#[test]
fn cancel_prompt_rejects_changed_running_set_and_reports_finished_target() {
    let mut screen = empty_screen();
    let id = Uuid::new_v4();
    screen.tasks.push(task(id, "/a", "running", Instant::now()));
    let mut state = Dashboard::default();
    state.sync(&screen);
    state.key(key(KeyCode::Char('c')), &screen, false);
    let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(120, 40)).unwrap();
    terminal
        .draw(|f| render(f, &screen, &mut state, false))
        .unwrap();
    screen
        .tasks
        .push(task(Uuid::new_v4(), "/b", "running", Instant::now()));
    assert_eq!(
        state.key(key(KeyCode::Char('y')), &screen, false),
        Action::None
    );
    state.key(key(KeyCode::Char('c')), &screen, false);
    terminal
        .draw(|f| render(f, &screen, &mut state, false))
        .unwrap();
    screen.tasks[0].status = "completed".into();
    state.sync(&screen);
    assert_eq!(state.note.as_deref(), Some("Task already finished"));
}

#[test]
fn paths_use_the_supplied_home() {
    assert_eq!(
        path_text(Path::new("/home/test/work"), Some(Path::new("/home/test"))),
        "~/work"
    );
    assert_eq!(
        path_text(
            Path::new("/home/tester/work"),
            Some(Path::new("/home/test"))
        ),
        "/home/tester/work"
    );
}

#[test]
fn help_names_enter_action_for_each_focus() {
    let screen = empty_screen();
    let mut state = Dashboard::default();
    let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(120, 40)).unwrap();
    for (focus, expected) in [
        (Focus::Tasks, "Enter details"),
        (Focus::Projects, "Enter filter"),
    ] {
        state.focus = focus;
        state.help = true;
        terminal
            .draw(|f| render(f, &screen, &mut state, false))
            .unwrap();
        let buffer = terminal.backend().buffer();
        let text: String = (0..40)
            .flat_map(|y| (0..120).map(move |x| buffer[(x, y)].symbol()))
            .collect();
        assert_eq!(text.matches(expected).count(), 2);
    }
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
    let footer: String = (0..120).map(|x| buffer[(x, 39)].symbol()).collect();
    assert!(footer.contains("Enter details"));
    state.key(key(KeyCode::Tab), &screen, false);
    terminal
        .draw(|frame| render(frame, &screen, &mut state, false))
        .unwrap();
    let footer: String = (0..120)
        .map(|x| terminal.backend().buffer()[(x, 39)].symbol())
        .collect();
    assert!(footer.contains("Enter filter"));
}

#[test]
fn narrow_review_displays_count_and_seconds() {
    let mut screen = empty_screen();
    screen.pending_count = 2;
    screen.pending = Some(crate::agy::PendingPermission {
        id: Uuid::new_v4(),
        details: "action".into(),
        workspace: "/project".into(),
        session_id: "session".into(),
        deadline: Instant::now() + std::time::Duration::from_secs(52),
    });
    let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(20, 16)).unwrap();
    terminal
        .draw(|f| render(f, &screen, &mut Dashboard::default(), true))
        .unwrap();
    let buffer = terminal.backend().buffer();
    let text: String = (0..16)
        .flat_map(|y| (0..20).map(move |x| buffer[(x, y)].symbol()))
        .collect();
    assert!(text.contains("20×16"));
    assert!(text.contains("60×16"));
    assert!(text.contains("2 waiting"));
    assert!(text.contains("51s") || text.contains("52s"));
}

#[test]
fn compact_task_row_displays_last_event() {
    let mut screen = empty_screen();
    screen
        .tasks
        .push(task(Uuid::new_v4(), "/a", "failed", Instant::now()));
    let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(80, 24)).unwrap();
    terminal
        .draw(|f| render(f, &screen, &mut Dashboard::default(), false))
        .unwrap();
    let buffer = terminal.backend().buffer();
    let text: String = (0..24)
        .flat_map(|y| (0..80).map(move |x| buffer[(x, y)].symbol()))
        .collect();
    assert!(text.contains("failed safely"));
    let mut narrow = Terminal::new(ratatui::backend::TestBackend::new(60, 16)).unwrap();
    narrow
        .draw(|f| render(f, &screen, &mut Dashboard::default(), false))
        .unwrap();
    let buffer = narrow.backend().buffer();
    let text: String = (0..16)
        .flat_map(|y| (0..60).map(move |x| buffer[(x, y)].symbol()))
        .collect();
    assert!(text.contains("failed safely"));
    assert!(text.contains("Last"));
}

#[test]
fn quit_confirmation_requires_a_visible_frame() {
    let mut screen = empty_screen();
    screen
        .tasks
        .push(task(Uuid::new_v4(), "/p", "running", Instant::now()));
    let mut state = Dashboard::default();
    state.key(key(KeyCode::Char('q')), &screen, false);
    assert_eq!(
        state.key(key(KeyCode::Char('y')), &screen, false),
        Action::None
    );
    state.key(key(KeyCode::Char('q')), &screen, false);
    let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(100, 30)).unwrap();
    terminal
        .draw(|frame| render(frame, &screen, &mut state, false))
        .unwrap();
    assert_eq!(
        state.key(key(KeyCode::Char('y')), &screen, false),
        Action::Quit
    );
}

#[test]
fn repeated_navigation_moves_selection() {
    let mut screen = empty_screen();
    let now = Instant::now();
    screen.tasks = vec![
        task(Uuid::new_v4(), "/p", "running", now),
        task(Uuid::new_v4(), "/p", "running", now),
    ];
    let mut state = Dashboard::default();
    state.sync(&screen);
    let first = state.selected;
    let repeated = KeyEvent::new_with_kind(KeyCode::Down, KeyModifiers::NONE, KeyEventKind::Repeat);
    state.key(repeated, &screen, false);
    assert_ne!(state.selected, first);
}

#[test]
fn one_row_shows_waiting_count_and_deadline() {
    let mut screen = empty_screen();
    screen.pending_count = 2;
    screen.pending = Some(crate::agy::PendingPermission {
        id: Uuid::new_v4(),
        details: "action".into(),
        workspace: "/project".into(),
        session_id: "session".into(),
        deadline: Instant::now() + std::time::Duration::from_secs(52),
    });
    let mut state = Dashboard::default();
    let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(25, 1)).unwrap();
    terminal
        .draw(|frame| render(frame, &screen, &mut state, true))
        .unwrap();
    let buffer = terminal.backend().buffer();
    let text: String = (0..25).map(|x| buffer[(x, 0)].symbol()).collect();
    assert!(text.contains("2 waiting"));
    assert!(text.contains("waiting · 51s") || text.contains("waiting · 52s"));
}

#[test]
fn ctrl_c_quits_with_help_open_on_tiny_screen() {
    let screen = empty_screen();
    let mut state = Dashboard {
        help: true,
        ..Dashboard::default()
    };
    let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(25, 10)).unwrap();
    terminal
        .draw(|frame| render(frame, &screen, &mut state, false))
        .unwrap();
    assert_eq!(
        state.key(
            KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL),
            &screen,
            false
        ),
        Action::Quit
    );
}

#[path = "agy_dashboard_permission_tests.rs"]
mod permission_tests;
