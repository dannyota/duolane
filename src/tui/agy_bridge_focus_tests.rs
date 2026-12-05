use super::*;

#[test]
fn focus_loss_cancels_drawer_resize_drag() {
    let rig = Rig::new(100, 30);
    rig.add_project("/proj-a", 1, 0);
    rig.add_task("/proj-a", "Alpha", "running", 1);
    let before = Rc::new(Cell::new(0));
    let saved = before.clone();
    rig.run(vec![
        Box::new(move |rig, _| {
            saved.set(rig.drawer_height().unwrap());
            None
        }),
        grab_live_border(),
        Box::new(|_, now| Some((Event::FocusLost, now))),
        Box::new(|_, now| Some((Event::FocusGained, now))),
        drag_to(10, 10),
        release_at(10, 10),
    ]);
    assert_eq!(rig.drawer_height(), Some(before.get()));
}

#[test]
fn details_drag_freezes_visible_metadata() {
    let rig = Rig::new(100, 30);
    rig.add_project("/proj-a", 1, 0);
    rig.add_task("/proj-a", "Alpha", "running", 1);
    let mut state = rig.run_with_state(vec![
        click_text("Alpha"),
        Box::new(|rig, now| {
            let (x, y) = rig.find("Project");
            Some((
                mouse_event(MouseEventKind::Down(MouseButton::Left), x, y),
                now,
            ))
        }),
        Box::new(|rig, _| {
            rig.0.tasks.borrow_mut()[0].project = "/changed".into();
            None
        }),
        Box::new(|rig, now| {
            let (x, y) = rig.find("Project");
            Some((
                mouse_event(MouseEventKind::Drag(MouseButton::Left), x + 6, y),
                now,
            ))
        }),
        snap(),
        Box::new(|rig, now| {
            let (x, y) = rig.find("Project");
            Some((
                mouse_event(MouseEventKind::Up(MouseButton::Left), x + 6, y),
                now,
            ))
        }),
    ]);
    assert!(rig.0.frames.borrow()[0].join("\n").contains("SELECTING"));
    assert!(rig.0.frames.borrow()[0].join("\n").contains("/proj-a"));
    assert_eq!(
        state.selection.take_copy_intent(),
        Some(crate::tui::selection::Effect::Copy("Project".into()))
    );
}

#[test]
fn live_selection_copies_visible_cells() {
    let rig = Rig::new(100, 30);
    rig.add_project("/proj-a", 1, 0);
    let id = rig.add_task("/proj-a", "Alpha", "running", 1);
    rig.0.events.borrow_mut().insert(
        id,
        vec![ScreenEvent {
            received: rig.0.start,
            event: serde_json::json!({"kind": "agent_message_chunk", "text": "visible text"}),
        }],
    );
    let mut state = rig.run_with_state(vec![
        snap(),
        Box::new(|rig, now| {
            let (x, y) = rig.find("visible text");
            Some((
                mouse_event(MouseEventKind::Down(MouseButton::Left), x, y),
                now,
            ))
        }),
        Box::new(|rig, now| {
            let (x, y) = rig.find("visible text");
            Some((
                mouse_event(MouseEventKind::Drag(MouseButton::Left), x + 6, y),
                now,
            ))
        }),
        Box::new(|rig, now| {
            let (x, y) = rig.find("visible text");
            Some((
                mouse_event(MouseEventKind::Up(MouseButton::Left), x + 6, y),
                now,
            ))
        }),
    ]);
    assert_eq!(
        state.selection.take_copy_intent(),
        Some(crate::tui::selection::Effect::Copy("visible".into()))
    );
}

