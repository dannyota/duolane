use super::*;

#[test]
fn card_button_armed_press_and_body_click_respect_permissions_overlays_and_resize() {
    let dir = tempfile::tempdir().unwrap();
    let count_file = dir.path().join("runs");
    let count_path = count_file.to_string_lossy().replace('\'', "'\\''");
    let json = r#"{"status":"SUCCESS","num_turns":0,"command":{"data":{"groups":[{"name":"Gemini Models","buckets":[{"window":"5h","remaining_fraction":0.7,"reset_time":"2099-01-01T00:00:00Z"}]}]}}}"#;
    let program = write_fake_agy(
        dir.path(),
        &format!("printf x >> '{count_path}'\nprintf '%s' '{json}'"),
    );
    let bridge = crate::agy::Bridge::new(program, false, true);

    let rig = Rig::new(150, 36);
    *rig.0.usage_bridge.borrow_mut() = Some(bridge);
    rig.add_project("/proj-a", 1, 0);
    rig.add_task("/proj-a", "Alpha", "running", 1);

    let btn = Rc::new(Cell::new((0u16, 0u16)));
    let btn_save = btn.clone();
    let btn_rel = btn.clone();
    let wait_start = count_file.clone();
    let check_perm = count_file.clone();
    rig.run(vec![
        Box::new(move |rig, _| {
            let deadline = Instant::now() + Duration::from_secs(5);
            while std::fs::read(&wait_start).map_or(0, |b| b.len()) < 1 && Instant::now() < deadline
            {
                std::thread::sleep(Duration::from_millis(10));
            }
            rig.0.time_offset.set(Duration::from_secs(35));
            None
        }),
        Box::new(move |rig, now| {
            let pos = rig.find("[↻");
            btn_save.set(pos);
            Some((
                mouse_event(MouseEventKind::Down(MouseButton::Left), pos.0, pos.1),
                now,
            ))
        }),
        Box::new(move |rig, now| {
            rig.set_pending();
            let (x, y) = btn_rel.get();
            Some((
                mouse_event(MouseEventKind::Up(MouseButton::Left), x, y),
                now,
            ))
        }),
        Box::new(move |_, _| {
            std::thread::sleep(Duration::from_millis(50));
            assert_eq!(std::fs::read(&check_perm).unwrap().len(), 1);
            None
        }),
    ]);

    let dir_ok = tempfile::tempdir().unwrap();
    let count_ok_file = dir_ok.path().join("runs");
    let count_ok_path = count_ok_file.to_string_lossy().replace('\'', "'\\''");
    let program_ok = write_fake_agy(
        dir_ok.path(),
        &format!("printf x >> '{count_ok_path}'\nprintf '%s' '{json}'"),
    );
    let rig_ok = Rig::new(150, 36);
    *rig_ok.0.usage_bridge.borrow_mut() = Some(crate::agy::Bridge::new(program_ok, false, true));
    rig_ok.add_project("/proj-a", 1, 0);
    let btn_ok = Rc::new(Cell::new((0u16, 0u16)));
    let btn_ok_s = btn_ok.clone();
    let btn_ok_r = btn_ok.clone();
    let btn_drag = Rc::new(Cell::new((0u16, 0u16)));
    let btn_drag_s = btn_drag.clone();
    let btn_drag_m = btn_drag.clone();
    let btn_drag_r = btn_drag.clone();
    let wait_ok_1 = count_ok_file.clone();
    let check_drag = count_ok_file.clone();
    let wait_ok_2 = count_ok_file.clone();
    rig_ok.run(vec![
        Box::new(move |rig, _| {
            let deadline = Instant::now() + Duration::from_secs(5);
            while std::fs::read(&wait_ok_1).map_or(0, |b| b.len()) < 1 && Instant::now() < deadline
            {
                std::thread::sleep(Duration::from_millis(10));
            }
            rig.0.time_offset.set(Duration::from_secs(35));
            None
        }),
        Box::new(move |rig, now| {
            let pos = rig.find("[↻");
            btn_drag_s.set(pos);
            Some((
                mouse_event(MouseEventKind::Down(MouseButton::Left), pos.0, pos.1),
                now,
            ))
        }),
        Box::new(move |_, now| {
            let (x, y) = btn_drag_m.get();
            Some((
                mouse_event(MouseEventKind::Drag(MouseButton::Left), x + 1, y),
                now,
            ))
        }),
        Box::new(move |_, now| {
            let (x, y) = btn_drag_r.get();
            Some((
                mouse_event(MouseEventKind::Up(MouseButton::Left), x, y),
                now,
            ))
        }),
        Box::new(move |rig, _| {
            std::thread::sleep(Duration::from_millis(50));
            assert_eq!(std::fs::read(&check_drag).unwrap().len(), 1);
            assert!(rig.0.output.borrow().is_empty());
            None
        }),
        Box::new(move |rig, now| {
            let pos = rig.find("[↻");
            btn_ok_s.set(pos);
            Some((
                mouse_event(MouseEventKind::Down(MouseButton::Left), pos.0, pos.1),
                now,
            ))
        }),
        Box::new(move |_, now| {
            let (x, y) = btn_ok_r.get();
            Some((
                mouse_event(MouseEventKind::Up(MouseButton::Left), x, y),
                now,
            ))
        }),
        Box::new(move |_, _| {
            let deadline = Instant::now() + Duration::from_secs(5);
            while std::fs::read(&wait_ok_2).map_or(0, |b| b.len()) < 2 && Instant::now() < deadline
            {
                std::thread::sleep(Duration::from_millis(10));
            }
            assert_eq!(std::fs::read(&wait_ok_2).unwrap().len(), 2);
            None
        }),
    ]);

    let rig2 = Rig::new(150, 36);
    rig2.add_project("/proj-a", 1, 0);
    rig2.add_task("/proj-a", "Alpha", "running", 1);
    let body_pos = Rc::new(Cell::new((0u16, 0u16)));
    let body_save = body_pos.clone();
    let body_rel = body_pos.clone();
    let body_drag_s = body_pos.clone();
    let body_drag_m = body_pos.clone();
    let body_drag_r = body_pos.clone();
    let body_help = body_pos.clone();
    let body_prompt = body_pos.clone();
    let body_resize = body_pos.clone();
    rig2.run(vec![
        Box::new(move |rig, now| {
            let (x, y) = rig.find("not checked");
            body_save.set((x, y));
            Some((
                mouse_event(MouseEventKind::Down(MouseButton::Left), x, y),
                now,
            ))
        }),
        Box::new(move |_, now| {
            let (x, y) = body_rel.get();
            Some((
                mouse_event(MouseEventKind::Up(MouseButton::Left), x, y),
                now,
            ))
        }),
        snap(),
        send_key(KeyCode::Esc),
        snap(),
        Box::new(move |_, now| {
            let (x, y) = body_drag_s.get();
            Some((
                mouse_event(MouseEventKind::Down(MouseButton::Left), x, y),
                now,
            ))
        }),
        Box::new(move |_, now| {
            let (x, y) = body_drag_m.get();
            Some((
                mouse_event(MouseEventKind::Drag(MouseButton::Left), x + 5, y),
                now,
            ))
        }),
        Box::new(move |_, now| {
            let (x, y) = body_drag_r.get();
            Some((
                mouse_event(MouseEventKind::Up(MouseButton::Left), x + 5, y),
                now,
            ))
        }),
        snap(),
        send_key(KeyCode::Esc),
        Box::new(|rig, now| {
            let (x, y) = rig.find("running 1");
            Some((
                mouse_event(MouseEventKind::Down(MouseButton::Left), x, y),
                now,
            ))
        }),
        Box::new(|rig, now| {
            let (x, y) = rig.find("running 1");
            Some((
                mouse_event(MouseEventKind::Up(MouseButton::Left), x, y),
                now,
            ))
        }),
        snap(),
        send_key(KeyCode::Char('?')),
        Box::new(move |_, now| {
            let (x, y) = body_help.get();
            Some((
                mouse_event(MouseEventKind::Down(MouseButton::Left), x, y),
                now,
            ))
        }),
        Box::new(move |_, now| {
            let (x, y) = body_prompt.get();
            Some((
                mouse_event(MouseEventKind::Up(MouseButton::Left), x, y),
                now,
            ))
        }),
        snap(),
        send_key(KeyCode::Esc),
        send_key(KeyCode::Char('c')),
        Box::new(move |_, now| {
            let (x, y) = body_resize.get();
            Some((
                mouse_event(MouseEventKind::Down(MouseButton::Left), x, y),
                now,
            ))
        }),
        snap(),
        send_key(KeyCode::Esc),
        Box::new(move |rig, now| {
            let (x, y) = rig.find("not checked");
            rig.0.size.set((110, 32));
            Some((
                mouse_event(MouseEventKind::Down(MouseButton::Left), x, y),
                now,
            ))
        }),
        snap(),
        Box::new(|rig, now| {
            let (x, y) = rig.find("Antigravity plan");
            Some((
                mouse_event(MouseEventKind::Down(MouseButton::Left), x, y),
                now,
            ))
        }),
        Box::new(|rig, now| {
            let (x, y) = rig.find("Antigravity plan");
            Some((
                mouse_event(MouseEventKind::Up(MouseButton::Left), x, y),
                now,
            ))
        }),
        snap(),
    ]);
    let frames = rig2.0.frames.borrow();
    assert!(frames[0][0].contains("Usage"), "{}", frames[0][0]);
    assert!(frames[0].join("\n").contains("Antigravity plan"));
    assert!(frames[1].join("\n").contains("Tasks"));
    assert!(!frames[2][0].contains("Usage"));
    assert!(!rig2.0.output.borrow().is_empty());
    assert!(!frames[3][0].contains("Usage"));
    assert!(frames[4].join("\n").contains("Keys"));
    assert!(!frames[4][0].contains("Usage"));
    assert!(frames[5][35].contains("? y/N"));
    assert!(!frames[5][0].contains("Usage"));
    assert!(!frames[6][0].contains("Usage"));
    assert!(frames[7][0].contains("Usage"), "{}", frames[7][0]);
}

