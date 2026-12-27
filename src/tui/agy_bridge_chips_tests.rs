use super::*;
use crate::agy::{ScreenEvent, ScreenEvents};

fn find_row(rows: &[String], needle: &str) -> (usize, String) {
    rows.iter()
        .enumerate()
        .find(|(_, row)| row.contains(needle))
        .map(|(idx, row)| (idx, row.clone()))
        .unwrap_or_else(|| panic!("missing {needle:?} in:\n{}", rows.join("\n")))
}

#[test]
fn tasks_chips_render_with_counts_after_project_filter_and_keep_current_when_narrow() {
    let screen = sample_screen();
    let mut dashboard = dashboard::Dashboard::default();

    let (rows, _) = draw_screen(120, 36, &screen, &mut dashboard);
    let (_, title) = find_row(&rows, "Tasks");
    assert!(
        title.contains("Tasks  [All 7]  Running 2  Failed 3"),
        "{title:?}"
    );

    let mut empty = sample_screen();
    empty.tasks.clear();
    let (empty_rows, _) = draw_screen(120, 36, &empty, &mut dashboard);
    let (_, empty_title) = find_row(&empty_rows, "Tasks");
    assert!(
        empty_title.contains("Tasks  [All]  Running  Failed"),
        "{empty_title:?}"
    );

    let long_path = format!("/work/{}", "segment/".repeat(8));
    let mut long_screen = sample_screen();
    long_screen.projects[0].path = long_path.clone().into();
    for task in &mut long_screen.tasks {
        if task.project == Path::new("/work/alpha") {
            task.project = long_path.clone().into();
        }
    }
    let mut filtered = dashboard::Dashboard::default();
    filtered.sync(&screen);
    filtered.key(key_event(KeyCode::Char('p')), &screen, false);
    let (proj_rows, _) = draw_screen(120, 36, &screen, &mut filtered);
    let (_, proj_title) = find_row(&proj_rows, "Tasks · /work/alpha");
    assert!(
        proj_title.contains("Tasks · /work/alpha  [All 6]  Running 2  Failed 2"),
        "{proj_title:?}"
    );

    let mut narrow = dashboard::Dashboard::default();
    narrow.sync(&long_screen);
    narrow.key(key_event(KeyCode::Char('p')), &long_screen, false);
    narrow.key(key_event(KeyCode::Char('f')), &long_screen, false);
    narrow.key(key_event(KeyCode::Char('f')), &long_screen, false);
    let (narrow_rows, narrow_targets) = draw_screen(60, 16, &long_screen, &mut narrow);
    let (title_y, narrow_title) = find_row(&narrow_rows, "Tasks");
    assert!(narrow_title.contains("[Failed 2]"), "{narrow_title:?}");
    assert!(
        !narrow_title.contains("Running 2"),
        "non-current chip should drop when narrow: {narrow_title:?}"
    );
    let chip_target = narrow_targets
        .filter_chips
        .iter()
        .find(|chip| chip.filter == dashboard::TaskFilter::Failed)
        .expect("narrow title should keep current chip target");
    assert_eq!(chip_target.area.y, title_y as u16);
    let hit_text: String = narrow_title
        .chars()
        .skip(usize::from(chip_target.area.x))
        .take(usize::from(chip_target.area.width))
        .collect();
    assert_eq!(hit_text, "[Failed 2]");
    assert_eq!(narrow_targets.drawer, None);
    let (full_rows, full_targets) = draw_screen(100, 30, &long_screen, &mut narrow);
    let (full_title_y, _) = find_row(&full_rows, "[Failed 2]");
    let drawer = full_targets.drawer.expect("drawer should be visible");
    assert_ne!(full_title_y as u16, drawer.area.y);
    assert!(title_y > 0);
}