#[test]
fn pending_permission_cancels_selection_before_release() {
    for review in [true, false] {
        let rig = Rig::new(100, 30);
        rig.0.review.set(review);
        rig.add_project("/proj-a", 1, 0);
        rig.add_task("/proj-a", "Alpha", "running", 1);
        let mut state = rig.run_with_state(vec![
            click_text("Alpha"),
            Box::new(|rig, now| {
                let (x, y) = rig.find("Project");
                Some((
                    mouse_event(MouseEventKind::Down(MouseButton::Left), x, y),
                    now,
                ))
            }),
            Box::new(|rig, now| {
                let (x, y) = rig.find("Project");
                Some((
                    mouse_event(MouseEventKind::Drag(MouseButton::Left), x + 6, y),
                    now,
                ))
            }),
            Box::new(|rig, now| {
                let (x, y) = rig.find("Project");
                rig.set_pending();
                Some((
                    mouse_event(MouseEventKind::Up(MouseButton::Left), x + 6, y),
                    now,
                ))
            }),
        ]);
        assert_eq!(state.selection.take_copy_intent(), None);
    }
}

#[test]
fn release_after_focus_loss_or_task_removal_never_copies() {
    for remove in [false, true] {
        let rig = Rig::new(100, 30);
        rig.add_project("/proj-a", 1, 0);
        rig.add_task("/proj-a", "Alpha", "running", 1);
        let mut state = rig.run_with_state(vec![
            click_text("Alpha"),
            Box::new(|rig, now| {
                let (x, y) = rig.find("Project");
                Some((
                    mouse_event(MouseEventKind::Down(MouseButton::Left), x, y),
                    now,
                ))
            }),
            Box::new(|rig, now| {
                let (x, y) = rig.find("Project");
                Some((
                    mouse_event(MouseEventKind::Drag(MouseButton::Left), x + 6, y),
                    now,
                ))
            }),
            Box::new(move |rig, now| {
                if remove {
                    rig.0.tasks.borrow_mut().clear();
                    Some((
                        mouse_event(MouseEventKind::Up(MouseButton::Left), 10, 2),
                        now,
                    ))
                } else {
                    Some((Event::FocusLost, now))
                }
            }),
            Box::new(|_, now| Some((Event::FocusGained, now))),
            release_at(10, 2),
        ]);
        assert_eq!(state.selection.take_copy_intent(), None);
    }
}

#[test]
fn metadata_drag_into_events_stays_inside_metadata() {
    let rig = Rig::new(100, 30);
    rig.add_project("/proj-a", 1, 0);
    rig.add_task("/proj-a", "Alpha", "running", 1);
    let mut state = rig.run_with_state(vec![
        click_text("Alpha"),
        Box::new(|rig, now| {
            let (x, y) = rig.find("Project");
            Some((
                mouse_event(MouseEventKind::Down(MouseButton::Left), x, y),
                now,
            ))
        }),
        drag_to(99, 28),
        release_at(99, 28),
    ]);
    let Some(crate::tui::selection::Effect::Copy(text)) = state.selection.take_copy_intent() else {
        panic!("expected a copy intent");
    };
    assert!(text.starts_with("Project"));
    assert!(text.contains("Session"));
    assert!(!text.contains("Events"));
}

#[test]
fn outcome_and_events_copy_as_independent_panes() {
    for (needle, expected) in [("failed safely", "failed"), ("event message", "event")] {
        let rig = Rig::new(100, 30);
        rig.add_project("/proj-a", 0, 1);
        let id = rig.add_task("/proj-a", "Alpha", "failed", 1);
        rig.0.tasks.borrow_mut()[0].outcome_message = Some("failed safely".into());
        rig.0.events.borrow_mut().insert(
            id,
            vec![ScreenEvent {
                received: rig.0.start,
                event: serde_json::json!({"kind": "agent_message_chunk", "text": "event message"}),
            }],
        );
        let mut state = rig.run_with_state(vec![
            click_text("Alpha"),
            Box::new(move |rig, now| {
                let (x, y) = rig.find(needle);
                Some((
                    mouse_event(MouseEventKind::Down(MouseButton::Left), x, y),
                    now,
                ))
            }),
            Box::new(move |rig, now| {
                let (x, y) = rig.find(needle);
                Some((
                    mouse_event(
                        MouseEventKind::Drag(MouseButton::Left),
                        x + expected.len() as u16 - 1,
                        y,
                    ),
                    now,
                ))
            }),
            Box::new(move |rig, now| {
                let (x, y) = rig.find(needle);
                Some((
                    mouse_event(
                        MouseEventKind::Up(MouseButton::Left),
                        x + expected.len() as u16 - 1,
                        y,
                    ),
                    now,
                ))
            }),
        ]);
        assert_eq!(
            state.selection.take_copy_intent(),
            Some(crate::tui::selection::Effect::Copy(expected.into()))
        );
    }
}

