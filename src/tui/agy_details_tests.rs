use super::*;
use crate::agy::{ScreenEvent, ScreenEvents, ScreenTask};
use std::time::{Instant, SystemTime};

#[test]
fn renders_task_events_and_outcome_safely() {
    let now = Instant::now();
    let id = Uuid::new_v4();
    let screen = Screen {
        started: now,
        started_wall: SystemTime::now(),
        processes_in_use: 0,
        process_limit: 50,
        projects: vec![],
        tasks: vec![ScreenTask {
            id,
            project: "/project".into(),
            session_id: "12345678".into(),
            title: Some("safe\u{202e}".into()),
            model: None,
            status: "failed".into(),
            outcome_message: Some("failed safely".into()),
            started: now,
            ended: Some(now),
            last_event: None,
        }],
        selected_events: Some(ScreenEvents {
            task_id: id,
            dropped_older: true,
            events: vec![ScreenEvent {
                received: now,
                event: serde_json::json!({"kind":"agent_message_chunk", "text":"hello\u{1b}[31m world"}),
            }],
        }),
        pending_count: 0,
        pending_generation: 0,
        pending: None,
    };
    let mut state = Details::new(id);
    let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(120, 40)).unwrap();
    terminal
        .draw(|frame| render(frame, &screen, &mut state, None))
        .unwrap();
    let buffer = terminal.backend().buffer();
    let text: String = (0..40)
        .flat_map(|y| (0..120).map(move |x| buffer[(x, y)].symbol()))
        .collect();
    assert!(text.contains("failed safely"));
    assert!(text.contains("older events"));
    assert!(text.contains("hello world"));
    assert!(!text.contains('\u{202e}'));
    assert!(!text.contains('\u{1b}'));
}

#[test]
fn update_with_dropped_start_renders_on_its_own_line() {
    let now = Instant::now();
    let id = Uuid::new_v4();
    let screen = Screen {
        started: now,
        started_wall: SystemTime::now(),
        processes_in_use: 0,
        process_limit: 50,
        projects: vec![],
        tasks: vec![ScreenTask {
            id,
            project: "/project".into(),
            session_id: "session".into(),
            title: None,
            model: None,
            status: "running".into(),
            outcome_message: None,
            started: now,
            ended: None,
            last_event: None,
        }],
        selected_events: Some(ScreenEvents {
            task_id: id,
            dropped_older: true,
            events: vec![
                ScreenEvent {
                    received: now,
                    event: serde_json::json!({"kind":"tool_call", "tool_call_id":"other", "title":"Other", "status":"running"}),
                },
                ScreenEvent {
                    received: now,
                    event: serde_json::json!({"kind":"tool_call_update", "tool_call_id":"missing", "title":"Orphan", "status":"completed"}),
                },
            ],
        }),
        pending_count: 0,
        pending_generation: 0,
        pending: None,
    };
    let mut state = Details::new(id);
    let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(120, 40)).unwrap();
    terminal
        .draw(|frame| render(frame, &screen, &mut state, None))
        .unwrap();
    let buffer = terminal.backend().buffer();
    let rows: Vec<String> = (0..40)
        .map(|y| (0..120).map(|x| buffer[(x, y)].symbol()).collect())
        .collect();
    let dropped = rows
        .iter()
        .position(|line| line.contains("older events were dropped"))
        .unwrap();
    let other = rows.iter().position(|line| line.contains("Other")).unwrap();
    let orphan = rows
        .iter()
        .position(|line| line.contains("Orphan") && line.contains("completed"))
        .unwrap();
    assert!(dropped < other && other < orphan);
}

