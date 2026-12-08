mod one_line;

use super::accounts::cards::{CardContent, CardHeaderRight, CardWindow, PlanCardData};
use super::mouse::{CardBodyTarget, CardButtonTarget, CardKind, CardRefresh, MouseTargets};
use super::usage_limits::display::UsageDisplay;
use super::usage_limits::pace::{self, PaceWindow};
use super::usage_limits::relative_span;
use super::*;
use ratatui::{
    text::{Line, Span},
    widgets::{BorderType, Borders},
};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const FULL_MIN_WIDTH: u16 = 120;
const FULL_MIN_HEIGHT: u16 = 36;
const FULL_HEIGHT: u16 = 6;
const OTHER_CARD_WIDTH: u16 = 34;
const MIN_PLAN_CARD_WIDTH: u16 = 40;
const ONE_LINE_SLOT_WIDTH: u16 = 18;
const ACTIVE_MIN: u16 = 3;
const RECENT_MIN: u16 = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum BandMode {
    Full,
    OneLine,
    Hidden,
}

pub(super) fn band_mode(terminal: Rect, detail_height: u16) -> BandMode {
    let full_size = terminal.width >= FULL_MIN_WIDTH && terminal.height >= FULL_MIN_HEIGHT;
    if detail_height > 0 {
        if full_size && terminal.height >= detail_height.saturating_add(15) {
            BandMode::Full
        } else if terminal.height >= detail_height.saturating_add(10) {
            BandMode::OneLine
        } else {
            BandMode::Hidden
        }
    } else if full_size {
        BandMode::Full
    } else if terminal.height > 2 {
        BandMode::OneLine
    } else {
        BandMode::Hidden
    }
}

pub(super) fn layout(
    terminal: Rect,
    body: Rect,
    state: &MonitorSnapshot,
    detail_height: u16,
    chosen_active_height: u16,
    drawer_open: bool,
) -> (BandMode, std::rc::Rc<[Rect]>) {
    let mode = band_mode(terminal, detail_height);
    let requested_cards = match mode {
        BandMode::Full => FULL_HEIGHT,
        BandMode::OneLine => 1,
        BandMode::Hidden => 0,
    };
    let card_height = requested_cards.min(body.height);
    let remaining = body.height.saturating_sub(card_height);
    let min_tables = ACTIVE_MIN + RECENT_MIN;
    let sessions_height = if detail_height > 0 {
        detail_height.min(remaining.saturating_sub(min_tables))
    } else {
        (state
            .sessions
            .len()
            .saturating_add(3)
            .min(u16::MAX as usize) as u16)
            .min(body.height * 30 / 100)
            .min(remaining)
    };
    let wants_drawer = drawer_open
        && detail_height == 0
        && terminal.width >= FULL_MIN_WIDTH
        && terminal.height >= FULL_MIN_HEIGHT;
    let space_after_sessions = remaining.saturating_sub(sessions_height);
    let drawer_height = if wants_drawer && space_after_sessions >= min_tables + drawer::HEIGHT {
        drawer::HEIGHT
    } else {
        0
    };
    let available = space_after_sessions.saturating_sub(drawer_height);
    let active_height = chosen_active_height
        .min(available.saturating_sub(RECENT_MIN))
        .max(ACTIVE_MIN.min(available));
    let rects = Layout::vertical([
        Constraint::Length(card_height),
        Constraint::Length(sessions_height),
        Constraint::Length(active_height),
        Constraint::Length(available.saturating_sub(active_height)),
        Constraint::Length(drawer_height),
    ])
    .split(body);
    (mode, rects)
}

