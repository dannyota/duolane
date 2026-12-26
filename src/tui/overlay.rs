use super::cells::{self, spinner};
use super::{BG, DIM, DIM_WHITE, TEAL, WHITE, YELLOW};
use ratatui::layout::{Alignment, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Paragraph, Wrap};

pub(super) fn render_shutdown_confirmation(frame: &mut ratatui::Frame<'_>, area: Rect) {
    let width = 44.min(area.width);
    let height = 5.min(area.height);
    let popup = Rect {
        x: area.x + area.width.saturating_sub(width) / 2,
        y: area.y + area.height.saturating_sub(height) / 2,
        width,
        height,
    };
    frame.render_widget(Clear, popup);
    frame.render_widget(
        Paragraph::new(vec![
            Line::from(Span::styled(
                "Shut down proxy?",
                Style::default().fg(WHITE).add_modifier(Modifier::BOLD),
            )),
            Line::from(vec![
                Span::styled("y", Style::default().fg(TEAL)),
                Span::styled(" confirm   ", Style::default().fg(DIM_WHITE)),
                Span::styled("n/Esc/q", Style::default().fg(TEAL)),
                Span::styled(" cancel", Style::default().fg(DIM_WHITE)),
            ]),
        ])
        .alignment(Alignment::Center)
        .block(
            Block::default()
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .border_style(Style::default().fg(YELLOW))
                .style(Style::default().bg(BG)),
        )
        .style(Style::default().bg(BG)),
        popup,
    );
}

pub(super) fn render_shutdown_overlay(frame: &mut ratatui::Frame<'_>, area: Rect, tick: usize) {
    let width = 40.min(area.width);
    let height = 5.min(area.height);
    let popup = Rect {
        x: area.x + area.width.saturating_sub(width) / 2,
        y: area.y + area.height.saturating_sub(height) / 2,
        width,
        height,
    };
    frame.render_widget(Clear, popup);
    frame.render_widget(
        Paragraph::new(vec![
            Line::from(vec![
                Span::styled(format!("{} ", spinner(tick)), Style::default().fg(TEAL)),
                Span::styled(
                    "Shutting down...",
                    Style::default().fg(WHITE).add_modifier(Modifier::BOLD),
                ),
            ]),
            Line::from(Span::styled(
                "Press Ctrl-C to force quit",
                Style::default().fg(DIM_WHITE),
            )),
        ])
        .alignment(Alignment::Center)
        .block(
            Block::default()
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .border_style(Style::default().fg(TEAL))
                .style(Style::default().bg(BG)),
        )
        .style(Style::default().bg(BG)),
        popup,
    );
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum HelpKeys {
    All,
    ClaudeTable,
    ChatGptTable,
}

#[derive(Clone, Copy)]
pub(super) struct Help {
    pub(super) keys: HelpKeys,
    pub(super) switch: SwitchHelp,
}

#[derive(Clone, Copy)]
pub(super) struct SwitchHelp {
    pub(super) n: Option<&'static str>,
    pub(super) tab: bool,
}

fn table_keys(keys: HelpKeys, switch: SwitchHelp) -> Vec<(&'static str, &'static str)> {
    let claude = keys == HelpKeys::ClaudeTable;
    let mut lines = vec![
        ("r", "refresh usage / reload accounts"),
        ("%", "show % used or % left"),
        ("arrows", "navigate rows"),
    ];
    if claude {
        lines.extend([
            ("Enter", "use for the next launch"),
            ("a l d s", "add / sign in / remove / switch"),
            ("o", "sessions left on previous profile"),
        ]);
    } else {
        lines.extend([
            ("Enter", "use for new Codex requests"),
            ("a l d", "add / sign in / remove"),
        ]);
    }
    lines.extend(switcher_keys(switch));
    if switch.tab {
        lines.push(("Tab", "other provider in the switcher"));
    }
    lines.push(("Esc", "back / close overlay"));
    lines
}

fn switcher_keys(switch: SwitchHelp) -> Vec<(&'static str, &'static str)> {
    switch.n.map_or_else(Vec::new, |n| {
        vec![
            ("n", n),
            ("n again", "next account in the switcher"),
            ("m", "manage the switcher account in Usage"),
        ]
    })
}

pub(super) fn render_help_overlay(
    frame: &mut ratatui::Frame<'_>,
    area: Rect,
    attached: bool,
    help: Help,
) {
    let Help { keys, switch } = help;
    let mut lines = vec![
        (
            "q / Ctrl-C",
            if attached {
                "detach dashboard"
            } else {
                "quit proxy"
            },
        ),
        ("?", "toggle help"),
        ("b", "toggle setup"),
    ];
    if keys == HelpKeys::All {
        lines.extend([
            ("u", "open Usage"),
            ("f", "cycle request filter chip"),
            ("l", "toggle Detail drawer / sign in"),
            ("s", "switch the selected session in place"),
            ("o", "sessions left on previous profile"),
            ("r", "refresh usage / reload accounts"),
            ("%", "show % used or % left"),
            ("a l d s", "add / sign in / remove / switch"),
            ("arrows", "navigate rows and panes"),
            ("j / k", "previous / next row"),
            (
                "Tab",
                if switch.tab {
                    "switch pane / switcher provider"
                } else {
                    "switch pane"
                },
            ),
            ("Enter", "open detail (or click a row)"),
            ("Esc", "back / close overlay / detail"),
        ]);
    } else {
        lines.extend(table_keys(keys, switch));
    }
    if keys == HelpKeys::All {
        lines.extend(switcher_keys(switch));
    }
    let width = 52.min(area.width.saturating_sub(4)).max(24);
    let height = (lines.len() as u16 + 2)
        .min(area.height.saturating_sub(2))
        .max(8);
    let popup = Rect {
        x: area.x + area.width.saturating_sub(width) / 2,
        y: area.y + area.height.saturating_sub(height) / 2,
        width,
        height,
    };
    frame.render_widget(Clear, popup);
    let block = Block::default()
        .title(Span::styled(" Shortcuts ", Style::default().fg(TEAL)))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(TEAL))
        .style(Style::default().bg(BG));
    let inner = block.inner(popup);
    frame.render_widget(block, popup);
    let content = lines
        .into_iter()
        .map(|(key, label)| {
            Line::from(vec![
                Span::raw("  "),
                Span::styled(format!("{key:<11}"), Style::default().fg(TEAL)),
                Span::styled(
                    cells::ellipsize(label, usize::from(inner.width).saturating_sub(13)),
                    Style::default().fg(DIM_WHITE),
                ),
            ])
        })
        .collect::<Vec<_>>();
    frame.render_widget(
        Paragraph::new(content).style(Style::default().bg(BG)),
        inner,
    );
}