#[test]
fn escape_clears_selection_without_leaving_details() {
    let rig = Rig::new(100, 30);
    rig.add_project("/proj-a", 1, 0);
    rig.add_task("/proj-a", "Alpha", "running", 1);
    let mut state = rig.run_with_state(vec![
        click_text("Alpha"),
        Box::new(|rig, now| {
            let (x, y) = rig.find("Project");
            Some((
                mouse_event(MouseEventKind::Down(MouseButton::Left), x, y),
                now,
            ))
        }),
        Box::new(|rig, now| {
            let (x, y) = rig.find("Project");
            Some((
                mouse_event(MouseEventKind::Drag(MouseButton::Left), x + 6, y),
                now,
            ))
        }),
        send_key(KeyCode::Esc),
        release_at(10, 2),
        snap(),
    ]);
    assert!(rig.0.frames.borrow()[0].join("\n").contains("Task ID"));
    assert_eq!(state.selection.take_copy_intent(), None);
}

#[test]
fn new_press_on_held_selection_restores_original_cell_style() {
    let rig = Rig::new(100, 30);
    rig.add_project("/proj-a", 1, 0);
    rig.add_task("/proj-a", "Alpha", "running", 1);
    let original = Rc::new(Cell::new(ratatui::style::Color::Reset));
    let observed = original.clone();
    let expected = original.clone();
    rig.run(vec![
        click_text("Alpha"),
        Box::new(move |rig, now| {
            let (x, y) = rig.find("Project");
            observed.set(rig.0.backend.borrow().buffer()[(x, y)].bg);
            Some((
                mouse_event(MouseEventKind::Down(MouseButton::Left), x, y),
                now,
            ))
        }),
        Box::new(|rig, now| {
            let (x, y) = rig.find("Project");
            Some((
                mouse_event(MouseEventKind::Drag(MouseButton::Left), x + 6, y),
                now,
            ))
        }),
        Box::new(|rig, now| {
            let (x, y) = rig.find("Project");
            Some((
                mouse_event(MouseEventKind::Up(MouseButton::Left), x + 6, y),
                now,
            ))
        }),
        Box::new(|rig, now| {
            let (x, y) = rig.find("Project");
            Some((
                mouse_event(MouseEventKind::Down(MouseButton::Left), x, y),
                now,
            ))
        }),
        Box::new(move |rig, _| {
            let (x, y) = rig.find("Project");
            assert_eq!(rig.0.backend.borrow().buffer()[(x, y)].bg, expected.get());
            None
        }),
    ]);
}

#[test]
fn bypass_pending_clears_selection_and_preserves_footer_click() {
    let rig = Rig::new(100, 30);
    rig.0.review.set(false);
    rig.add_project("/proj-a", 1, 0);
    rig.add_task("/proj-a", "Alpha", "running", 1);
    let mut state = rig.run_with_state(vec![
        click_text("Alpha"),
        Box::new(|rig, now| {
            let (x, y) = rig.find("Project");
            Some((
                mouse_event(MouseEventKind::Down(MouseButton::Left), x, y),
                now,
            ))
        }),
        Box::new(|rig, now| {
            let (x, y) = rig.find("Project");
            Some((
                mouse_event(MouseEventKind::Drag(MouseButton::Left), x + 6, y),
                now,
            ))
        }),
        Box::new(|rig, now| {
            let (x, y) = rig.find("q / Ctrl+C quit");
            rig.set_pending();
            Some((
                mouse_event(MouseEventKind::Down(MouseButton::Left), x, y),
                now,
            ))
        }),
        snap(),
        click_text("q / Ctrl+C quit"),
        snap(),
    ]);
    assert!(
        !rig.0.frames.borrow()[0]
            .join("\n")
            .contains("Stop the bridge?")
    );
    assert!(
        rig.0.frames.borrow()[1]
            .join("\n")
            .contains("Stop the bridge?")
    );
    assert_eq!(state.selection.take_copy_intent(), None);
}

