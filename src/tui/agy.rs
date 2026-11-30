use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{
    Frame,
    style::{Color, Style},
    widgets::{Clear, Paragraph},
};
use uuid::Uuid;

pub(super) struct Rendered {
    id: Uuid,
    size: (u16, u16),
    details: String,
    workspace: std::path::PathBuf,
}

impl Rendered {
    fn valid(
        &self,
        id: Uuid,
        size: (u16, u16),
        running: bool,
        workspace: &std::path::Path,
        details: &str,
    ) -> bool {
        running
            && self.id == id
            && self.size == size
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

pub(super) fn render(
    frame: &mut Frame<'_>,
    area: ratatui::layout::Rect,
    id: Uuid,
    workspace: &std::path::Path,
    details: &str,
    armed: bool,
) -> Option<Rendered> {
    frame.render_widget(Clear, area);
    let safe = escape_details(details);
    let width = usize::from(area.width);
    let header = "Antigravity permission review";
    let footer = if armed {
        "Enter: allow once   Esc: reject"
    } else {
        "A then Enter: allow once   Esc: reject"
    };
    let mut project = String::from("Project: ");
    for chunk in workspace.as_os_str().as_encoded_bytes().utf8_chunks() {
        project.push_str(&escape_details(chunk.valid()));
        for byte in chunk.invalid() {
            project.push_str(&format!("\\x{byte:02x}"));
        }
    }
    let project_lines = if width > 0 {
        project
            .as_bytes()
            .chunks(width)
            .map(|chunk| std::str::from_utf8(chunk).unwrap_or_default())
            .collect::<Vec<_>>()
    } else {
        Vec::new()
    };
    let lines = if width > 0 {
        safe.as_bytes()
            .chunks(width)
            .map(|chunk| std::str::from_utf8(chunk).unwrap_or_default())
            .collect::<Vec<_>>()
    } else {
        Vec::new()
    };
    if details.is_empty()
        || width < header.len().max(footer.len())
        || lines.len() + project_lines.len() + 2 > usize::from(area.height)
    {
        frame.render_widget(
            Paragraph::new("Resize to review · Esc to reject")
                .style(Style::default().fg(Color::Yellow)),
            area,
        );
        return None;
    }
    let text = std::iter::once(header)
        .chain(project_lines)
        .chain(lines)
        .chain(std::iter::once(footer))
        .collect::<Vec<_>>()
        .join("\n");
    frame.render_widget(
        Paragraph::new(text).style(Style::default().fg(Color::White).bg(Color::Black)),
        area,
    );
    Some(Rendered {
        id,
        size: (frame.area().width, frame.area().height),
        details: details.to_owned(),
        workspace: workspace.to_owned(),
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
    hub: &crate::agy::Bridge,
    rendered: Option<&Rendered>,
    key: KeyEvent,
    running: bool,
    size: std::io::Result<(u16, u16)>,
) {
    let Some(allow) = decision(key) else { return };
    let (Some(rendered), Some(pending), Ok(size)) = (rendered, hub.pending_permission(), size)
    else {
        return;
    };
    if rendered.valid(
        pending.id,
        size,
        running,
        &pending.workspace,
        &pending.details,
    ) {
        hub.decide_permission(pending.id, allow);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{Terminal, backend::TestBackend};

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

    #[test]
    fn review_names_project_and_requires_space_for_it() {
        let id = uuid::Uuid::new_v4();
        let mut terminal = Terminal::new(TestBackend::new(40, 4)).unwrap();
        terminal
            .draw(|frame| {
                assert!(
                    render(
                        frame,
                        frame.area(),
                        id,
                        std::path::Path::new("/safe/\u{1b}project"),
                        "action",
                        false
                    )
                    .is_some()
                )
            })
            .unwrap();
        let buffer = terminal.backend().buffer();
        let project: String = (0..40).map(|x| buffer[(x, 1)].symbol()).collect();
        assert!(project.contains("Project: /safe/\\u{1b}project"));
        let mut small = Terminal::new(TestBackend::new(40, 3)).unwrap();
        small
            .draw(|frame| {
                assert!(
                    render(
                        frame,
                        frame.area(),
                        id,
                        std::path::Path::new("/safe/project"),
                        "action",
                        false
                    )
                    .is_none()
                )
            })
            .unwrap();
    }

    #[test]
    fn long_project_paths_render_in_full_or_require_resize() {
        let id = Uuid::new_v4();
        let first = "/a-very-long-common-project-path-that-exceeds-width/first";
        let second = "/a-very-long-common-project-path-that-exceeds-width/second";
        let mut displays = Vec::new();
        for path in [first, second] {
            let mut terminal = Terminal::new(TestBackend::new(40, 5)).unwrap();
            terminal
                .draw(|frame| {
                    assert!(
                        render(
                            frame,
                            frame.area(),
                            id,
                            std::path::Path::new(path),
                            "action",
                            false
                        )
                        .is_some()
                    )
                })
                .unwrap();
            let buffer = terminal.backend().buffer();
            let text: String = (1..3)
                .flat_map(|y| (0..40).map(move |x| buffer[(x, y)].symbol()))
                .collect();
            assert_eq!(text.trim_end(), format!("Project: {path}"));
            displays.push(text);
        }
        assert_ne!(displays[0], displays[1]);
        use std::os::unix::ffi::OsStrExt;
        let invalid = std::path::Path::new(std::ffi::OsStr::from_bytes(b"/project/\xff"));
        let mut terminal = Terminal::new(TestBackend::new(40, 4)).unwrap();
        terminal
            .draw(|frame| {
                assert!(render(frame, frame.area(), id, invalid, "action", false).is_some())
            })
            .unwrap();
        let buffer = terminal.backend().buffer();
        let text: String = (0..40).map(|x| buffer[(x, 1)].symbol()).collect();
        assert!(text.contains("Project: /project/\\xff"));
        let mut small = Terminal::new(TestBackend::new(40, 4)).unwrap();
        small
            .draw(|frame| {
                assert!(
                    render(
                        frame,
                        frame.area(),
                        id,
                        std::path::Path::new(first),
                        "action",
                        false
                    )
                    .is_none()
                )
            })
            .unwrap();
        let buffer = small.backend().buffer();
        let text: String = (0..40).map(|x| buffer[(x, 0)].symbol()).collect();
        assert!(text.contains("Resize to review"));
        assert!(!text.contains("allow"));
    }

    #[test]
    fn review_requires_full_frame_and_matching_request() {
        let id = uuid::Uuid::new_v4();
        let mut terminal = Terminal::new(TestBackend::new(40, 8)).unwrap();
        let mut rendered = None;
        terminal
            .draw(|frame| {
                rendered = render(
                    frame,
                    frame.area(),
                    id,
                    std::path::Path::new("/project"),
                    "run command",
                    false,
                )
            })
            .unwrap();
        let rendered = rendered.unwrap();
        assert!(rendered.valid(
            id,
            (40, 8),
            true,
            std::path::Path::new("/project"),
            "run command"
        ));
        assert!(!rendered.valid(
            id,
            (40, 8),
            true,
            std::path::Path::new("/another"),
            "run command"
        ));
        assert!(!rendered.valid(
            uuid::Uuid::new_v4(),
            (40, 8),
            true,
            std::path::Path::new("/project"),
            "run command"
        ));
        assert!(!rendered.valid(
            id,
            (39, 8),
            true,
            std::path::Path::new("/project"),
            "run command"
        ));
        assert!(!rendered.valid(
            id,
            (40, 8),
            false,
            std::path::Path::new("/project"),
            "run command"
        ));
        let mut small = Terminal::new(TestBackend::new(10, 3)).unwrap();
        small
            .draw(|frame| {
                assert!(
                    render(
                        frame,
                        frame.area(),
                        id,
                        std::path::Path::new("/project"),
                        "run command",
                        false
                    )
                    .is_none()
                )
            })
            .unwrap();
    }
}