pub(super) fn render_setup_overlay(frame: &mut ratatui::Frame<'_>, area: Rect, setup_text: &str) {
    let width = 84.min(area.width.saturating_sub(4)).max(36);
    let content_height = setup_text.lines().count() as u16;
    let height = (content_height + 4)
        .min(area.height.saturating_sub(2))
        .max(8);
    let popup = Rect {
        x: area.x + area.width.saturating_sub(width) / 2,
        y: area.y + area.height.saturating_sub(height) / 2,
        width,
        height,
    };
    frame.render_widget(Clear, popup);
    let block = Block::default()
        .title(Span::styled(" Setup ", Style::default().fg(TEAL)))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(TEAL))
        .style(Style::default().bg(BG));
    let inner = block.inner(popup);
    frame.render_widget(block, popup);

    let mut lines = setup_text
        .lines()
        .map(|line| {
            let style = if line.starts_with("export ") {
                Style::default().fg(WHITE)
            } else {
                Style::default().fg(DIM_WHITE)
            };
            Line::from(vec![Span::raw("  "), Span::styled(line.to_string(), style)])
        })
        .collect::<Vec<_>>();
    lines.push(Line::from(""));
    lines.push(Line::from(vec![
        Span::raw("  "),
        Span::styled("Esc", Style::default().fg(TEAL)),
        Span::styled(" close  ", Style::default().fg(DIM)),
        Span::styled("b", Style::default().fg(TEAL)),
        Span::styled(" toggle setup", Style::default().fg(DIM)),
    ]));
    frame.render_widget(
        Paragraph::new(lines)
            .style(Style::default().bg(BG))
            .wrap(Wrap { trim: false }),
        inner,
    );
}

#[cfg(test)]
mod tests {
    #[test]
    fn help_overlay_names_usage_view() {
        let buffer = crate::tui::tests::draw(80, 24, |frame| {
            let switch = super::SwitchHelp {
                n: Some("switch Claude account"),
                tab: false,
            };
            let help = super::Help {
                keys: super::HelpKeys::All,
                switch,
            };
            super::render_help_overlay(frame, frame.area(), false, help);
        });
        let text = crate::tui::tests::buffer_text(&buffer);
        assert!(
            text.contains("open Usage") && !text.contains("1 / 2"),
            "{text}"
        );
    }
}
