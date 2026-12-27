use crate::claude_accounts::profile_state::STALE_SECONDS;
use crate::tui::accounts::cards::{CardContent, CardHeaderRight, CardWindow};
use crate::tui::usage_limits::display::UsageDisplay;
use crate::tui::usage_limits::pace::{self, PaceWindow};
use crate::tui::usage_limits::relative_span;
use crate::tui::{
    DIM, DIM_WHITE, PANEL_BG, RED, SEPARATOR, TEAL, WHITE, YELLOW, cells, usage_limits,
};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Paragraph};
use std::time::Duration;

pub(in crate::tui) const FULL_MIN_WIDTH: u16 = 120;
pub(in crate::tui) const FULL_MIN_HEIGHT: u16 = 36;
pub(in crate::tui) const OTHER_CARD_WIDTH: u16 = 34;
pub(in crate::tui) const MIN_PLAN_CARD_WIDTH: u16 = 40;
pub(in crate::tui) const ONE_LINE_SLOT_WIDTH: u16 = 18;

pub(in crate::tui) struct BandPlanCard<'a, K, R> {
    pub(in crate::tui) id: K,
    pub(in crate::tui) title: &'a str,
    pub(in crate::tui) lane: Color,
    pub(in crate::tui) decimals: bool,
    pub(in crate::tui) window_fallbacks: [&'static str; 2],
    pub(in crate::tui) header_right: &'a CardHeaderRight,
    pub(in crate::tui) refresh_source: Option<R>,
    pub(in crate::tui) content: &'a CardContent,
    pub(in crate::tui) extra_lines: Vec<(String, Color)>,
}

pub(in crate::tui) struct BandOtherCard<'a, K> {
    pub(in crate::tui) id: K,
    pub(in crate::tui) title: &'a str,
    pub(in crate::tui) border_color: Color,
    pub(in crate::tui) lines: Vec<Line<'static>>,
    pub(in crate::tui) short_spans: Vec<Span<'static>>,
}

pub(in crate::tui) struct BandTargets<K, R> {
    pub(in crate::tui) plan_bodies: Vec<(K, Rect, Rect)>,
    pub(in crate::tui) other_body: Option<(K, Rect, Rect)>,
    pub(in crate::tui) buttons: Vec<(R, Rect)>,
    pub(in crate::tui) one_line_band: Option<(Rect, Rect)>,
}

impl<K, R> Default for BandTargets<K, R> {
    fn default() -> Self {
        Self {
            plan_bodies: Vec::new(),
            other_body: None,
            buttons: Vec::new(),
            one_line_band: None,
        }
    }
}

pub(super) fn spans_width(spans: &[Span<'_>]) -> usize {
    spans
        .iter()
        .map(|span| cells::display_width(&span.content))
        .sum()
}

pub(super) fn button_spans(refreshing: bool, age: Option<(Duration, bool)>) -> Vec<Span<'static>> {
    if refreshing {
        return vec![Span::styled("[↻ …]", Style::default().fg(TEAL))];
    }
    match age {
        Some((dur, true)) => vec![
            Span::styled("[↻ ", Style::default().fg(TEAL)),
            Span::styled(relative_span(dur.as_secs()), Style::default().fg(YELLOW)),
            Span::styled("]", Style::default().fg(TEAL)),
        ],
        Some((dur, false)) => vec![Span::styled(
            format!("[↻ {}]", relative_span(dur.as_secs())),
            Style::default().fg(TEAL),
        )],
        None => vec![Span::styled("[↻]", Style::default().fg(TEAL))],
    }
}

pub(super) fn proxy_mark(age: Duration) -> Span<'static> {
    let color = if age.as_secs() >= STALE_SECONDS {
        YELLOW
    } else {
        TEAL
    };
    Span::styled(
        format!("proxy {}", relative_span(age.as_secs())),
        Style::default().fg(color),
    )
}

fn proxy_button_spans(age: Duration) -> Vec<Span<'static>> {
    vec![
        Span::styled("[↻ ", Style::default().fg(TEAL)),
        proxy_mark(age),
        Span::styled("]", Style::default().fg(TEAL)),
    ]
}