fn test_screen(events: Vec<ScreenEvent>, status: &str) -> Screen {
    let now = Instant::now();
    let id = Uuid::new_v4();
    Screen {
        started: now,
        started_wall: SystemTime::now(),
        processes_in_use: 0,
        process_limit: 50,
        projects: vec![],
        tasks: vec![ScreenTask {
            id,
            project: "/project".into(),
            session_id: "session".into(),
            title: None,
            model: None,
            status: status.into(),
            outcome_message: None,
            started: now,
            ended: None,
            last_event: None,
        }],
        selected_events: Some(ScreenEvents {
            task_id: id,
            events,
            dropped_older: false,
        }),
        pending_count: 0,
        pending_generation: 0,
        pending: None,
    }
}
fn rendered(terminal: &Terminal<ratatui::backend::TestBackend>) -> Vec<String> {
    let b = terminal.backend().buffer();
    (0..b.area.height)
        .map(|y| (0..b.area.width).map(|x| b[(x, y)].symbol()).collect())
        .collect()
}
#[test]
fn completion_moves_to_newest_with_visible_status() {
    let now = Instant::now();
    let mut events = vec![ScreenEvent {
        received: now,
        event: serde_json::json!({"cursor":0,"kind":"tool_call","tool_call_id":"a","title":"x".repeat(200),"status":"running"}),
    }];
    events.extend((1..60).map(|n| ScreenEvent { received: now, event: serde_json::json!({"cursor":n,"kind":"agent_message_chunk","text":format!("event {n}")}) }));
    let mut screen = test_screen(events, "running");
    let mut state = Details::new(screen.tasks[0].id);
    let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(120, 40)).unwrap();
    terminal
        .draw(|f| render(f, &screen, &mut state, None))
        .unwrap();
    screen.selected_events.as_mut().unwrap().events.push(ScreenEvent { received: now, event: serde_json::json!({"cursor":60,"kind":"tool_call_update","tool_call_id":"a","status":"completed"}) });
    terminal
        .draw(|f| render(f, &screen, &mut state, None))
        .unwrap();
    assert!(
        rendered(&terminal)
            .iter()
            .any(|row| row.contains("completed"))
    );
}
#[test]
fn paused_position_tracks_cursor_after_older_events_drop() {
    let now = Instant::now();
    let events = (0..80).map(|n| ScreenEvent { received: now, event: serde_json::json!({"cursor":n,"kind":"agent_message_chunk","text":format!("event {n:03}")}) }).collect();
    let mut screen = test_screen(events, "running");
    let mut state = Details::new(screen.tasks[0].id);
    let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(120, 40)).unwrap();
    terminal
        .draw(|f| render(f, &screen, &mut state, None))
        .unwrap();
    for _ in 0..10 {
        state.key(KeyCode::Up);
    }
    terminal
        .draw(|f| render(f, &screen, &mut state, None))
        .unwrap();
    let before = rendered(&terminal)
        .into_iter()
        .find(|r| r.contains("event "))
        .unwrap();
    let events = screen.selected_events.as_mut().unwrap();
    events.events.drain(..5);
    events.dropped_older = true;
    terminal
        .draw(|f| render(f, &screen, &mut state, None))
        .unwrap();
    let after = rendered(&terminal)
        .into_iter()
        .find(|r| r.contains("event "))
        .unwrap();
    assert_eq!(before, after);
}
#[test]
fn outcome_wraps_at_sixty_columns() {
    let mut screen = test_screen(vec![], "failed");
    screen.tasks[0].outcome_message =
        Some("agy process cleanup could not be confirmed; restart the service".into());
    let mut state = Details::new(screen.tasks[0].id);
    let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(60, 40)).unwrap();
    terminal
        .draw(|f| render(f, &screen, &mut state, None))
        .unwrap();
    let text: String = rendered(&terminal)
        .join("")
        .chars()
        .filter(|ch| ch.is_alphanumeric())
        .collect();
    assert!(text.contains("restarttheservice"));
}

#[test]
fn orphan_updates_keep_individual_times_and_titles() {
    let start = Instant::now();
    let mut screen = test_screen(
        vec![
            ScreenEvent {
                received: start + std::time::Duration::from_secs(2),
                event: serde_json::json!({"kind":"tool_call_update","tool_call_id":"a","title":"Progress","status":"running"}),
            },
            ScreenEvent {
                received: start + std::time::Duration::from_secs(4),
                event: serde_json::json!({"kind":"tool_call_update","tool_call_id":"a","status":"completed"}),
            },
        ],
        "running",
    );
    screen.started = start;
    screen.started_wall = SystemTime::UNIX_EPOCH;
    screen.selected_events.as_mut().unwrap().dropped_older = true;
    let lines = event_lines(&screen, &Details::new(screen.tasks[0].id), 116);
    assert_eq!(lines.len(), 3);
    assert!(
        lines[1]
            .2
            .contains("00:00:02 UTC tool · running · Progress")
    );
    assert!(lines[2].2.contains("00:00:04 UTC tool · completed · a"));
}

