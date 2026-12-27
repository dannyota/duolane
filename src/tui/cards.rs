pub(in crate::tui) mod band;
pub(in crate::tui) mod one_line;

use self::band::{BandOtherCard, BandPlanCard, FULL_MIN_HEIGHT, FULL_MIN_WIDTH, OTHER_CARD_WIDTH};
use super::accounts::cards::PlanCardData;
use super::mouse::{CardBodyTarget, CardButtonTarget, CardKind, CardRefresh, MouseTargets};
use super::*;
use ratatui::text::{Line, Span};
use std::time::{SystemTime, UNIX_EPOCH};

const FULL_HEIGHT: u16 = 6;
const ACTIVE_MIN: u16 = 3;
const RECENT_MIN: u16 = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::tui) enum BandMode {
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
    let gemini = snapshot_has_gemini(state).then(|| accounts.gemini_card(now));
    let display = accounts.display();
    let now_secs = now.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
    let other_width = OTHER_CARD_WIDTH.min(area.width);
    let other_inner_w = usize::from(other_width.saturating_sub(2));
    let mut plans = vec![
        monitor_plan_card(state, CardKind::Claude, "anthropic", &claude),
        monitor_plan_card(state, CardKind::Codex, "codex", &codex),
    ];
    if let Some(card) = &gemini {
        plans.push(monitor_plan_card(state, CardKind::Gemini, "gemini", card));
    }
    let other = connections_card(state, other_inner_w);
    let band_targets = match mode {
        BandMode::Full => band::render_full_band(frame, area, &plans, other, display, now_secs),
        BandMode::OneLine => one_line::render_one_line_band(
            frame,
            area,
            &plans,
            other,
            display,
            now_secs,
            CardRefresh::All,
        ),
        BandMode::Hidden => return,
    };
    targets.one_line_band = band_targets.one_line_band;
    for (source, rect) in band_targets.buttons {
        targets
            .card_buttons
            .push(CardButtonTarget { source, area: rect });
    }
    for (card, body, border) in band_targets.plan_bodies {
        targets
            .card_bodies
            .push(CardBodyTarget { card, body, border });
    }
    if let Some((card, body, border)) = band_targets.other_body {
        targets
            .card_bodies
            .push(CardBodyTarget { card, body, border });
    }
    super::monitor_selection::register_overview_cards(targets);
}

fn monitor_plan_card<'a>(
    state: &MonitorSnapshot,
    kind: CardKind,
    provider: &str,
    card: &'a PlanCardData,
) -> BandPlanCard<'a, CardKind, CardRefresh> {
    let extra_lines = vec![
        (traffic_line(state, provider), DIM_WHITE),
        (card.extra_line.clone().unwrap_or_default(), DIM),
    ];
    BandPlanCard {
        id: kind,
        title: &card.title,
        lane: card.lane,
        decimals: card.decimals,
        window_fallbacks: match kind {
            CardKind::Claude => ["5h", "week"],
            CardKind::Gemini => ["5h", "week"],
            _ => ["Primary", "Secondary"],
        },
        header_right: &card.header_right,
        refresh_source: card.refresh_source.clone(),
        content: &card.content,
        extra_lines,
    }
}

fn snapshot_has_gemini(state: &MonitorSnapshot) -> bool {
    state
        .active
        .iter()
        .any(|request| request.provider.as_deref() == Some("gemini"))
        || state
            .recent
            .iter()
            .any(|request| request.provider.as_deref() == Some("gemini"))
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

fn connections_card(state: &MonitorSnapshot, inner_w: usize) -> BandOtherCard<'static, CardKind> {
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
    BandOtherCard {
        id: CardKind::Connections,
        title: "Connections",
        border_color,
        lines,
        short_spans: vec![Span::styled(
            connections_short(state),
            Style::default().fg(DIM_WHITE),
        )],
    }
}