#[test]
fn tasks_chips_filter_running_and_failed_outcomes_within_project_filter() {
    let screen = sample_screen();
    let mut dashboard = dashboard::Dashboard::default();

    let (_, all_targets) = draw_screen(120, 36, &screen, &mut dashboard);
    assert_eq!(all_targets.tasks.items.len(), 7);

    dashboard.key(key_event(KeyCode::Char('f')), &screen, false);
    let (run_rows, run_targets) = draw_screen(120, 36, &screen, &mut dashboard);
    assert_eq!(run_targets.tasks.items.len(), 2);
    for id in &run_targets.tasks.items {
        let task = screen.tasks.iter().find(|t| t.id == *id).unwrap();
        assert_eq!(task.status, "running");
    }
    let (_, run_title) = find_row(&run_rows, "Tasks");
    assert!(run_title.contains("[Running 2]"), "{run_title:?}");

    dashboard.key(key_event(KeyCode::Char('f')), &screen, false);
    let (fail_rows, fail_targets) = draw_screen(120, 36, &screen, &mut dashboard);
    assert_eq!(fail_targets.tasks.items.len(), 3);
    let fail_statuses: Vec<&str> = fail_targets
        .tasks
        .items
        .iter()
        .map(|id| {
            screen
                .tasks
                .iter()
                .find(|t| t.id == *id)
                .unwrap()
                .status
                .as_str()
        })
        .collect();
    assert!(fail_statuses.contains(&"failed"));
    assert!(fail_statuses.contains(&"timed_out"));
    assert!(fail_statuses.contains(&"cancellation_unconfirmed"));
    assert!(!fail_statuses.contains(&"cancelled"));
    assert!(!fail_statuses.contains(&"completed"));
    assert!(!fail_statuses.contains(&"running"));
    let (_, fail_title) = find_row(&fail_rows, "Tasks");
    assert!(fail_title.contains("[Failed 3]"), "{fail_title:?}");

    dashboard.key(key_event(KeyCode::Char('f')), &screen, false);
    dashboard.key(key_event(KeyCode::Tab), &screen, false);
    dashboard.key(key_event(KeyCode::Down), &screen, false);
    dashboard.key(key_event(KeyCode::Enter), &screen, false);
    dashboard.key(key_event(KeyCode::Char('f')), &screen, false);
    let (_, proj_run_targets) = draw_screen(120, 36, &screen, &mut dashboard);
    assert_eq!(proj_run_targets.tasks.items.len(), 2);
    for id in &proj_run_targets.tasks.items {
        let task = screen.tasks.iter().find(|t| t.id == *id).unwrap();
        assert_eq!(task.project, Path::new("/work/alpha"));
        assert_eq!(task.status, "running");
    }

    dashboard.key(key_event(KeyCode::Char('f')), &screen, false);
    let (proj_fail_rows, proj_fail_targets) = draw_screen(120, 36, &screen, &mut dashboard);
    assert_eq!(proj_fail_targets.tasks.items.len(), 2);
    for id in &proj_fail_targets.tasks.items {
        let task = screen.tasks.iter().find(|t| t.id == *id).unwrap();
        assert_eq!(task.project, Path::new("/work/alpha"));
        assert!(matches!(task.status.as_str(), "failed" | "timed_out"));
    }
    let (_, proj_fail_title) = find_row(&proj_fail_rows, "Tasks · /work/alpha");
    assert!(
        proj_fail_title.contains("[Failed 2]"),
        "{proj_fail_title:?}"
    );
}

