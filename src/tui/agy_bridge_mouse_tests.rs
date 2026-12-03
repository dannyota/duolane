use super::*;
use crate::agy::ScreenEvent;
use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};

#[path = "agy_bridge_mouse_rig.rs"]
mod rig;
use rig::{
    Op, Rig, click_at, click_text, drag_to, grab_live_border, mouse_event, mouse_op, release_at,
    resize_to, send_key, snap,
};

#[test]
fn mouse_events_do_not_change_or_decide_permission() {
    let state = Shared::new();
    let id = state.0.head.get();
    let mut steps = vec![Step::Capture, Step::PartialCode, Step::Capture];
    for kind in [
        MouseEventKind::Down(MouseButton::Left),
        MouseEventKind::Drag(MouseButton::Left),
        MouseEventKind::Up(MouseButton::Left),
        MouseEventKind::ScrollUp,
        MouseEventKind::ScrollDown,
    ] {
        for (column, row) in [(0, 0), (50, 15), (99, 29)] {
            steps.push(Step::Mouse(MouseEvent {
                kind,
                column,
                row,
                modifiers: KeyModifiers::NONE,
            }));
        }
    }
    steps.push(Step::Mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: 10,
        row: 10,
        modifiers: KeyModifiers::ALT | KeyModifiers::CONTROL,
    }));
    steps.extend([Step::Capture, Step::FinishCode]);
    assert_eq!(run(&state, steps), vec![(id, true, Some(1))]);
    let captures = state.0.captures.borrow();
    assert_eq!(captures[0].0, captures[1].0);
    assert_eq!(captures[1].0, captures[2].0);
    assert_eq!(captures[1].1, captures[2].1);
    assert_eq!(captures[1].1.len(), 2);
}

#[test]
fn mouse_never_answers_prompt_or_enters_permission_handling() {
    let rig = Rig::new(100, 30);
    rig.add_project("/proj-a", 1, 0);
    rig.add_task("/proj-a", "Alpha", "running", 1);
    rig.run(vec![
        click_text("q / Ctrl+C quit"),
        snap(),
        click_at(5, 29),
        snap(),
        Box::new(|rig, now| {
            let (x, y) = rig.find("Alpha");
            rig.set_pending();
            Some((
                mouse_event(MouseEventKind::Down(MouseButton::Left), x, y),
                now,
            ))
        }),
        snap(),
        click_at(50, 29),
    ]);
    assert!(rig.0.decisions.borrow().is_empty());
    let frames = rig.0.frames.borrow();
    assert!(frames[0][29].contains("Stop the bridge? y/N"));
    assert!(frames[1][29].contains("Stop the bridge? y/N"));
    assert!(frames[2].join("\n").contains("Permission request 1 of 1"));
    assert!(!frames[2].join("\n").contains("Task ID"));
}

