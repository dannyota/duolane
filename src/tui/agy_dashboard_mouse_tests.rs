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

fn task(id: Uuid, project: &str, status: &str, started: Instant) -> ScreenTask {
    ScreenTask {
        id,
        project: project.into(),
        session_id: "12345678-abc".into(),
        title: Some("Session".into()),
        model: None,
        status: status.into(),
        outcome_message: None,
        started,
        ended: (status != "running").then_some(started),
        last_event: None,
    }
}

fn row_text(terminal: &Terminal<ratatui::backend::TestBackend>, y: u16) -> String {
    let buffer = terminal.backend().buffer();
    (0..buffer.area.width)
        .map(|x| buffer[(x, y)].symbol())
        .collect()
}

#[test]
fn collapsed_dashboard_footer_fits_sixty_columns_with_filter_and_targets() {
    let mut screen = empty_screen();
    let now = Instant::now();
    let id = Uuid::new_v4();
    screen.projects.push(ScreenProject {
        path: "/work/a".into(),
        running: 1,
        done: 0,
        failed: 0,
        cancelled: 0,
        last_activity: Some(now),
    });
    screen.tasks.push(task(id, "/work/a", "running", now));
    let mut state = Dashboard {
        filter: Some("/work/a".into()),
        ..Dashboard::default()
    };
    let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(60, 16)).unwrap();
    let mut targets = mouse::MouseTargets::default();
    terminal
        .draw(|frame| {
            targets = render_with_targets(frame, &screen, &mut state, false);
        })
        .unwrap();
    let footer = row_text(&terminal, 15);
    assert!(!footer.contains("↑↓"), "{footer:?}");
    assert!(!footer.contains("Enter"), "{footer:?}");
    for expected in [
        "p proj",
        "u plan",
        "f filt",
        "c cancel",
        "Esc clear",
        "? help",
        "q quit",
    ] {
        assert!(
            footer.contains(expected),
            "missing {expected} in {footer:?}"
        );
    }
    let actions: Vec<_> = targets.footer.iter().map(|(_, action)| *action).collect();
    assert_eq!(
        actions,
        vec![
            mouse::FooterAction::ProjectFilter,
            mouse::FooterAction::Usage,
            mouse::FooterAction::Filter,
            mouse::FooterAction::Cancel,
            mouse::FooterAction::Escape,
            mouse::FooterAction::Help,
            mouse::FooterAction::Quit,
        ]
    );
    for (rect, _) in &targets.footer {
        assert!(rect.right() <= 60);
        assert_eq!(rect.y, 15);
    }
    assert_eq!(targets.footer_action(0, 15), None);

    screen.processes_in_use = 50;
    terminal
        .draw(|frame| {
            targets = render_with_targets(frame, &screen, &mut state, false);
        })
        .unwrap();
    assert!(targets.footer.is_empty());

    screen.processes_in_use = 0;
    state.note_finished();
    terminal
        .draw(|frame| {
            targets = render_with_targets(frame, &screen, &mut state, false);
        })
        .unwrap();
    assert!(targets.footer.is_empty());
}

#[test]
fn details_drawn_over_dashboard_leaves_no_dashboard_targets_and_scrolled_rows_hold_ids() {
    let mut screen = empty_screen();
    let now = Instant::now();
    for n in 0..6 {
        screen.projects.push(ScreenProject {
            path: format!("/project/{n}").into(),
            running: 0,
            done: 1,
            failed: 0,
            cancelled: 0,
            last_activity: Some(now),
        });
    }
    let mut ids = Vec::new();
    for n in 0..8 {
        let id = Uuid::new_v4();
        ids.push(id);
        screen.tasks.push(task(
            id,
            "/project/0",
            "running",
            now + std::time::Duration::from_secs(n),
        ));
    }
    let mut state = Dashboard::default();
    state.sync(&screen);
    state.key(
        KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE),
        &screen,
        false,
    );
    for _ in 0..6 {
        state.key(
            KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
            &screen,
            false,
        );
    }
    let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(100, 30)).unwrap();
    let mut targets = mouse::MouseTargets::default();
    terminal
        .draw(|frame| {
            targets = render_with_targets(frame, &screen, &mut state, false);
        })
        .unwrap();
    assert_eq!(targets.projects.items.len(), 6);
    assert_eq!(targets.projects.items[0], None);
    assert_eq!(targets.projects.items[1], Some(PathBuf::from("/project/1")));
    assert_eq!(targets.projects.items[5], Some(PathBuf::from("/project/5")));
    assert_eq!(targets.tasks.items[0], ids[7]);

    state.click_task(ids[7], &screen);
    terminal
        .draw(|frame| {
            targets = render_with_targets(frame, &screen, &mut state, false);
        })
        .unwrap();
    assert_eq!(targets.layer, mouse::ScreenLayer::Details(ids[7]));
    assert!(targets.projects_panel.is_none());
    assert!(targets.tasks_panel.is_none());
    assert!(targets.projects.items.is_empty());
    assert!(targets.tasks.items.is_empty());
    assert!(targets.drawer.is_none());
    assert!(!targets.footer.is_empty());
}