#[test]
fn f_cycles_dashboard_chips_keeps_details_follow_and_esc_clears_chip_before_project() {
    let mut screen = sample_screen();
    let mut dashboard = dashboard::Dashboard::default();
    dashboard.sync(&screen);
    let running_id = dashboard.selected.unwrap();
    screen.selected_events = Some(ScreenEvents {
        task_id: running_id,
        dropped_older: false,
        events: (0..40)
            .map(|n| ScreenEvent {
                received: screen.started,
                event: serde_json::json!({
                    "cursor": n,
                    "kind": "agent_message_chunk",
                    "text": format!("line {n}")
                }),
            })
            .collect(),
    });

    for expected in ["[Running 2]", "[Failed 3]", "[All 7]"] {
        dashboard.key(key_event(KeyCode::Char('f')), &screen, false);
        let (rows, _) = draw_screen(120, 36, &screen, &mut dashboard);
        let (_, title) = find_row(&rows, "Tasks");
        assert!(title.contains(expected), "{title:?}");
    }

    dashboard.key(key_event(KeyCode::Tab), &screen, false);
    dashboard.key(key_event(KeyCode::Down), &screen, false);
    dashboard.key(key_event(KeyCode::Enter), &screen, false);
    dashboard.key(key_event(KeyCode::Char('f')), &screen, false);
    let (rows, _) = draw_screen(120, 36, &screen, &mut dashboard);
    let (_, title) = find_row(&rows, "Tasks · /work/alpha");
    assert!(title.contains("[Running 2]"), "{title:?}");
    let running_id = dashboard.selected.unwrap();
    screen.selected_events = Some(ScreenEvents {
        task_id: running_id,
        dropped_older: false,
        events: (0..40)
            .map(|n| ScreenEvent {
                received: screen.started,
                event: serde_json::json!({
                    "cursor": n,
                    "kind": "agent_message_chunk",
                    "text": format!("line {n}")
                }),
            })
            .collect(),
    });

    dashboard.key(key_event(KeyCode::Enter), &screen, false);
    let _ = draw_screen(120, 36, &screen, &mut dashboard);
    dashboard.key(key_event(KeyCode::Up), &screen, false);
    let (paused_rows, _) = draw_screen(120, 36, &screen, &mut dashboard);
    assert!(paused_rows.join("\n").contains("PAUSED"));

    dashboard.key(key_event(KeyCode::Char('f')), &screen, false);
    let (following_rows, _) = draw_screen(120, 36, &screen, &mut dashboard);
    assert!(following_rows.join("\n").contains("FOLLOWING"));

    dashboard.key(key_event(KeyCode::Esc), &screen, false);
    let (back_rows, _) = draw_screen(120, 36, &screen, &mut dashboard);
    let (_, back_title) = find_row(&back_rows, "Tasks · /work/alpha");
    assert!(back_title.contains("[Running 2]"), "{back_title:?}");

    dashboard.key(key_event(KeyCode::Esc), &screen, false);
    let (after_first_esc, _) = draw_screen(120, 36, &screen, &mut dashboard);
    let (_, first_esc_title) = find_row(&after_first_esc, "Tasks · /work/alpha");
    assert!(first_esc_title.contains("[All 6]"), "{first_esc_title:?}");

    dashboard.key(key_event(KeyCode::Esc), &screen, false);
    let (after_second_esc, _) = draw_screen(120, 36, &screen, &mut dashboard);
    let (_, second_esc_title) = find_row(&after_second_esc, "Tasks");
    assert!(
        !second_esc_title.contains("Tasks · "),
        "{second_esc_title:?}"
    );
    assert!(second_esc_title.contains("[All 7]"), "{second_esc_title:?}");
}