#[test]
fn mouse_requires_fresh_no_pending_matching_layer_and_size() {
    let rig = Rig::new(100, 30);
    rig.add_project("/proj-a", 1, 0);
    rig.add_task("/proj-a", "Alpha", "running", 1);
    let alpha_pos = Rc::new(Cell::new((0u16, 0u16)));
    let dialog_time = Rc::new(Cell::new(rig.0.start));
    let alpha_save = alpha_pos.clone();
    let alpha_pending = alpha_pos.clone();
    let alpha_layer = alpha_pos.clone();
    let dialog_save = dialog_time.clone();
    let dialog_alpha = dialog_time.clone();
    let dialog_quit = dialog_time.clone();
    rig.run(vec![
        Box::new(move |rig, now| {
            let pos = rig.find("Alpha");
            alpha_save.set(pos);
            rig.0.size_error.set(true);
            Some((
                mouse_event(MouseEventKind::Down(MouseButton::Left), pos.0, pos.1),
                now,
            ))
        }),
        snap(),
        Box::new(move |rig, now| {
            let pos = alpha_pending.get();
            rig.set_pending();
            Some((
                mouse_event(MouseEventKind::Down(MouseButton::Left), pos.0, pos.1),
                now,
            ))
        }),
        Box::new(move |rig, now| {
            rig.0.frames.borrow_mut().push(rig.rows());
            dialog_save.set(now);
            None
        }),
        Box::new(move |rig, now| {
            let pos = alpha_layer.get();
            *rig.0.pending.borrow_mut() = None;
            Some((
                mouse_event(MouseEventKind::Down(MouseButton::Left), pos.0, pos.1),
                now,
            ))
        }),
        snap(),
        Box::new(move |rig, _| {
            let (x, y) = rig.find("Alpha");
            Some((
                mouse_event(MouseEventKind::Down(MouseButton::Left), x, y),
                dialog_alpha.get(),
            ))
        }),
        Box::new(move |rig, _| {
            let (x, y) = rig.find("q / Ctrl+C quit");
            Some((
                mouse_event(MouseEventKind::Down(MouseButton::Left), x, y),
                dialog_quit.get(),
            ))
        }),
        snap(),
        click_text("Alpha"),
        snap(),
    ]);
    let frames = rig.0.frames.borrow();
    assert!(!frames[0].join("\n").contains("Task ID"));
    assert!(frames[1].join("\n").contains("Permission request 1 of 1"));
    assert!(!frames[1].join("\n").contains("Task ID"));
    assert!(!frames[2].join("\n").contains("Task ID"));
    assert!(!frames[3].join("\n").contains("Task ID"));
    assert!(!frames[3][29].contains("Stop the bridge? y/N"));
    assert!(frames[4].join("\n").contains("Task ID"));
    assert!(rig.0.decisions.borrow().is_empty());
}

#[test]
fn footer_escape_click_with_arriving_permission_never_rejects_or_acts() {
    let rig = Rig::new(100, 30);
    rig.add_project("/proj-a", 1, 0);
    rig.add_task("/proj-a", "Alpha", "running", 1);
    rig.run(vec![
        click_text("/proj-a"),
        Box::new(|rig, now| {
            let (x, y) = rig.find("Esc clear");
            rig.set_pending();
            Some((
                mouse_event(MouseEventKind::Down(MouseButton::Left), x, y),
                now,
            ))
        }),
        snap(),
        Box::new(|rig, _| {
            *rig.0.pending.borrow_mut() = None;
            None
        }),
        snap(),
        click_text("Alpha"),
        Box::new(|rig, now| {
            let (x, y) = rig.find("Esc back");
            rig.set_pending();
            Some((
                mouse_event(MouseEventKind::Down(MouseButton::Left), x, y),
                now,
            ))
        }),
        snap(),
        Box::new(|rig, _| {
            *rig.0.pending.borrow_mut() = None;
            None
        }),
        snap(),
    ]);
    assert!(rig.0.decisions.borrow().is_empty());
    let frames = rig.0.frames.borrow();
    assert!(frames[0].join("\n").contains("Permission request 1 of 1"));
    assert!(frames[1].join("\n").contains("Tasks · /proj-a"));
    assert!(frames[2].join("\n").contains("Permission request 1 of 1"));
    assert!(frames[3].join("\n").contains("Task ID"));
}

#[test]
fn blocked_layers_and_tiny_screen_only_end_active_drag() {
    let rig = Rig::new(100, 30);
    rig.add_project("/proj-a", 1, 0);
    rig.add_task("/proj-a", "Alpha", "running", 1);
    rig.run(vec![
        grab_live_border(),
        send_key(KeyCode::Char('?')),
        drag_to(10, 15),
        send_key(KeyCode::Esc),
        drag_to(10, 15),
        snap(),
        grab_live_border(),
        Box::new(|rig, now| {
            rig.0.size.set((59, 15));
            Some((
                mouse_event(MouseEventKind::Drag(MouseButton::Left), 10, 10),
                now,
            ))
        }),
        resize_to(100, 30),
        drag_to(10, 15),
        snap(),
    ]);
    assert_eq!(rig.drawer_height(), Some(7));
    let frames = rig.0.frames.borrow();
    assert_eq!(
        frames[0].iter().position(|r| r.contains(" Live ")),
        Some(22)
    );
    assert_eq!(
        frames[1].iter().position(|r| r.contains(" Live ")),
        Some(22)
    );
}

