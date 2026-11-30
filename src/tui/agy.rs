use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{
    Frame,
    style::{Color, Style},
    widgets::{Clear, Paragraph},
};
use uuid::Uuid;

pub(super) struct Rendered {
    id: Uuid,
    details: String,
    workspace: std::path::PathBuf,
    generation: u64,
}

impl Rendered {
    fn valid(
        &self,
        id: Uuid,
        running: bool,
        workspace: &std::path::Path,
        details: &str,
        generation: u64,
    ) -> bool {
        running
            && self.generation == generation
            && self.id == id
            && self.workspace == workspace
            && self.details == details
    }
}

fn escape_details(details: &str) -> String {
    details
        .chars()
        .flat_map(|ch| {
            if ch.is_ascii_graphic() && ch != '\\' || ch == ' ' {
                ch.to_string()
            } else {
                ch.escape_default().to_string()
            }
            .chars()
            .collect::<Vec<_>>()
        })
        .collect()
}

#[derive(Clone, Copy)]
pub(super) struct Dialog<'a> {
    pub id: Uuid,
    pub workspace: &'a std::path::Path,
    pub session: &'a str,
    pub details: &'a str,
    pub remaining: std::time::Duration,
    pub count: usize,
    pub generation: u64,
    pub code: &'a str,
    pub typed: &'a str,
}

pub(super) fn render_dialog(
    frame: &mut Frame<'_>,
    area: ratatui::layout::Rect,
    dialog: Dialog<'_>,
) -> Option<Rendered> {
    use ratatui::{
        style::Modifier,
        text::{Line, Span},
        widgets::{Block, BorderType, Borders},
    };
    frame.render_widget(Clear, area);
    let width = usize::from(area.width.saturating_sub(2));
    let title = format!(
        "Permission request 1 of {} · expires in {}s",
        dialog.count,
        dialog.remaining.as_secs()
    );
    let instruction = format!("Type {} and press Enter to allow once", dialog.code);
    let input = format!("Input: {}", dialog.typed);
    let mut project = String::from("Project: ");
    for chunk in dialog
        .workspace
        .as_os_str()
        .as_encoded_bytes()
        .utf8_chunks()
    {
        project.push_str(&escape_details(chunk.valid()));
        for byte in chunk.invalid() {
            project.push_str(&format!("\\x{byte:02x}"));
        }
    }
    let data: serde_json::Value = serde_json::from_str(dialog.details).unwrap_or_default();
    let tool = data
        .get("title")
        .or_else(|| data.get("kind"))
        .and_then(|value| value.as_str())
        .unwrap_or("unknown");
    let mut body = vec![
        (project, Style::default().add_modifier(Modifier::BOLD)),
        (
            format!("Session: {}", escape_details(dialog.session)),
            Style::default(),
        ),
        (format!("Tool: {}", escape_details(tool)), Style::default()),
    ];
    if let Some(cwd) = data
        .get("rawInput")
        .and_then(|input| {
            input
                .get("cwd")
                .or_else(|| input.get("workingDirectory"))
                .or_else(|| input.get("working_directory"))
        })
        .and_then(|value| value.as_str())
        && std::path::Path::new(cwd) != dialog.workspace
    {
        body.push((
            format!("Directory: {} - differs from project", escape_details(cwd)),
            Style::default().fg(Color::Yellow),
        ));
    }
    let (display, omitted) = crate::agy::permissions::display_action(&data)
        .unwrap_or_else(|| (dialog.details.to_owned(), false));
    if omitted {
        body.push(("args: same as rawInput".into(), Style::default()));
    }
    body.push((
        format!("Action: {}", escape_details(&display)),
        Style::default(),
    ));
    let mut lines = Vec::new();
    if width > 0 {
        for (text, style) in body {
            for chunk in text.as_bytes().chunks(width) {
                lines.push(Line::styled(
                    String::from_utf8_lossy(chunk).into_owned(),
                    style,
                ));
            }
        }
    }
    lines.push(Line::from(vec![
        Span::raw("Type "),
        Span::styled(
            dialog.code,
            Style::default().fg(Color::Black).bg(Color::Yellow),
        ),
        Span::raw(" and press Enter to allow once"),
    ]));
    lines.push(Line::from(input.clone()));
    lines.push(Line::from(Span::styled(
        "Esc Reject (safe)",
        Style::default()
            .fg(Color::Green)
            .add_modifier(Modifier::BOLD),
    )));
    if dialog.details.is_empty()
        || width
            < crate::tui::cells::display_width(&title)
                .max(crate::tui::cells::display_width(&instruction))
                .max(crate::tui::cells::display_width(&input))
                .max(crate::tui::cells::display_width("Esc Reject (safe)"))
        || lines.len().saturating_add(2) > usize::from(area.height)
    {
        frame.render_widget(
            Paragraph::new(vec![
                Line::raw(title),
                Line::raw("Resize to review · Esc to reject"),
            ])
            .style(Style::default().fg(Color::Yellow)),
            area,
        );
        return None;
    }
    let title_color = if dialog.remaining.as_secs() < 10 {
        Color::Red
    } else {
        Color::White
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(title_color))
        .title(Line::styled(title, Style::default().fg(title_color)));
    frame.render_widget(
        Paragraph::new(lines)
            .style(Style::default().fg(Color::White).bg(Color::Black))
            .block(block),
        area,
    );
    Some(Rendered {
        id: dialog.id,
        details: dialog.details.to_owned(),
        workspace: dialog.workspace.to_owned(),
        generation: dialog.generation,
    })
}