#[test]
fn copy_release_shows_terminal_notice_in_footer() {
    let rig = Rig::new(100, 30);
    rig.add_project("/proj-a", 1, 0);
    rig.add_task("/proj-a", "Alpha", "running", 1);
    let quit = Rc::new(Cell::new((0, 0)));
    let save = quit.clone();
    rig.run(vec![
        click_text("Alpha"),
        Box::new(move |rig, _| {
            save.set(rig.find("q / Ctrl+C quit"));
            None
        }),
        Box::new(|rig, now| {
            let (x, y) = rig.find("Project");
            Some((
                mouse_event(MouseEventKind::Down(MouseButton::Left), x, y),
                now,
            ))
        }),
        Box::new(|rig, now| {
            let (x, y) = rig.find("Project");
            Some((
                mouse_event(MouseEventKind::Drag(MouseButton::Left), x + 6, y),
                now,
            ))
        }),
        Box::new(|rig, now| {
            let (x, y) = rig.find("Project");
            Some((
                mouse_event(MouseEventKind::Up(MouseButton::Left), x + 6, y),
                now,
            ))
        }),
        release_at(1, 1),
        Box::new(move |_, now| {
            let (x, y) = quit.get();
            Some((
                mouse_event(MouseEventKind::Down(MouseButton::Left), x, y),
                now,
            ))
        }),
        snap(),
    ]);
    assert!(rig.0.frames.borrow()[0][29].contains("Copy sent to terminal"));
    assert_eq!(&*rig.0.output.borrow(), b"\x1b]52;c;UHJvamVjdA==\x1b\\");
}

#[test]
fn copy_is_discarded_if_permission_or_ownership_changes_after_release() {
    for permission in [true, false] {
        let rig = Rig::new(100, 30);
        rig.add_project("/proj-a", 1, 0);
        rig.add_task("/proj-a", "Alpha", "running", 1);
        rig.run(vec![
            click_text("Alpha"),
            Box::new(|rig, now| {
                let (x, y) = rig.find("Project");
                Some((
                    mouse_event(MouseEventKind::Down(MouseButton::Left), x, y),
                    now,
                ))
            }),
            Box::new(|rig, now| {
                let (x, y) = rig.find("Project");
                Some((
                    mouse_event(MouseEventKind::Drag(MouseButton::Left), x + 6, y),
                    now,
                ))
            }),
            Box::new(move |rig, now| {
                let (x, y) = rig.find("Project");
                let call = Some(rig.0.screen_calls.get() + 2);
                if permission {
                    rig.0.pending_at_screen.set(call);
                } else {
                    rig.0.leave_at_screen.set(call);
                }
                Some((
                    mouse_event(MouseEventKind::Up(MouseButton::Left), x + 6, y),
                    now,
                ))
            }),
        ]);
        assert!(rig.0.output.borrow().is_empty());
    }
}