#[test]
fn nonterminal_update_stays_separate_from_start_and_completion() {
    let start = Instant::now();
    let mut screen = test_screen(
        vec![
            ScreenEvent {
                received: start,
                event: serde_json::json!({"kind":"tool_call","tool_call_id":"a","title":"Initial","status":"running"}),
            },
            ScreenEvent {
                received: start + std::time::Duration::from_secs(2),
                event: serde_json::json!({"kind":"tool_call_update","tool_call_id":"a","title":"Progress","status":"running"}),
            },
            ScreenEvent {
                received: start + std::time::Duration::from_secs(4),
                event: serde_json::json!({"kind":"tool_call_update","tool_call_id":"a","title":"Final","status":"completed"}),
            },
        ],
        "running",
    );
    screen.started = start;
    screen.started_wall = SystemTime::UNIX_EPOCH;
    let lines = event_lines(&screen, &Details::new(screen.tasks[0].id), 116);
    assert_eq!(lines.len(), 2);
    assert!(
        lines[0]
            .2
            .contains("00:00:02 UTC tool · running · Progress")
    );
    assert!(
        lines[1]
            .2
            .contains("00:00:00 UTC → 00:00:04 UTC tool · completed · Initial")
    );
}

#[test]
fn completion_merges_with_start_and_uses_completion_title_if_needed() {
    let start = Instant::now();
    let mut screen = test_screen(
        vec![
            ScreenEvent {
                received: start,
                event: serde_json::json!({"kind":"tool_call","tool_call_id":"a","status":"running"}),
            },
            ScreenEvent {
                received: start + std::time::Duration::from_secs(4),
                event: serde_json::json!({"kind":"tool_call_update","tool_call_id":"a","title":"Final","status":"failed"}),
            },
        ],
        "running",
    );
    screen.started = start;
    screen.started_wall = SystemTime::UNIX_EPOCH;
    let lines = event_lines(&screen, &Details::new(screen.tasks[0].id), 116);
    assert_eq!(lines.len(), 1);
    assert!(
        lines[0]
            .2
            .contains("00:00:00 UTC → 00:00:04 UTC tool · failed · Final")
    );
}

#[test]
fn paused_anchor_survives_hidden_events_on_resize() {
    let now = Instant::now();
    let events = (0..80).map(|n| ScreenEvent { received: now, event: serde_json::json!({"cursor":n,"kind":"agent_message_chunk","text":format!("event {n:03}")}) }).collect();
    let mut screen = test_screen(events, "running");
    let mut state = Details::new(screen.tasks[0].id);
    let mut large = Terminal::new(ratatui::backend::TestBackend::new(120, 40)).unwrap();
    large
        .draw(|f| render(f, &screen, &mut state, None))
        .unwrap();
    for _ in 0..10 {
        state.key(KeyCode::Up);
    }
    large
        .draw(|f| render(f, &screen, &mut state, None))
        .unwrap();
    let before = rendered(&large)
        .into_iter()
        .find(|r| r.contains("event "))
        .unwrap();
    let retained = screen.selected_events.take();
    let mut small = Terminal::new(ratatui::backend::TestBackend::new(120, 8)).unwrap();
    small
        .draw(|f| render(f, &screen, &mut state, None))
        .unwrap();
    screen.selected_events = retained;
    large
        .draw(|f| render(f, &screen, &mut state, None))
        .unwrap();
    let after = rendered(&large)
        .into_iter()
        .find(|r| r.contains("event "))
        .unwrap();
    assert_eq!(before, after);
}

#[test]
fn tool_title_with_agent_marker_does_not_wrap() {
    let now = Instant::now();
    let screen = test_screen(
        vec![ScreenEvent {
            received: now,
            event: serde_json::json!({"cursor":0,"kind":"tool_call","tool_call_id":"a","title":format!("tool agent · {}", "x".repeat(200)),"status":"running"}),
        }],
        "running",
    );
    let state = Details::new(screen.tasks[0].id);
    let lines = event_lines(&screen, &state, 60);
    assert_eq!(lines.len(), 1);
    assert!(lines[0].2.ends_with('…'));
}