#[test]
fn layer_change_and_hiding_drawer_drop_targets_and_end_drag() {
    let rig = Rig::new(100, 30);
    rig.add_project("/proj-a", 1, 0);
    rig.add_task("/proj-a", "Alpha", "running", 1);
    rig.run(vec![
        grab_live_border(),
        send_key(KeyCode::Char('l')),
        send_key(KeyCode::Char('l')),
        drag_to(10, 14),
        snap(),
        click_text("Alpha"),
        click_at(10, 3),
        snap(),
    ]);
    assert_eq!(rig.drawer_height(), None);
    let frames = rig.0.frames.borrow();
    assert_eq!(
        frames[0].iter().position(|r| r.contains(" Live ")),
        Some(22)
    );
    assert!(frames[1].join("\n").contains("Task ID"));
}

#[test]
fn footer_cancel_and_quit_clicks_check_fresh_running_tasks() {
    let rig = Rig::new(100, 30);
    rig.add_project("/proj-a", 0, 1);
    rig.add_task("/proj-a", "DoneTask", "completed", 1);
    rig.run(vec![
        Box::new(|rig, now| {
            let (x, y) = rig.find("c cancel");
            rig.0.tasks.borrow_mut()[0].status = "running".into();
            rig.0.tasks.borrow_mut()[0].ended = None;
            Some((
                mouse_event(MouseEventKind::Down(MouseButton::Left), x, y),
                now,
            ))
        }),
        snap(),
        send_key(KeyCode::Esc),
        click_text("q / Ctrl+C quit"),
        snap(),
        send_key(KeyCode::Esc),
        Box::new(|rig, now| {
            let (x, y) = rig.find("q / Ctrl+C quit");
            rig.0.tasks.borrow_mut().clear();
            Some((
                mouse_event(MouseEventKind::Down(MouseButton::Left), x, y),
                now,
            ))
        }),
        snap(),
    ]);
    let frames = rig.0.frames.borrow();
    assert_eq!(frames.len(), 2);
    assert!(frames[0][29].contains("Cancel DoneTask"));
    assert!(frames[1][29].contains("1 tasks running. Stop the bridge? y/N"));
}

#[test]
fn row_click_uses_drawn_id_and_path_not_index() {
    let rig = Rig::new(100, 30);
    rig.add_project("/proj-a", 1, 0);
    rig.add_project("/proj-b", 0, 1);
    let id_a = rig.add_task("/proj-a", "FirstTask", "running", 2);
    rig.add_task("/proj-b", "SecondTask", "running", 1);
    rig.run(vec![
        Box::new(move |rig, now| {
            let (x, y) = rig.find("FirstTask");
            rig.0.tasks.borrow_mut().retain(|t| t.id != id_a);
            Some((
                mouse_event(MouseEventKind::Down(MouseButton::Left), x, y),
                now,
            ))
        }),
        snap(),
        click_text("Esc back"),
        Box::new(|rig, now| {
            let (x, y) = rig.find("/proj-b");
            rig.0.projects.borrow_mut()[1].running = 5;
            Some((
                mouse_event(MouseEventKind::Down(MouseButton::Left), x, y),
                now,
            ))
        }),
        snap(),
    ]);
    let frames = rig.0.frames.borrow();
    assert!(frames[0].join("\n").contains("no longer retained"));
    assert!(frames[1].join("\n").contains("Tasks · /proj-b"));
}

#[test]
fn tasks_row_click_selects_focuses_and_opens_details() {
    let rig = Rig::new(100, 30);
    rig.add_project("/proj-a", 2, 0);
    rig.add_task("/proj-a", "Alpha", "running", 2);
    let id_b = rig.add_task("/proj-a", "Beta", "running", 1);
    rig.run(vec![
        Box::new(|rig, now| {
            let (x, y) = rig.find("Beta");
            Some((
                mouse_event(MouseEventKind::Down(MouseButton::Right), x, y),
                now,
            ))
        }),
        click_text("Status"),
        Box::new(|rig, now| {
            let y = rig.find_row("Tasks");
            Some((
                mouse_event(MouseEventKind::Down(MouseButton::Left), 0, y),
                now,
            ))
        }),
        snap(),
        click_text("Beta"),
        snap(),
    ]);
    let frames = rig.0.frames.borrow();
    assert!(!frames[0].join("\n").contains("Task ID"));
    assert!(frames[1].join("\n").contains(&format!("Task ID  {id_b}")));
}