#[test]
fn partial_copy_redraws_and_does_not_retry() {
    let rig = Rig::new(100, 30);
    rig.0.fail_copy.set(true);
    rig.add_project("/proj-a", 1, 0);
    rig.add_task("/proj-a", "Alpha", "running", 1);
    rig.run(vec![
        click_text("Alpha"),
        Box::new(|rig, now| {
            let (x, y) = rig.find("Project");
            Some((
                mouse_event(MouseEventKind::Down(MouseButton::Left), x, y),
                now,
            ))
        }),
        Box::new(|rig, now| {
            let (x, y) = rig.find("Project");
            Some((
                mouse_event(MouseEventKind::Drag(MouseButton::Left), x + 6, y),
                now,
            ))
        }),
        Box::new(|rig, now| {
            let (x, y) = rig.find("Project");
            Some((
                mouse_event(MouseEventKind::Up(MouseButton::Left), x + 6, y),
                now,
            ))
        }),
        snap(),
        release_at(1, 1),
    ]);
    assert!(rig.0.frames.borrow()[0][29].contains("Copy request failed"));
    assert!(rig.0.clears.get() > 0);
    assert_eq!(&*rig.0.output.borrow(), b"\x1b]52;\x1b\\");
    assert_eq!(rig.0.copy_writes.get(), 3);
}

#[test]
fn transient_permission_cancels_copy_before_release_and_output() {
    for during_output in [false, true] {
        let rig = Rig::new(100, 30);
        rig.add_project("/proj-a", 1, 0);
        rig.add_task("/proj-a", "Alpha", "running", 1);
        rig.run(vec![
            click_text("Alpha"),
            Box::new(|rig, now| {
                let (x, y) = rig.find("Project");
                Some((
                    mouse_event(MouseEventKind::Down(MouseButton::Left), x, y),
                    now,
                ))
            }),
            Box::new(|rig, now| {
                let (x, y) = rig.find("Project");
                Some((
                    mouse_event(MouseEventKind::Drag(MouseButton::Left), x + 6, y),
                    now,
                ))
            }),
            Box::new(move |rig, now| {
                let (x, y) = rig.find("Project");
                if during_output {
                    rig.0
                        .generation_at_screen
                        .set(Some(rig.0.screen_calls.get() + 2));
                } else {
                    rig.0.generation.set(rig.0.generation.get() + 2);
                }
                Some((
                    mouse_event(MouseEventKind::Up(MouseButton::Left), x + 6, y),
                    now,
                ))
            }),
        ]);
        assert!(rig.0.output.borrow().is_empty());
    }
}

#[test]
fn transient_permission_rejects_queued_press_and_accepts_fresh_frame_press() {
    for scenario in 0..3 {
        let rig = Rig::new(100, 30);
        rig.add_project("/proj-a", 1, 0);
        rig.add_task("/proj-a", "Alpha", "running", 1);
        let stamp = Rc::new(Cell::new(rig.0.start));
        let recorded = stamp.clone();
        let queued = stamp.clone();
        rig.run(vec![
            click_text("Alpha"),
            Box::new(move |rig, now| {
                recorded.set(now - Duration::from_millis(1));
                if scenario != 0 {
                    rig.0.generation.set(rig.0.generation.get() + 2);
                }
                None
            }),
            Box::new(move |rig, now| {
                let (x, y) = rig.find("Project");
                if scenario == 0 {
                    rig.0.generation.set(rig.0.generation.get() + 2);
                }
                let read_at = if scenario != 2 { queued.get() } else { now };
                Some((
                    mouse_event(MouseEventKind::Down(MouseButton::Left), x, y),
                    read_at,
                ))
            }),
            Box::new(|rig, now| {
                let (x, y) = rig.find("Project");
                Some((
                    mouse_event(MouseEventKind::Drag(MouseButton::Left), x + 6, y),
                    now,
                ))
            }),
            Box::new(|rig, now| {
                let (x, y) = rig.find("Project");
                Some((
                    mouse_event(MouseEventKind::Up(MouseButton::Left), x + 6, y),
                    now,
                ))
            }),
        ]);
        if scenario == 2 {
            assert_eq!(&*rig.0.output.borrow(), b"\x1b]52;c;UHJvamVjdA==\x1b\\");
        } else {
            assert!(rig.0.output.borrow().is_empty(), "scenario {scenario}");
        }
    }
}
