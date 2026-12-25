use crate::tui::{BG, DIM, SELECTED_BG, TEAL, WHITE, cells};
use crossterm::event::KeyCode;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::Span;
use ratatui::widgets::{Block, BorderType, Borders, Clear, Paragraph};

pub(in crate::tui::accounts) struct OverlayChrome {
    pub(in crate::tui::accounts) inner: Rect,
    pub(in crate::tui::accounts) body: Rect,
    pub(in crate::tui::accounts) footer_y: u16,
}

#[derive(Clone, Copy)]
pub(in crate::tui::accounts) struct FooterButton {
    key: &'static str,
    label: &'static str,
    gap: &'static str,
    code: KeyCode,
    bracketed: bool,
    hit_full: bool,
}

impl FooterButton {
    pub(super) const fn plain(key: &'static str, label: &'static str, code: KeyCode) -> Self {
        Self {
            key,
            label,
            gap: "",
            code,
            bracketed: false,
            hit_full: false,
        }
    }

    #[cfg(unix)]
    pub(in crate::tui::accounts) const fn full(
        key: &'static str,
        label: &'static str,
        gap: &'static str,
        code: KeyCode,
    ) -> Self {
        Self {
            key,
            label,
            gap,
            code,
            bracketed: false,
            hit_full: true,
        }
    }

    #[cfg(unix)]
    pub(in crate::tui::accounts) const fn bracketed(
        key: &'static str,
        label: &'static str,
        gap: &'static str,
        code: KeyCode,
    ) -> Self {
        Self {
            key,
            label,
            gap,
            code,
            bracketed: true,
            hit_full: true,
        }
    }

    pub(in crate::tui::accounts) const fn code(self) -> KeyCode {
        self.code
    }

    pub(in crate::tui::accounts) const fn width(self) -> usize {
        self.key.len() + self.label.len() + self.gap.len() + if self.bracketed { 2 } else { 0 }
    }
}

pub(in crate::tui::accounts) fn pad(text: &str, width: usize) -> String {
    let text = cells::ellipsize(text, width);
    let fill = width.saturating_sub(cells::display_width(&text));
    format!("{text}{}", " ".repeat(fill))
}

pub(in crate::tui::accounts) fn render_overlay_frame(
    frame: &mut ratatui::Frame<'_>,
    area: Rect,
    width: u16,
    height: u16,
    title: &str,
) -> OverlayChrome {
    let popup = Rect::new(
        area.x + area.width.saturating_sub(width) / 2,
        area.y + area.height.saturating_sub(height) / 2,
        width,
        height,
    );
    let inner = Rect::new(
        popup.x + 1,
        popup.y + 1,
        popup.width.saturating_sub(2),
        popup.height.saturating_sub(2),
    );
    frame.render_widget(Clear, popup);
    frame.render_widget(
        Block::default()
            .title(Span::styled(title.to_owned(), Style::default().fg(TEAL)))
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(TEAL))
            .style(Style::default().bg(BG)),
        popup,
    );
    let footer_y = inner.bottom().saturating_sub(1);
    let separator_y = footer_y.saturating_sub(1);
    frame.render_widget(
        Paragraph::new(format!("├{}┤", "─".repeat(usize::from(inner.width))))
            .style(Style::default().fg(TEAL)),
        Rect::new(popup.x, separator_y, popup.width, 1),
    );
    OverlayChrome {
        inner,
        body: Rect::new(
            inner.x,
            inner.y,
            inner.width,
            separator_y.saturating_sub(inner.y),
        ),
        footer_y,
    }
}

pub(in crate::tui::accounts) fn render_overlay_footer(
    frame: &mut ratatui::Frame<'_>,
    inner: Rect,
    footer_y: u16,
    items: &[FooterButton],
) -> Vec<(Rect, KeyCode)> {
    let (dim, edge, key_style) = (
        Style::default().fg(DIM),
        Style::default().fg(WHITE),
        Style::default().fg(TEAL).bg(SELECTED_BG),
    );
    let mut buttons = Vec::new();
    let mut x = inner.x + 1;
    let draw = |frame: &mut ratatui::Frame<'_>, text: &str, style: Style, x: &mut u16| -> u16 {
        let w = (text.len() as u16).min(inner.right().saturating_sub(*x));
        if w > 0 {
            frame.render_widget(
                Paragraph::new(text).style(style),
                Rect::new(*x, footer_y, w, 1),
            );
            *x = x.saturating_add(w);
        }
        w
    };
    for &item in items {
        let start_x = x;
        if item.bracketed {
            draw(frame, "[", edge, &mut x);
        }
        let key_x = x;
        let key_w = draw(frame, item.key, key_style, &mut x);
        draw(
            frame,
            item.label,
            if item.bracketed { edge } else { dim },
            &mut x,
        );
        if item.bracketed {
            draw(frame, "]", edge, &mut x);
        }
        let (rx, rw) = if item.hit_full {
            (start_x, x.saturating_sub(start_x))
        } else {
            (key_x, key_w)
        };
        if rw > 0 {
            buttons.push((Rect::new(rx, footer_y, rw, 1), item.code));
        }
        draw(frame, item.gap, dim, &mut x);
    }
    buttons
}