#[test]
fn projects_row_click_selects_filters_and_focuses_tasks() {
    let rig = Rig::new(100, 30);
    rig.add_project("/proj-a", 1, 0);
    rig.add_project("/proj-b", 0, 1);
    rig.add_task("/proj-a", "Alpha", "running", 2);
    rig.add_task("/proj-b", "Beta", "completed", 1);
    rig.run(vec![
        click_text("/proj-b"),
        snap(),
        click_text("Esc clear"),
        resize_to(80, 24),
        click_text("Projects 2"),
        snap(),
    ]);
    let frames = rig.0.frames.borrow();
    assert!(frames[0].join("\n").contains("Tasks · /proj-b"));
    assert!(!frames[0].join("\n").contains("Alpha"));
    assert!(!frames[1].join("\n").contains("Tasks · "));
}

#[test]
fn footer_clicks_act_per_view_including_filter_escape() {
    let rig = Rig::new(100, 30);
    rig.add_project("/proj-a", 1, 0);
    let id = rig.add_task("/proj-a", "Alpha", "completed", 1);
    rig.0.events.borrow_mut().insert(
        id,
        (0..40)
            .map(|n| ScreenEvent {
                received: rig.0.start,
                event: serde_json::json!({"cursor": n, "kind": "agent_message_chunk", "text": format!("msg {n} {}", "w".repeat(120))}),
            })
            .collect(),
    );
    rig.run(vec![
        click_text("Enter details"),
        click_text("↑↓ move"),
        snap(),
        click_text("Tab focus"),
        snap(),
        click_text("p project"),
        snap(),
        click_text("Esc clear"),
        snap(),
        click_text("l live"),
        snap(),
        click_text("? help"),
        snap(),
        send_key(KeyCode::Esc),
        resize_to(60, 16),
        click_text("p proj"),
        snap(),
        click_text("Esc clear"),
        click_text("Alpha"),
        mouse_op(MouseEventKind::ScrollUp, 10, 5),
        click_text("f follow"),
        click_text("w wrap"),
        snap(),
        click_text("Esc back"),
        click_text("q quit"),
        snap(),
    ]);
    let frames = rig.0.frames.borrow();
    assert_eq!(frames.len(), 8);
    assert!(!frames[0].join("\n").contains("Task ID"));
    assert!(frames[1][29].contains("Enter filter"));
    assert!(frames[2].join("\n").contains("Tasks · /proj-a"));
    assert!(frames[2][29].contains("Esc clear"));
    assert!(!frames[3].join("\n").contains("Tasks · /proj-a"));
    assert!(!frames[4].join("\n").contains(" Live "));
    assert!(frames[5].join("\n").contains(" Keys "));
    assert!(frames[6].join("\n").contains("Tasks · /proj-a"));
    assert!(frames[7].join("\n").contains("FOLLOWING"));
}

#[test]
fn wheel_in_details_scrolls_three_lines_and_ignores_horizontal() {
    let rig = Rig::new(100, 30);
    rig.add_project("/proj-a", 1, 0);
    let id = rig.add_task("/proj-a", "Alpha", "running", 1);
    rig.0.events.borrow_mut().insert(
        id,
        (0..40)
            .map(|n| ScreenEvent {
                received: rig.0.start,
                event: serde_json::json!({"cursor": n, "kind": "agent_message_chunk", "text": format!("line {n:02}")}),
            })
            .collect(),
    );
    rig.run(vec![
        click_text("Alpha"),
        mouse_op(MouseEventKind::ScrollLeft, 20, 5),
        mouse_op(MouseEventKind::ScrollRight, 20, 5),
        snap(),
        mouse_op(MouseEventKind::ScrollUp, 20, 5),
        snap(),
        mouse_op(MouseEventKind::ScrollDown, 20, 5),
        snap(),
    ]);
    let frames = rig.0.frames.borrow();
    assert!(frames[0].join("\n").contains("FOLLOWING"));
    assert!(frames[1].join("\n").contains("PAUSED · "));
    assert!(frames[1].join("\n").contains("line 36"));
    assert!(!frames[1].join("\n").contains("line 39"));
    assert!(frames[2].join("\n").contains("FOLLOWING"));
}