pub(super) fn window_line(
    window: &CardWindow,
    lane: Color,
    decimals: bool,
    display: UsageDisplay,
    now_secs: u64,
    max_width: usize,
) -> Line<'static> {
    let label = format!("{:<5}", window.label);
    let Some(raw) = window.used_percent else {
        return Line::from(Span::styled(
            cells::ellipsize(&format!("{label} Unknown"), max_width),
            Style::default().fg(DIM),
        ));
    };
    let used = pace::round_displayed(raw, decimals);
    let color = usage_limits::bar_color(used, lane);
    let pace = window
        .length_secs
        .filter(|&len| len > 0)
        .zip(
            window
                .reset_at
                .filter(|v| (1..=253_402_300_799).contains(v) && *v > now_secs),
        )
        .map(|(length_secs, reset_at)| PaceWindow {
            length_secs,
            reset_at,
            now: now_secs,
        });
    let (shown, word) = if display.is_left() {
        (display.shown_f64(used), " left")
    } else {
        (used, "")
    };
    let pct = if decimals {
        format!("{shown:.1}%{word}")
    } else {
        format!("{shown:.0}%{word}")
    };
    let reset = window
        .reset_at
        .filter(|v| (1..=253_402_300_799).contains(v))
        .map(|v| {
            if v <= now_secs {
                "passed".into()
            } else {
                relative_span(v - now_secs)
            }
        })
        .unwrap_or_else(|| "-".into());

    let build = |bar_width: usize, reset_word: bool, include_reset: bool| -> Vec<Span<'static>> {
        let rendered = pace::pace_bar(used, display, bar_width, pace);
        let mut spans = vec![Span::styled(
            format!("{label} "),
            Style::default().fg(DIM_WHITE),
        )];
        if bar_width > 0 {
            spans.extend(rendered.bar_spans(Style::default(), color));
            spans.push(Span::raw(" "));
        }
        spans.push(Span::styled(pct.clone(), Style::default().fg(WHITE)));
        spans.extend(rendered.mark_spans(Style::default(), color));
        if include_reset {
            let suffix = if reset_word {
                format!("  reset {reset}")
            } else {
                format!("  {reset}")
            };
            spans.push(Span::styled(suffix, Style::default().fg(DIM)));
        }
        spans
    };

    for (bar_width, reset_word, include_reset) in [
        (16, true, true),
        (8, true, true),
        (8, false, true),
        (0, false, true),
        (0, false, false),
    ] {
        let spans = build(bar_width, reset_word, include_reset);
        if spans_width(&spans) <= max_width || !include_reset {
            return Line::from(spans);
        }
    }
    Line::default()
}