#[test]
fn chip_armed_press_acts_on_unmoved_release_and_blocks_permission_drag_help_and_prompt() {
    let rig = Rig::new(120, 36);
    rig.add_project("/proj-a", 1, 1);
    let run_id = rig.add_task("/proj-a", "Alpha", "running", 2);
    rig.add_task("/proj-a", "Beta", "failed", 1);
    rig.0.events.borrow_mut().insert(
        run_id,
        vec![ScreenEvent {
            received: rig.0.start,
            event: serde_json::json!({"cursor": 1, "kind": "agent_message_chunk", "text": "live output"}),
        }],
    );

    let fail_pos = Rc::new(Cell::new((0u16, 0u16)));
    let fail_s1 = fail_pos.clone();
    let fail_r1 = fail_pos.clone();
    let fail_s2 = fail_pos.clone();
    let fail_m2 = fail_pos.clone();
    let fail_r2 = fail_pos.clone();
    let fail_h1 = fail_pos.clone();
    let fail_h2 = fail_pos.clone();
    let fail_p1 = fail_pos.clone();
    let fail_p2 = fail_pos.clone();
    let fail_ok1 = fail_pos.clone();
    let fail_ok2 = fail_pos.clone();

    rig.run(vec![
        Box::new(|_, _| None),
        Box::new(move |rig, now| {
            let (lx, ly) = rig.find("live output");
            Some((
                mouse_event(MouseEventKind::Down(MouseButton::Left), lx, ly),
                now,
            ))
        }),
        Box::new(move |rig, now| {
            let (lx, ly) = rig.find("live output");
            Some((
                mouse_event(MouseEventKind::Drag(MouseButton::Left), lx + 4, ly),
                now,
            ))
        }),
        Box::new(move |rig, now| {
            let (lx, ly) = rig.find("live output");
            Some((
                mouse_event(MouseEventKind::Up(MouseButton::Left), lx + 4, ly),
                now,
            ))
        }),
        snap(),
        Box::new(move |rig, now| {
            let pos = rig.find("Failed 1");
            fail_s1.set(pos);
            Some((
                mouse_event(MouseEventKind::Down(MouseButton::Left), pos.0, pos.1),
                now,
            ))
        }),
        Box::new(move |rig, now| {
            rig.set_pending();
            let (x, y) = fail_r1.get();
            Some((
                mouse_event(MouseEventKind::Up(MouseButton::Left), x, y),
                now,
            ))
        }),
        Box::new(|rig, _| {
            *rig.0.pending.borrow_mut() = None;
            None
        }),
        snap(),
        Box::new(move |rig, now| {
            let pos = rig.find("Failed 1");
            fail_s2.set(pos);
            Some((
                mouse_event(MouseEventKind::Down(MouseButton::Left), pos.0, pos.1),
                now,
            ))
        }),
        Box::new(move |_, now| {
            let (x, y) = fail_m2.get();
            Some((
                mouse_event(MouseEventKind::Drag(MouseButton::Left), x + 1, y),
                now,
            ))
        }),
        Box::new(move |_, now| {
            let (x, y) = fail_r2.get();
            Some((
                mouse_event(MouseEventKind::Up(MouseButton::Left), x, y),
                now,
            ))
        }),
        snap(),
        send_key(KeyCode::Char('?')),
        Box::new(move |_, now| {
            let (x, y) = fail_h1.get();
            Some((
                mouse_event(MouseEventKind::Down(MouseButton::Left), x, y),
                now,
            ))
        }),
        Box::new(move |_, now| {
            let (x, y) = fail_h2.get();
            Some((
                mouse_event(MouseEventKind::Up(MouseButton::Left), x, y),
                now,
            ))
        }),
        send_key(KeyCode::Esc),
        snap(),
        send_key(KeyCode::Char('c')),
        Box::new(move |_, now| {
            let (x, y) = fail_p1.get();
            Some((
                mouse_event(MouseEventKind::Down(MouseButton::Left), x, y),
                now,
            ))
        }),
        Box::new(move |_, now| {
            let (x, y) = fail_p2.get();
            Some((
                mouse_event(MouseEventKind::Up(MouseButton::Left), x, y),
                now,
            ))
        }),
        send_key(KeyCode::Esc),
        snap(),
        Box::new(move |rig, now| {
            let pos = rig.find("Failed 1");
            fail_ok1.set(pos);
            Some((
                mouse_event(MouseEventKind::Down(MouseButton::Left), pos.0, pos.1),
                now,
            ))
        }),
        Box::new(move |_, now| {
            let (x, y) = fail_ok2.get();
            Some((
                mouse_event(MouseEventKind::Up(MouseButton::Left), x, y),
                now,
            ))
        }),
        snap(),
    ]);

    let frames = rig.0.frames.borrow();
    assert!(frames[0].join("\n").contains("SELECTED · frozen"));
    for idx in 1..=4 {
        let (_, title) = find_row(&frames[idx], "Tasks");
        assert!(
            title.contains("[All 2]"),
            "frame {idx} changed chip unexpectedly: {title:?}"
        );
    }
    let (_, final_title) = find_row(&frames[5], "Tasks");
    assert!(final_title.contains("[Failed 1]"), "{final_title:?}");
    assert!(!frames[5].join("\n").contains("SELECTED · frozen"));
    assert!(frames[5].join("\n").contains("Beta"));
    assert!(!frames[5].join("\n").contains("Alpha"));

    let rig_bypass = Rig::new(120, 36);
    rig_bypass.0.review.set(false);
    rig_bypass.add_project("/proj-a", 1, 1);
    rig_bypass.add_task("/proj-a", "Alpha", "running", 2);
    rig_bypass.add_task("/proj-a", "Beta", "failed", 1);
    rig_bypass.set_pending();
    let mut terminal = Terminal::new(TestBackend::new(120, 36)).unwrap();
    let mut dash = dashboard::Dashboard::default();
    let mut ms = mouse::MouseState::default();
    let confirming = QuitPrompt::default();
    let t0 = Instant::now();
    let screen = rig_bypass.screen(None);
    let mut targets = mouse::MouseTargets::default();
    terminal
        .draw(|frame| {
            targets = dashboard::render_with_targets(frame, &screen, &mut dash, false);
            targets.generation = screen.pending_generation;
            targets.buffer = Some(frame.buffer_mut().clone());
        })
        .unwrap();
    let fail_chip = targets
        .filter_chips
        .iter()
        .find(|chip| chip.filter == dashboard::TaskFilter::Failed)
        .unwrap()
        .area;
    ms.mark_frame(targets, t0);
    struct Fixed120;
    impl screen_loop::TerminalSize<TestBackend> for Fixed120 {
        fn size(&mut self, _: &mut Terminal<TestBackend>) -> std::io::Result<(u16, u16)> {
            Ok((120, 36))
        }
    }
    let mut sz = Fixed120;
    for kind in [
        MouseEventKind::Down(MouseButton::Left),
        MouseEventKind::Up(MouseButton::Left),
    ] {
        mouse::handle_mouse(
            &rig_bypass,
            &mut terminal,
            &mut sz,
            &mut dash,
            &confirming,
            &mut ms,
            crossterm::event::MouseEvent {
                kind,
                column: fail_chip.x,
                row: fail_chip.y,
                modifiers: KeyModifiers::NONE,
            },
            t0,
            t0,
        );
    }
    assert_eq!(dash.task_filter, dashboard::TaskFilter::All);
    assert!(!ms.armed.is_armed());
}

