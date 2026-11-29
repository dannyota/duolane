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
}

impl Rendered {
    fn valid(&self, id: Uuid, size: (u16, u16), running: bool) -> bool {
        running && self.id == id && self.size == size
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
        || lines.len() + 2 > usize::from(area.height)
    {
        frame.render_widget(
            Paragraph::new("Resize to review · Esc to reject")
                .style(Style::default().fg(Color::Yellow)),
            area,
        );
        return None;
    }
    let text = std::iter::once(header)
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
    hub: &crate::agy::Hub,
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
    if rendered.valid(pending.id, size, running) && rendered.details == pending.details {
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
    fn review_requires_full_frame_and_matching_request() {
        let id = uuid::Uuid::new_v4();
        let mut terminal = Terminal::new(TestBackend::new(40, 8)).unwrap();
        let mut rendered = None;
        terminal
            .draw(|frame| rendered = render(frame, frame.area(), id, "run command", false))
            .unwrap();
        let rendered = rendered.unwrap();
        assert!(rendered.valid(id, (40, 8), true));
        assert!(!rendered.valid(uuid::Uuid::new_v4(), (40, 8), true));
        assert!(!rendered.valid(id, (39, 8), true));
        assert!(!rendered.valid(id, (40, 8), false));
        let mut small = Terminal::new(TestBackend::new(10, 3)).unwrap();
        small
            .draw(|frame| assert!(render(frame, frame.area(), id, "run command", false).is_none()))
            .unwrap();
    }
}