#[test]
fn footers_fit_100_and_60_columns_and_each_listed_hint_acts_as_its_key() {
    let screen = sample_screen();
    let mut dashboard = dashboard::Dashboard::default();

    let (rows_100, targets_100) = draw_screen(100, 30, &screen, &mut dashboard);
    let f100 = &rows_100[29];
    assert!(f100.starts_with(' '), "{f100:?}");
    assert!(f100.contains("↑↓ move"), "{f100:?}");
    assert!(f100.contains("q quit"), "{f100:?}");
    assert!(!f100.contains("Ctrl+C"), "{f100:?}");
    let actions_100: Vec<_> = targets_100.footer.iter().map(|(_, a)| *a).collect();
    assert_eq!(
        actions_100,
        vec![
            mouse::FooterAction::Tab,
            mouse::FooterAction::ProjectFilter,
            mouse::FooterAction::ToggleDrawer,
            mouse::FooterAction::Usage,
            mouse::FooterAction::Cancel,
            mouse::FooterAction::Help,
            mouse::FooterAction::Quit,
        ]
    );
    for (rect, _) in &targets_100.footer {
        assert!(rect.right() <= 100, "{rect:?}");
    }

    dashboard.key(key_event(KeyCode::Char('p')), &screen, false);
    let (rows_100f, targets_100f) = draw_screen(100, 30, &screen, &mut dashboard);
    let f100f = &rows_100f[29];
    assert!(!f100f.contains("↑↓ move"), "{f100f:?}");
    assert!(f100f.contains("Esc clear"), "{f100f:?}");
    let actions_100f: Vec<_> = targets_100f.footer.iter().map(|(_, a)| *a).collect();
    assert_eq!(
        actions_100f,
        vec![
            mouse::FooterAction::Tab,
            mouse::FooterAction::ProjectFilter,
            mouse::FooterAction::ToggleDrawer,
            mouse::FooterAction::Usage,
            mouse::FooterAction::Cancel,
            mouse::FooterAction::Escape,
            mouse::FooterAction::Help,
            mouse::FooterAction::Quit,
        ]
    );
    for (rect, _) in &targets_100f.footer {
        assert!(rect.right() <= 100, "{rect:?}");
    }

    let (rows_60f, targets_60f) = draw_screen(60, 16, &screen, &mut dashboard);
    let f60f = &rows_60f[15];
    assert!(!f60f.contains("↑↓"), "{f60f:?}");
    assert!(!f60f.contains("Enter"), "{f60f:?}");
    for expected in [
        "p proj",
        "u plan",
        "c cancel",
        "Esc clear",
        "? help",
        "q quit",
    ] {
        assert!(f60f.contains(expected), "missing {expected} in {f60f:?}");
    }
    let actions_60f: Vec<_> = targets_60f.footer.iter().map(|(_, a)| *a).collect();
    assert_eq!(
        actions_60f,
        vec![
            mouse::FooterAction::ProjectFilter,
            mouse::FooterAction::Usage,
            mouse::FooterAction::Cancel,
            mouse::FooterAction::Escape,
            mouse::FooterAction::Help,
            mouse::FooterAction::Quit,
        ]
    );
    for (rect, _) in &targets_60f.footer {
        assert!(rect.right() <= 60, "{rect:?}");
    }

    let rig = Rig::new(100, 30);
    rig.add_project("/proj-a", 1, 0);
    rig.add_task("/proj-a", "Alpha", "running", 1);
    rig.run(vec![
        click_text("Tab focus"),
        snap(),
        click_text("Tab focus"),
        click_text("u usage"),
        snap(),
        click_text("Esc back"),
        snap(),
        click_text("p project"),
        snap(),
        click_text("Esc clear"),
        snap(),
        click_text("l live"),
        snap(),
        click_text("c cancel"),
        snap(),
        send_key(KeyCode::Esc),
        click_text("? help"),
        snap(),
        send_key(KeyCode::Esc),
        click_text("q quit"),
        snap(),
    ]);
    let frames = rig.0.frames.borrow();
    assert!(frames[0][29].contains("Enter filter"));
    assert!(frames[1][0].contains("Usage"));
    assert!(frames[2].join("\n").contains("Tasks"));
    assert!(frames[3].join("\n").contains("Tasks · /proj-a"));
    assert!(!frames[4].join("\n").contains("Tasks · /proj-a"));
    assert!(!frames[5].join("\n").contains(" Live "));
    assert!(frames[6][29].contains("? y/N"));
    assert!(frames[7].join("\n").contains("Keys"));
    assert!(frames[8][29].contains("Stop the bridge? y/N"));

    let rig_small = Rig::new(60, 16);
    rig_small.add_project("/proj-a", 1, 0);
    rig_small.add_task("/proj-a", "Alpha", "running", 1);
    rig_small.run(vec![
        click_text("u plan"),
        snap(),
        click_text("Esc back"),
        click_text("p proj"),
        snap(),
        click_text("Esc clear"),
        snap(),
        click_text("c cancel"),
        snap(),
        send_key(KeyCode::Esc),
        click_text("? help"),
        snap(),
        send_key(KeyCode::Esc),
        click_text("q quit"),
        snap(),
    ]);
    let sframes = rig_small.0.frames.borrow();
    assert!(sframes[0][0].contains("Usage"));
    assert!(sframes[1].join("\n").contains("Tasks · /proj-a"));
    assert!(!sframes[2].join("\n").contains("Tasks · /proj-a"));
    assert!(sframes[3][15].contains("? y/N"));
    assert!(sframes[4].join("\n").contains("Keys"));
    assert!(sframes[5][15].contains("Stop the bridge? y/N"));
}