#[test]
fn chip_change_keeps_visible_task_or_selects_first_and_keeps_open_details_task() {
    let now = Instant::now();
    let mut tasks = Vec::new();
    let mut ids = Vec::new();
    for index in 0..8u64 {
        let id = Uuid::new_v4();
        ids.push(id);
        let status = match index {
            0..=3 => "running",
            4 => "completed",
            _ => "failed",
        };
        tasks.push(ScreenTask {
            id,
            project: "/work/alpha".into(),
            session_id: format!("sess-{index:04}"),
            title: Some(format!("Task {index}")),
            model: Some("gemini-4-neon".into()),
            status: status.into(),
            outcome_message: (status != "running").then(|| format!("out {index}")),
            started: now + Duration::from_secs(10 - index),
            ended: (status != "running").then_some(now + Duration::from_secs(10 - index)),
            last_event: None,
        });
    }
    let screen = Screen {
        started: now,
        started_wall: SystemTime::now(),
        processes_in_use: 4,
        process_limit: 50,
        projects: vec![ScreenProject {
            path: "/work/alpha".into(),
            running: 4,
            done: 1,
            failed: 3,
            cancelled: 0,
            last_activity: Some(now),
        }],
        tasks,
        selected_events: None,
        pending_count: 0,
        pending_generation: 0,
        pending: None,
    };

    let mut dashboard = dashboard::Dashboard::default();
    dashboard.sync(&screen);
    for _ in 0..6 {
        dashboard.key(key_event(KeyCode::Down), &screen, false);
    }
    let chosen_failed = ids[6];
    assert_eq!(dashboard.selected, Some(chosen_failed));

    dashboard.set_task_filter(dashboard::TaskFilter::Failed, &screen);
    assert_eq!(dashboard.selected, Some(chosen_failed));

    dashboard.key(key_event(KeyCode::Char('f')), &screen, false);
    assert_eq!(dashboard.selected, Some(chosen_failed));

    dashboard.key(key_event(KeyCode::Up), &screen, false);
    dashboard.key(key_event(KeyCode::Up), &screen, false);
    let completed_id = ids[4];
    assert_eq!(dashboard.selected, Some(completed_id));
    dashboard.key(key_event(KeyCode::Char('f')), &screen, false);
    assert_eq!(dashboard.selected, Some(ids[0]));
    let (_, targets) = draw_screen(100, 30, &screen, &mut dashboard);
    assert_eq!(targets.tasks.items.first().copied(), Some(ids[0]));

    dashboard.key(key_event(KeyCode::Esc), &screen, false);
    for _ in 0..4 {
        dashboard.key(key_event(KeyCode::Down), &screen, false);
    }
    assert_eq!(dashboard.selected, Some(completed_id));
    dashboard.key(key_event(KeyCode::Enter), &screen, false);
    assert_eq!(dashboard.details_id(), Some(completed_id));
    dashboard.task_filter = dashboard::TaskFilter::Running;
    dashboard.sync(&screen);
    assert_eq!(dashboard.details_id(), Some(completed_id));
    let (details_rows, _) = draw_screen(100, 30, &screen, &mut dashboard);
    assert!(
        details_rows
            .join("\n")
            .contains(&format!("Task ID  {completed_id}"))
    );
}