#[test]
fn wheel_on_dashboard_moves_panel_selection_and_focus() {
    let rig = Rig::new(100, 30);
    rig.add_project("/proj-a", 1, 0);
    rig.add_project("/proj-b", 0, 1);
    rig.add_task("/proj-a", "Alpha", "running", 2);
    rig.add_task("/proj-b", "Beta", "completed", 1);
    rig.run(vec![
        Box::new(|rig, now| {
            let (x, y) = rig.find("/proj-a");
            Some((mouse_event(MouseEventKind::ScrollDown, x, y), now))
        }),
        snap(),
        Box::new(|rig, now| {
            let y = rig.find_row(" Live ") + 1;
            Some((mouse_event(MouseEventKind::ScrollUp, 10, y), now))
        }),
        Box::new(|rig, now| {
            let (x, y) = rig.find("Alpha");
            Some((mouse_event(MouseEventKind::ScrollRight, x, y), now))
        }),
        snap(),
        Box::new(|rig, now| {
            let (x, y) = rig.find("Alpha");
            Some((mouse_event(MouseEventKind::ScrollDown, x, y), now))
        }),
        snap(),
    ]);
    let frames = rig.0.frames.borrow();
    assert!(frames[0][29].contains("Enter filter"));
    assert!(frames[1][29].contains("Enter filter"));
    assert!(frames[2][29].contains("Enter details"));
    assert!(
        frames[2]
            .iter()
            .any(|r| r.contains("▸") && r.contains("Beta"))
    );
}

#[test]
fn drawer_drag_resizes_within_bounds_and_persists_across_toggle_and_resize() {
    let rig = Rig::new(100, 36);
    rig.add_project("/proj-a", 1, 0);
    rig.add_task("/proj-a", "Alpha", "running", 1);
    let heights = Rc::new(RefCell::new(Vec::new()));
    let record = |h: &Rc<RefCell<Vec<Option<u16>>>>| -> Op {
        let h = h.clone();
        Box::new(move |rig, _| {
            h.borrow_mut().push(rig.drawer_height());
            None
        })
    };
    rig.run(vec![
        record(&heights),
        Box::new(|rig, now| {
            let y = rig.find_row(" Live ");
            Some((
                mouse_event(MouseEventKind::Down(MouseButton::Right), 10, y),
                now,
            ))
        }),
        mouse_op(MouseEventKind::Drag(MouseButton::Right), 10, 12),
        record(&heights),
        grab_live_border(),
        drag_to(10, 0),
        record(&heights),
        drag_to(10, 35),
        record(&heights),
        drag_to(10, 13),
        release_at(10, 13),
        record(&heights),
        send_key(KeyCode::Char('l')),
        send_key(KeyCode::Char('l')),
        record(&heights),
        resize_to(100, 30),
        record(&heights),
        resize_to(99, 30),
        record(&heights),
        resize_to(100, 36),
        record(&heights),
    ]);
    assert_eq!(
        *heights.borrow(),
        vec![
            Some(7),
            Some(7),
            Some(26),
            Some(3),
            Some(22),
            Some(22),
            Some(20),
            None,
            Some(22),
        ]
    );
}