fn decision(key: KeyEvent) -> Option<bool> {
    match (key.code, key.modifiers) {
        (KeyCode::Enter, KeyModifiers::NONE) => Some(true),
        (KeyCode::Esc, KeyModifiers::NONE) => Some(false),
        _ => None,
    }
}

pub(super) fn decide(
    hub: &impl super::agy_bridge::screen_loop::ScreenBridge,
    rendered: Option<&Rendered>,
    key: KeyEvent,
    running: bool,
) {
    let Some(allow) = decision(key) else { return };
    let snapshot = hub.screen(None);
    let (Some(rendered), Some(pending)) = (rendered, snapshot.pending) else {
        return;
    };
    if rendered.valid(
        pending.id,
        running,
        &pending.workspace,
        &pending.details,
        snapshot.pending_generation,
    ) {
        if allow {
            hub.decide(pending.id, true, Some(rendered.generation));
        } else {
            hub.decide(pending.id, false, None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{Terminal, backend::TestBackend};

    #[test]
    fn dialog_shows_queue_and_waiting_action() {
        let mut terminal = Terminal::new(TestBackend::new(100, 20)).unwrap();
        terminal
            .draw(|frame| {
                render_dialog(
                    frame,
                    frame.area(),
                    Dialog {
                        id: Uuid::new_v4(),
                        workspace: std::path::Path::new("/project"),
                        session: "session",
                        details: "{\"title\":\"Shell\",\"rawInput\":{\"command\":\"pwd\"}}",
                        remaining: std::time::Duration::from_secs(52),
                        count: 2,
                        generation: 0,
                        code: "AC34",
                        typed: "AC",
                    },
                );
            })
            .unwrap();
        let buffer = terminal.backend().buffer();
        let text: String = (0..20)
            .flat_map(|y| (0..100).map(move |x| buffer[(x, y)].symbol()))
            .collect();
        assert!(text.contains("Permission request 1 of 2"));
        assert!(text.contains("Type AC34 and press Enter to allow once"));
        assert!(text.contains("Input: AC"));
        assert_eq!(buffer[(6, 5)].fg, Color::Black);
        assert_eq!(buffer[(6, 5)].bg, Color::Yellow);
        assert!(text.contains("Project: /project"));
        assert!(text.contains("Session: session"));
        assert!(text.contains("Tool: Shell"));
        assert!(text.contains("Esc Reject (safe)"));
        assert!(!text.contains("differs from project"));
        assert!(
            buffer[(1, 1)]
                .modifier
                .contains(ratatui::style::Modifier::BOLD)
        );
        assert_eq!(buffer[(0, 0)].symbol(), "╭");
    }

    #[test]
    fn dialog_omits_only_duplicate_args() {
        for (details, omitted) in [
            (r#"{"rawInput":{"path":"a"},"args":{"path":"a"}}"#, true),
            (r#"{"rawInput":{"path":"a"},"args":{"path":"b"}}"#, false),
        ] {
            let mut terminal = Terminal::new(TestBackend::new(100, 20)).unwrap();
            terminal
                .draw(|frame| {
                    assert!(
                        render_dialog(
                            frame,
                            frame.area(),
                            Dialog {
                                id: Uuid::new_v4(),
                                workspace: std::path::Path::new("/p"),
                                session: "s",
                                details,
                                remaining: std::time::Duration::from_secs(50),
                                count: 1,
                                generation: 0,
                                code: "AC34",
                                typed: "",
                            }
                        )
                        .is_some()
                    );
                })
                .unwrap();
            let buffer = terminal.backend().buffer();
            let text: String = (0..20)
                .flat_map(|y| (0..100).map(move |x| buffer[(x, y)].symbol()))
                .collect();
            assert_eq!(text.contains("args: same as rawInput"), omitted);
            assert_eq!(text.contains(r#""args":{"path":"b"}"#), !omitted);
            assert!(!text.contains(r#""args":{"path":"a"}"#));
        }
    }

    #[test]
    fn dialog_shows_states_warning_and_expiry() {
        {
            let expected = "Type AC34 and press Enter to allow once";
            let mut terminal = Terminal::new(TestBackend::new(100, 20)).unwrap();
            terminal.draw(|frame| {
                assert!(render_dialog(frame, frame.area(), Dialog {
                    id: Uuid::new_v4(), workspace: std::path::Path::new("/project"), session: "session",
                    details: "{\"title\":\"Shell\",\"rawInput\":{\"cwd\":\"/elsewhere\"}}",
                    remaining: std::time::Duration::from_secs(8), count: 2, generation: 0, code: "AC34", typed: "",
                }).is_some());
            }).unwrap();
            let buffer = terminal.backend().buffer();
            let text: String = (0..20)
                .flat_map(|y| (0..100).map(move |x| buffer[(x, y)].symbol()))
                .collect();
            assert!(text.contains(expected));
            assert!(text.contains("differs from project"));
            assert_eq!(buffer[(0, 0)].fg, Color::Red);
        }
        let mut terminal = Terminal::new(TestBackend::new(35, 5)).unwrap();
        terminal
            .draw(|frame| {
                assert!(render_dialog(frame, frame.area(), Dialog {
                id: Uuid::new_v4(), workspace: std::path::Path::new("/project"), session: "session",
                details: "{\"rawInput\":{\"command\":\"a long action that will not fit\"}}",
                remaining: std::time::Duration::from_secs(20), count: 1, generation: 0, code: "AC34", typed: "",
            }).is_none());
            })
            .unwrap();
        let buffer = terminal.backend().buffer();
        let text: String = (0..5)
            .flat_map(|y| (0..35).map(move |x| buffer[(x, y)].symbol()))
            .collect();
        assert!(text.contains("Resize to review"));
    }

    #[test]
    fn resize_notice_keeps_queue_and_deadline() {
        let mut terminal = Terminal::new(TestBackend::new(100, 10)).unwrap();
        let details = "x".repeat(1000);
        terminal
            .draw(|frame| {
                assert!(
                    render_dialog(
                        frame,
                        frame.area(),
                        Dialog {
                            id: Uuid::new_v4(),
                            workspace: std::path::Path::new("/p"),
                            session: "s",
                            details: &details,
                            remaining: std::time::Duration::from_secs(52),
                            count: 2,
                            generation: 0,
                            code: "AC34",
                            typed: "",
                        }
                    )
                    .is_none()
                );
            })
            .unwrap();
        let buffer = terminal.backend().buffer();
        let text: String = (0..10)
            .flat_map(|y| (0..100).map(move |x| buffer[(x, y)].symbol()))
            .collect();
        assert!(text.contains("Permission request 1 of 2 · expires in 52s"));
        assert!(text.contains("Resize to review · Esc to reject"));
    }

    #[test]
    fn first_frame_reserves_confirmation_line() {
        for (height, fits) in [(8, false), (9, true)] {
            {
                let mut terminal = Terminal::new(TestBackend::new(100, height)).unwrap();
                terminal
                    .draw(|frame| {
                        let result = render_dialog(
                            frame,
                            frame.area(),
                            Dialog {
                                id: Uuid::new_v4(),
                                workspace: std::path::Path::new("/p"),
                                session: "s",
                                details: "{}",
                                remaining: std::time::Duration::from_secs(50),
                                count: 1,
                                generation: 0,
                                code: "AC34",
                                typed: "",
                            },
                        );
                        assert_eq!(result.is_some(), fits);
                    })
                    .unwrap();
            }
        }
    }

    #[test]
    fn confirmation_requires_matching_generation_and_content() {
        let id = Uuid::new_v4();
        let rendered = Rendered {
            id,
            details: "action".into(),
            workspace: "/project".into(),
            generation: 3,
        };
        assert!(rendered.valid(id, true, std::path::Path::new("/project"), "action", 3));
        assert!(!rendered.valid(id, true, std::path::Path::new("/project"), "action", 4));
        assert!(!rendered.valid(id, true, std::path::Path::new("/project"), "changed", 3));
    }

    #[test]
    fn escapes_controls_and_bidi_without_losing_text() {
        assert_eq!(
            escape_details("a\n\u{1b}\u{202e}z"),
            "a\\n\\u{1b}\\u{202e}z"
        );
    }

    #[test]
    fn only_explicit_keys_decide() {
        assert_eq!(
            decision(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            Some(true)
        );
        assert_eq!(
            decision(KeyEvent::new(KeyCode::Char('A'), KeyModifiers::SHIFT)),
            None
        );
        assert_eq!(
            decision(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
            Some(false)
        );
        assert_eq!(
            decision(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE)),
            None
        );
        assert_eq!(
            decision(KeyEvent::new(KeyCode::Char('A'), KeyModifiers::CONTROL)),
            None
        );
    }
}