#[test]
fn follows_scrolls_wraps_and_merges_tool_updates() {
    let now = Instant::now();
    let id = Uuid::new_v4();
    let mut events = vec![
        ScreenEvent {
            received: now,
            event: serde_json::json!({"kind":"tool_call", "tool_call_id":"a", "title":"Search", "status":"running"}),
        },
        ScreenEvent {
            received: now,
            event: serde_json::json!({"kind":"tool_call_update", "tool_call_id":"a", "status":"completed"}),
        },
        ScreenEvent {
            received: now,
            event: serde_json::json!({"kind":"agent_message_chunk", "text": "x".repeat(240)}),
        },
    ];
    events.extend((0..60).map(|n| ScreenEvent {
        received: now,
        event: serde_json::json!({"kind":"agent_message_chunk", "text":format!("event {n}")}),
    }));
    let mut screen = Screen {
        started: now,
        started_wall: SystemTime::now(),
        processes_in_use: 0,
        process_limit: 50,
        projects: vec![],
        tasks: vec![ScreenTask {
            id,
            project: "/project".into(),
            session_id: "session".into(),
            title: Some("Title".into()),
            model: Some("model".into()),
            status: "running".into(),
            outcome_message: None,
            started: now,
            ended: None,
            last_event: None,
        }],
        selected_events: Some(ScreenEvents {
            task_id: id,
            events,
            dropped_older: false,
        }),
        pending_count: 0,
        pending_generation: 0,
        pending: None,
    };
    let mut state = Details::new(id);
    let lines = event_lines(&screen, &state, 116);
    assert!(lines[0].2.contains("Search") && lines[0].2.contains("completed"));
    assert!(lines[2].2.starts_with(&format!("{}x", " ".repeat(21))));
    state.key(KeyCode::Char('w'));
    assert!(event_lines(&screen, &state, 116)[1].2.ends_with('…'));
    let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(120, 40)).unwrap();
    terminal
        .draw(|frame| render(frame, &screen, &mut state, None))
        .unwrap();
    let text = |terminal: &Terminal<ratatui::backend::TestBackend>| -> String {
        let b = terminal.backend().buffer();
        (0..40)
            .flat_map(|y| (0..120).map(move |x| b[(x, y)].symbol()))
            .collect()
    };
    assert!(text(&terminal).contains("FOLLOWING"));
    state.key(KeyCode::Up);
    terminal
        .draw(|frame| render(frame, &screen, &mut state, None))
        .unwrap();
    assert!(text(&terminal).contains("PAUSED"));
    state.key(KeyCode::Char('f'));
    terminal
        .draw(|frame| render(frame, &screen, &mut state, None))
        .unwrap();
    assert!(text(&terminal).contains("FOLLOWING"));
    screen.tasks.clear();
    terminal
        .draw(|frame| render(frame, &screen, &mut state, None))
        .unwrap();
    assert!(text(&terminal).contains("no longer retained"));
}

#[test]
fn permission_resolution_in_details_shows_reason_in_red_and_old_events_fall_back() {
    let now = Instant::now();
    let screen = test_screen(
        vec![
            ScreenEvent {
                received: now,
                event: serde_json::json!({"kind":"permission_resolved", "outcome":"rejected", "reason":"too_large"}),
            },
            ScreenEvent {
                received: now,
                event: serde_json::json!({"kind":"permission_resolved"}),
            },
        ],
        "running",
    );
    let mut state = Details::new(screen.tasks[0].id);
    let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(120, 40)).unwrap();
    terminal
        .draw(|f| render(f, &screen, &mut state, None))
        .unwrap();
    let buffer = terminal.backend().buffer();
    let rows = rendered(&terminal);
    let y = rows
        .iter()
        .position(|row| row.contains("permission · rejected · too large to review"))
        .unwrap() as u16;
    assert_eq!(buffer[(2, y)].fg, RED);
    assert!(
        event_lines(&screen, &state, 116)[1]
            .2
            .ends_with(" permission")
    );
}

#[test]
fn details_footer_fits_sixty_columns_and_collects_targets() {
    let now = Instant::now();
    let events = (0..40)
        .map(|n| ScreenEvent {
            received: now,
            event: serde_json::json!({"cursor":n,"kind":"agent_message_chunk","text":format!("event {n}")}),
        })
        .collect();
    let screen = test_screen(events, "running");
    let mut state = Details::new(screen.tasks[0].id);
    let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(60, 16)).unwrap();
    let mut targets = Vec::new();
    terminal
        .draw(|frame| {
            render(frame, &screen, &mut state, None);
            footer(
                frame,
                &screen,
                Some(&state),
                Rect::new(0, 15, 60, 1),
                true,
                &mut targets,
            );
        })
        .unwrap();
    let row = rendered(&terminal)[15].clone();
    for expected in [
        "↑↓", "f follow", "w wrap", "c cancel", "? help", "Esc back", "q quit",
    ] {
        assert!(row.contains(expected), "missing {expected} in {row:?}");
    }
    let actions: Vec<_> = targets.iter().map(|(_, action)| *action).collect();
    assert_eq!(
        actions,
        vec![
            mouse::FooterAction::Follow,
            mouse::FooterAction::Wrap,
            mouse::FooterAction::Cancel,
            mouse::FooterAction::Help,
            mouse::FooterAction::Escape,
            mouse::FooterAction::Quit,
        ]
    );
    for (rect, _) in &targets {
        assert!(rect.right() <= 60);
    }
    state.scroll(false, 3);
    assert_eq!(state.offset, Some(state.total - state.visible - 3));
    state.scroll(true, 3);
    assert_eq!(state.offset, None);
}
