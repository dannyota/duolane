use super::Controls;
use crate::claude_accounts::profile_state::Tone;
use crossterm::event::KeyCode;
use ratatui::Frame;
use ratatui::layout::{Alignment, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Paragraph};

impl Controls {
    pub(in crate::tui::accounts) fn draw_buttons(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        buttons: &[(&'static str, &'static str, KeyCode, bool)],
    ) {
        self.buttons.clear();
        let mut spans = Vec::new();
        let mut x = area.x.saturating_add(1);
        spans.push(Span::raw(" "));
        for (key, label, code, enabled) in buttons {
            let width = (key.len() + label.len() + 2) as u16;
            if x.saturating_add(width) > area.right() {
                break;
            }
            let (edge, hot) = if *enabled {
                (
                    Style::default().fg(crate::tui::WHITE),
                    Style::default()
                        .fg(crate::tui::TEAL)
                        .add_modifier(Modifier::BOLD),
                )
            } else {
                let dim = Style::default().fg(crate::tui::SEPARATOR);
                (dim, dim)
            };
            spans.extend([
                Span::styled("[", edge),
                Span::styled(*key, hot),
                Span::styled(format!("{label}]"), edge),
                Span::raw("  "),
            ]);
            self.buttons.push((Rect::new(x, area.y, width, 1), *code));
            x = x.saturating_add(width + 2);
        }
        frame.render_widget(Paragraph::new(Line::from(spans)), area);
    }
}

pub(in crate::tui::accounts) fn popup(
    frame: &mut Frame<'_>,
    area: Rect,
    lines: &[String],
    name: Option<&str>,
) -> bool {
    let content = lines
        .iter()
        .map(|line| crate::tui::cells::display_width(line))
        .max()
        .unwrap_or(0);
    let width = u16::try_from(content.saturating_add(4))
        .unwrap_or(u16::MAX)
        .clamp(30, 76)
        .min(area.width);
    let required_height = u16::try_from(lines.len() + 2).unwrap_or(u16::MAX);
    let height = required_height.min(area.height);
    let popup = Rect::new(
        area.x + area.width.saturating_sub(width) / 2,
        area.y + area.height.saturating_sub(height) / 2,
        width,
        height,
    );
    let inner = usize::from(width.saturating_sub(2));
    frame.render_widget(Clear, popup);
    frame.render_widget(
        Paragraph::new(
            lines
                .iter()
                .enumerate()
                .map(|(index, line)| {
                    if index == 1
                        && name.is_some()
                        && crate::tui::cells::display_width(line) > inner
                    {
                        String::new()
                    } else {
                        crate::tui::cells::ellipsize(line, inner)
                    }
                })
                .collect::<Vec<_>>()
                .join("\n"),
        )
        .alignment(Alignment::Center)
        .block(
            Block::default()
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .border_style(Style::default().fg(crate::tui::YELLOW))
                .style(Style::default().bg(crate::tui::BG)),
        ),
        popup,
    );
    height >= required_height
        && name.is_some_and(|name| crate::tui::cells::display_width(name) <= inner)
}

pub(in crate::tui::accounts) const RESULT_MARK: usize = 3;

pub(in crate::tui::accounts) fn result_line(tone: Tone, text: &str) -> Line<'static> {
    let (mark, color) = match tone {
        Tone::Good => ("✓", crate::tui::GREEN),
        Tone::Bad => ("✗", crate::tui::RED),
        Tone::Warn | Tone::Dim => ("!", crate::tui::YELLOW),
    };
    Line::from(format!(" {mark} {text}")).style(Style::default().fg(color))
}