pub(in crate::tui) fn render_full_band<K: Copy, R: Clone>(
    frame: &mut ratatui::Frame<'_>,
    area: Rect,
    plans: &[BandPlanCard<'_, K, R>],
    other: BandOtherCard<'_, K>,
    display: UsageDisplay,
    now_secs: u64,
) -> BandTargets<K, R> {
    let mut targets = BandTargets::default();
    let other_width = OTHER_CARD_WIDTH.min(area.width);
    let plan_space = area.width.saturating_sub(other_width);
    let max_plans = usize::from(plan_space / MIN_PLAN_CARD_WIDTH);
    let shown_plans = plans.len().min(max_plans);
    let omitted_plans = plans.len().saturating_sub(shown_plans);

    let mut constraints = vec![Constraint::Fill(1); shown_plans];
    constraints.push(Constraint::Length(other_width));
    let rects = Layout::horizontal(constraints).split(area);

    for (index, card) in plans.iter().take(shown_plans).enumerate() {
        let rect = rects[index];
        let inner_border_w = usize::from(rect.width.saturating_sub(2));
        let button = |inner_btn: Vec<Span<'static>>| {
            let btn_w = spans_width(&inner_btn);
            let mut wrapped = Vec::with_capacity(inner_btn.len() + 2);
            wrapped.push(Span::raw(" "));
            wrapped.extend(inner_btn);
            wrapped.push(Span::raw(" "));
            (wrapped, Some(btn_w))
        };
        let (right_spans, button_width) = match *card.header_right {
            CardHeaderRight::Button { refreshing, age } => button(button_spans(refreshing, age)),
            CardHeaderRight::Proxy { age } => button(proxy_button_spans(age)),
            CardHeaderRight::AgeText { age, stale } => {
                let text = if stale {
                    format!(" stale {} ", relative_span(age.as_secs()))
                } else {
                    format!(" {} ago ", relative_span(age.as_secs()))
                };
                let style = Style::default().fg(if stale { YELLOW } else { DIM });
                (vec![Span::styled(text, style)], None)
            }
            CardHeaderRight::None => (Vec::new(), None),
        };
        let right_w = spans_width(&right_spans);
        let draw_right = right_w > 0 && right_w <= inner_border_w;
        let reserved = if draw_right { right_w + 1 } else { 0 };
        let title_budget = inner_border_w.saturating_sub(reserved).saturating_sub(2);
        let title_text = cells::ellipsize(card.title, title_budget);
        let left_title = Line::from(vec![
            Span::raw(" "),
            Span::styled(
                title_text,
                Style::default().fg(TEAL).add_modifier(Modifier::BOLD),
            ),
            Span::raw(" "),
        ]);
        let mut block = Block::default()
            .title_top(left_title)
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(SEPARATOR))
            .style(Style::default().bg(PANEL_BG));
        if draw_right {
            block = block.title_top(Line::from(right_spans).right_aligned());
            if let Some(btn_w) = button_width
                && btn_w > 0
                && let Some(refresh_source) = card.refresh_source.clone()
            {
                let x = rect.right().saturating_sub(2).saturating_sub(btn_w as u16);
                targets
                    .buttons
                    .push((refresh_source, Rect::new(x, rect.y, btn_w as u16, 1)));
            }
        }
        if omitted_plans > 0 && index + 1 == shown_plans {
            block = block.title_bottom(
                Line::from(Span::styled(
                    format!(" +{omitted_plans} more "),
                    Style::default().fg(DIM),
                ))
                .right_aligned(),
            );
        }
        let inner = block.inner(rect);
        let inner_w = usize::from(inner.width);
        let (line0, line1) = match card.content {
            CardContent::Windows { windows, .. } => {
                let render_slot = |slot: &Option<CardWindow>, fallback: &'static str| match slot {
                    Some(win) => {
                        window_line(win, card.lane, card.decimals, display, now_secs, inner_w)
                    }
                    None => Line::from(Span::styled(
                        cells::ellipsize(&format!("{fallback:<5} -"), inner_w),
                        Style::default().fg(DIM),
                    )),
                };
                (
                    render_slot(&windows[0], card.window_fallbacks[0]),
                    render_slot(&windows[1], card.window_fallbacks[1]),
                )
            }
            CardContent::Unusable(text) => (
                Line::from(Span::styled(
                    cells::ellipsize(text, inner_w),
                    Style::default().fg(RED),
                )),
                Line::default(),
            ),
            CardContent::State { text, warning } => (
                Line::from(Span::styled(
                    cells::ellipsize(text, inner_w),
                    Style::default().fg(if *warning { YELLOW } else { DIM }),
                )),
                Line::default(),
            ),
        };
        let mut body_lines = vec![line0, line1];
        for (text, color) in &card.extra_lines {
            body_lines.push(if text.is_empty() {
                Line::default()
            } else {
                Line::from(Span::styled(
                    cells::ellipsize(text, inner_w),
                    Style::default().fg(*color),
                ))
            });
        }
        frame.render_widget(
            Paragraph::new(body_lines)
                .style(Style::default().bg(PANEL_BG))
                .block(block),
            rect,
        );
        if !inner.is_empty() {
            targets.plan_bodies.push((card.id, inner, rect));
        }
    }

    let other_rect = rects[shown_plans];
    let other_block = Block::default()
        .title(Line::from(vec![
            Span::raw(" "),
            Span::styled(
                other.title.to_owned(),
                Style::default().fg(TEAL).add_modifier(Modifier::BOLD),
            ),
            Span::raw(" "),
        ]))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(other.border_color))
        .style(Style::default().bg(PANEL_BG));
    let other_inner = other_block.inner(other_rect);
    frame.render_widget(
        Paragraph::new(other.lines)
            .style(Style::default().bg(PANEL_BG))
            .block(other_block),
        other_rect,
    );
    if !other_inner.is_empty() {
        targets.other_body = Some((other.id, other_inner, other_rect));
    }
    targets
}