#[test]
fn stale_click_after_resize_is_ignored() {
    let rig = Rig::new(100, 30);
    rig.add_project("/proj-a", 1, 0);
    rig.add_task("/proj-a", "Alpha", "running", 1);
    let before_resize = Rc::new(Cell::new(rig.0.start));
    let save_before = before_resize.clone();
    let stale_alpha = before_resize.clone();
    let stale_quit = before_resize.clone();
    rig.run(vec![
        Box::new(move |_, now| {
            save_before.set(now);
            None
        }),
        Box::new(|rig, now| {
            let (x, y) = rig.find("Alpha");
            rig.0.size.set((110, 30));
            Some((
                mouse_event(MouseEventKind::Down(MouseButton::Left), x, y),
                now,
            ))
        }),
        snap(),
        Box::new(move |rig, _| {
            let (x, y) = rig.find("Alpha");
            Some((
                mouse_event(MouseEventKind::Down(MouseButton::Left), x, y),
                stale_alpha.get(),
            ))
        }),
        Box::new(move |rig, _| {
            let (x, y) = rig.find("q / Ctrl+C quit");
            Some((
                mouse_event(MouseEventKind::Down(MouseButton::Left), x, y),
                stale_quit.get(),
            ))
        }),
        snap(),
        click_text("Alpha"),
        snap(),
    ]);
    let frames = rig.0.frames.borrow();
    assert!(!frames[0].join("\n").contains("Task ID"));
    assert!(!frames[1].join("\n").contains("Task ID"));
    assert!(!frames[1][29].contains("Stop the bridge? y/N"));
    assert!(frames[2].join("\n").contains("Task ID"));
}

#[test]
fn bypass_mode_clicks_work_even_with_pending_entry() {
    let rig = Rig::new(100, 30);
    rig.0.review.set(false);
    rig.add_project("/proj-a", 1, 0);
    let id = rig.add_task("/proj-a", "Alpha", "running", 1);
    rig.run(vec![
        click_text("Alpha"),
        snap(),
        click_text("Esc back"),
        Box::new(|rig, now| {
            let (x, y) = rig.find("Alpha");
            rig.set_pending();
            Some((
                mouse_event(MouseEventKind::Down(MouseButton::Left), x, y),
                now,
            ))
        }),
        snap(),
    ]);
    let frames = rig.0.frames.borrow();
    assert!(frames[0].join("\n").contains(&format!("Task ID  {id}")));
    assert!(frames[1].join("\n").contains(&format!("Task ID  {id}")));
}

#[test]
fn click_read_before_view_first_shown_is_ignored() {
    let rig = Rig::new(100, 30);
    rig.add_project("/proj-a", 1, 0);
    rig.add_task("/proj-a", "Alpha", "running", 1);
    rig.run(vec![
        send_key(KeyCode::Char('?')),
        send_key(KeyCode::Esc),
        Box::new(|rig, _| {
            let (x, y) = rig.find("Alpha");
            Some((
                mouse_event(MouseEventKind::Down(MouseButton::Left), x, y),
                rig.0.start,
            ))
        }),
        snap(),
        click_text("Alpha"),
        snap(),
    ]);
    let frames = rig.0.frames.borrow();
    assert!(!frames[0].join("\n").contains("Task ID"));
    assert!(frames[1].join("\n").contains("Task ID"));
}

#[test]
fn pointer_motion_alone_never_redraws_or_snapshots() {
    let rig = Rig::new(100, 30);
    rig.add_project("/proj-a", 1, 0);
    rig.add_task("/proj-a", "Alpha", "running", 1);
    let counts = Rc::new(RefCell::new((0usize, 0usize, 0usize)));
    let capture = counts.clone();
    rig.run(vec![
        Box::new(move |rig, now| {
            *capture.borrow_mut() = (
                rig.0.draws.get(),
                rig.0.screen_calls.get(),
                rig.0.activity_calls.get(),
            );
            Some((mouse_event(MouseEventKind::Moved, 10, 10), now))
        }),
        mouse_op(MouseEventKind::Moved, 20, 15),
        mouse_op(MouseEventKind::Moved, 30, 20),
    ]);
    assert_eq!(
        (
            rig.0.draws.get(),
            rig.0.screen_calls.get(),
            rig.0.activity_calls.get()
        ),
        *counts.borrow()
    );
    assert!(!rig.text().is_empty());
}