pub(super) fn render(
    frame: &mut ratatui::Frame<'_>,
    area: Rect,
    mode: BandMode,
    state: &MonitorSnapshot,
    accounts: &accounts::Accounts,
    now: SystemTime,
    targets: &mut MouseTargets,
) {
    if area.height == 0 || area.width == 0 || mode == BandMode::Hidden {
        return;
    }
    let claude = accounts.claude_card(now);
    let codex = accounts.codex_card(state, now);
    let display = accounts.display();
    let now_secs = now.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
    match mode {
        BandMode::Full => {
            render_full(
                frame,
                area,
                state,
                &[
                    (CardKind::Claude, "anthropic", &claude),
                    (CardKind::Codex, "codex", &codex),
                ],
                display,
                now_secs,
                targets,
            );
        }
        BandMode::OneLine => {
            one_line::render_one_line(
                frame,
                area,
                state,
                &[(CardKind::Claude, &claude), (CardKind::Codex, &codex)],
                display,
                now_secs,
                targets,
            );
        }
        BandMode::Hidden => {}
    }
    super::monitor_selection::register_overview_cards(targets);
}

fn spans_width(spans: &[Span<'_>]) -> usize {
    spans
        .iter()
        .map(|span| cells::display_width(&span.content))
        .sum()
}

fn matches_provider(value: Option<&str>, provider: &str) -> bool {
    match provider {
        "anthropic" | "claude" => matches!(value, Some("anthropic" | "claude")),
        _ => value == Some(provider),
    }
}

fn traffic_line(state: &MonitorSnapshot, provider: &str) -> String {
    let active = state
        .active
        .iter()
        .filter(|r| matches_provider(r.provider.as_deref(), provider))
        .count();
    let queued = state
        .active
        .iter()
        .filter(|r| matches_provider(r.provider.as_deref(), provider) && r.queue_place.is_some())
        .count();
    let (wait, rate) = usage_stats::lane_stats(&state.recent, provider);
    let wait = wait.map_or_else(|| "-".to_owned(), |v| format!("{v:.1}s"));
    let rate = rate.map_or_else(|| "-".to_owned(), |v| format!("{v:.1}/s"));
    format!("{active} active {queued} queued {rate} wait {wait}")
}

fn button_spans(refreshing: bool, age: Option<(Duration, bool)>) -> Vec<Span<'static>> {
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

fn window_line(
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

fn render_full(
    frame: &mut ratatui::Frame<'_>,
    area: Rect,
    state: &MonitorSnapshot,
    plans: &[(CardKind, &str, &PlanCardData)],
    display: UsageDisplay,
    now_secs: u64,
    targets: &mut MouseTargets,
) {
    let other_width = OTHER_CARD_WIDTH.min(area.width);
    let plan_space = area.width.saturating_sub(other_width);
    let max_plans = usize::from(plan_space / MIN_PLAN_CARD_WIDTH);
    let shown_plans = plans.len().min(max_plans);
    let omitted_plans = plans.len().saturating_sub(shown_plans);

    let mut constraints = vec![Constraint::Fill(1); shown_plans];
    constraints.push(Constraint::Length(other_width));
    let rects = Layout::horizontal(constraints).split(area);

    for (index, &(kind, provider, card)) in plans.iter().take(shown_plans).enumerate() {
        let rect = rects[index];
        let inner_border_w = usize::from(rect.width.saturating_sub(2));
        let (right_spans, button_width) = match card.header_right {
            CardHeaderRight::Button { refreshing, age } => {
                let inner_btn = button_spans(refreshing, age);
                let btn_w = spans_width(&inner_btn);
                let mut wrapped = Vec::with_capacity(inner_btn.len() + 2);
                wrapped.push(Span::raw(" "));
                wrapped.extend(inner_btn);
                wrapped.push(Span::raw(" "));
                (wrapped, Some(btn_w))
            }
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
        let title_text = cells::ellipsize(&card.title, title_budget);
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
                targets.card_buttons.push(CardButtonTarget {
                    source: refresh_source,
                    area: Rect::new(x, rect.y, btn_w as u16, 1),
                });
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
        let fallbacks = match kind {
            CardKind::Claude => ["5h", "week"],
            _ => ["Primary", "Secondary"],
        };
        let (line0, line1) = match &card.content {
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
                    render_slot(&windows[0], fallbacks[0]),
                    render_slot(&windows[1], fallbacks[1]),
                )
            }
            CardContent::State { text, warning } => (
                Line::from(Span::styled(
                    cells::ellipsize(text, inner_w),
                    Style::default().fg(if *warning { YELLOW } else { DIM }),
                )),
                Line::default(),
            ),
        };
        let line2 = Line::from(Span::styled(
            cells::ellipsize(&traffic_line(state, provider), inner_w),
            Style::default().fg(DIM_WHITE),
        ));
        let line3 = card
            .extra_line
            .as_deref()
            .map_or_else(Line::default, |text| {
                Line::from(Span::styled(
                    cells::ellipsize(text, inner_w),
                    Style::default().fg(DIM),
                ))
            });
        frame.render_widget(
            Paragraph::new(vec![line0, line1, line2, line3])
                .style(Style::default().bg(PANEL_BG))
                .block(block),
            rect,
        );
        if !inner.is_empty() {
            targets.card_bodies.push(CardBodyTarget {
                card: kind,
                body: inner,
                border: rect,
            });
        }
    }

    render_connections_card(frame, rects[shown_plans], state, targets);
}

fn connections_values(state: &MonitorSnapshot) -> (String, String, String, String, String, String) {
    state.codex_connections.as_ref().map_or_else(
        || {
            (
                "-".into(),
                "-".into(),
                "-".into(),
                "-".into(),
                "-".into(),
                "-".into(),
            )
        },
        |c| {
            let total = c.websocket_reused.saturating_add(c.websocket_new);
            (
                c.queued_attempts.to_string(),
                c.handshakes_in_flight.to_string(),
                if c.handshake_spacing_ms == 0 {
                    "-".into()
                } else {
                    format!("{:.1}/s", 1000.0 / c.handshake_spacing_ms as f64)
                },
                if total == 0 {
                    "-".into()
                } else {
                    format!("{:.0}%", 100.0 * c.websocket_reused as f64 / total as f64)
                },
                c.http_fallbacks.to_string(),
                c.origin_403.to_string(),
            )
        },
    )
}

fn connections_short(state: &MonitorSnapshot) -> String {
    let (queue, _, _, reused, http, origin) = connections_values(state);
    let mut text = format!("queue {queue} reuse {reused}");
    if state
        .codex_connections
        .as_ref()
        .is_some_and(|c| c.http_fallbacks > 0)
    {
        text.push_str(&format!(" fallback {http}"));
    }
    if state
        .codex_connections
        .as_ref()
        .is_some_and(|c| c.origin_403 > 0)
    {
        text.push_str(&format!(" 403 {origin}"));
    }
    text
}

fn render_connections_card(
    frame: &mut ratatui::Frame<'_>,
    rect: Rect,
    state: &MonitorSnapshot,
    targets: &mut MouseTargets,
) {
    let (queue, flight, starts, reused, http, origin) = connections_values(state);
    let border_color = if state
        .codex_connections
        .as_ref()
        .is_some_and(|c| c.queued_attempts > 0)
    {
        YELLOW
    } else {
        SEPARATOR
    };
    let block = Block::default()
        .title(Line::from(vec![
            Span::raw(" "),
            Span::styled(
                "Connections",
                Style::default().fg(TEAL).add_modifier(Modifier::BOLD),
            ),
            Span::raw(" "),
        ]))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(border_color))
        .style(Style::default().bg(PANEL_BG));
    let inner = block.inner(rect);
    let inner_w = usize::from(inner.width);
    let lines = vec![
        Line::from(Span::styled(
            cells::ellipsize(&format!("queue {queue}  handshakes {flight}"), inner_w),
            Style::default().fg(DIM_WHITE),
        )),
        Line::from(Span::styled(
            cells::ellipsize(&format!("starts {starts}  reused {reused}"), inner_w),
            Style::default().fg(DIM_WHITE),
        )),
        Line::from(Span::styled(
            cells::ellipsize(
                &format!("HTTP fallbacks {http}  origin 403 {origin}"),
                inner_w,
            ),
            Style::default().fg(DIM_WHITE),
        )),
        Line::default(),
    ];
    frame.render_widget(
        Paragraph::new(lines)
            .style(Style::default().bg(PANEL_BG))
            .block(block),
        rect,
    );
    if !inner.is_empty() {
        targets.card_bodies.push(CardBodyTarget {
            card: CardKind::Connections,
            body: inner,
            border: rect,
        });
    }
}