#[test]
fn dashboard_footers_fit_100_and_60_columns_with_chip_filter_and_hints_act() {
    let screen = sample_screen();
    let mut dashboard = dashboard::Dashboard::default();

    let (rows_100, targets_100) = draw_screen(100, 30, &screen, &mut dashboard);
    let f100 = &rows_100[29];
    assert!(f100.contains("↑↓ move"), "{f100:?}");
    assert!(f100.contains("f filter"), "{f100:?}");
    assert!(!f100.contains("Esc clear"), "{f100:?}");
    assert!(f100.contains("q quit"), "{f100:?}");
    for (rect, _) in &targets_100.footer {
        assert!(rect.right() <= 100, "{rect:?}");
    }

    dashboard.key(key_event(KeyCode::Char('f')), &screen, false);
    let (rows_100c, targets_100c) = draw_screen(100, 30, &screen, &mut dashboard);
    let f100c = &rows_100c[29];
    assert!(!f100c.contains("↑↓ move"), "{f100c:?}");
    assert!(f100c.contains("f filter"), "{f100c:?}");
    assert!(f100c.contains("Esc clear"), "{f100c:?}");
    assert!(f100c.contains("q quit"), "{f100c:?}");
    for (rect, _) in &targets_100c.footer {
        assert!(rect.right() <= 100, "{rect:?}");
    }

    let (rows_60c, targets_60c) = draw_screen(60, 16, &screen, &mut dashboard);
    let f60c = &rows_60c[15];
    for expected in [
        "p proj",
        "u plan",
        "f filt",
        "c cancel",
        "Esc clear",
        "? help",
        "q quit",
    ] {
        assert!(f60c.contains(expected), "missing {expected} in {f60c:?}");
    }
    for (rect, _) in &targets_60c.footer {
        assert!(rect.right() <= 60, "{rect:?}");
    }

    let rig = Rig::new(100, 30);
    rig.add_project("/proj-a", 1, 1);
    rig.add_task("/proj-a", "Alpha", "running", 2);
    rig.add_task("/proj-a", "Beta", "failed", 1);
    rig.run(vec![
        click_text("p project"),
        click_text("f filter"),
        snap(),
        click_text("Esc clear"),
        snap(),
        click_text("Esc clear"),
        snap(),
    ]);
    let frames = rig.0.frames.borrow();
    assert!(find_row(&frames[0], "Tasks").1.contains("[Running 1]"));
    assert!(find_row(&frames[0], "Tasks").1.contains("/proj-a"));
    assert!(find_row(&frames[1], "Tasks").1.contains("[All 2]"));
    assert!(find_row(&frames[1], "Tasks").1.contains("/proj-a"));
    assert!(!find_row(&frames[2], "Tasks").1.contains("/proj-a"));

    let rig60 = Rig::new(60, 16);
    rig60.add_project("/proj-a", 1, 1);
    rig60.add_task("/proj-a", "Alpha", "running", 2);
    rig60.add_task("/proj-a", "Beta", "failed", 1);
    rig60.run(vec![
        click_text("f filt"),
        snap(),
        click_text("Esc clear"),
        snap(),
    ]);
    let sframes = rig60.0.frames.borrow();
    assert!(find_row(&sframes[0], "Tasks").1.contains("[Running 1]"));
    assert!(find_row(&sframes[1], "Tasks").1.contains("[All 2]"));
}
