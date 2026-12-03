use super::usage_limits::{self, CompactWindow};
use super::{DIM_WHITE, SELECTED_BG, TEAL, WHITE, YELLOW, cells};
use crate::agy::live_usage::{LiveAgyUsage, LiveAgyWindow};
use jiff::tz::TimeZone;
use ratatui::{
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Paragraph, Wrap},
};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[derive(Clone, Debug)]
pub(super) enum AgyPaneView {
    Fresh(LiveAgyUsage, SystemTime),
    Refreshing,
    Stale(Duration),
    Failed(&'static str),
    Unknown,
}

fn state_line(view: &AgyPaneView, now: SystemTime) -> Line<'static> {
    match view {
        AgyPaneView::Fresh(_, observed) => {
            let age = now.duration_since(*observed).unwrap_or_default();
            Line::from(format!(
                "Last reported: {} ago",
                cells::format_duration(age)
            ))
        }
        AgyPaneView::Refreshing => Line::styled("refreshing", Style::default().fg(DIM_WHITE)),
        AgyPaneView::Stale(age) => Line::styled(
            format!("stale {}", cells::format_duration(*age)),
            Style::default().fg(YELLOW),
        ),
        AgyPaneView::Failed(reason) => Line::styled(
            format!("unknown · {reason}"),
            Style::default().fg(DIM_WHITE),
        ),
        AgyPaneView::Unknown => Line::styled("Unknown", Style::default().fg(DIM_WHITE)),
    }
}

fn window_line(
    label: &str,
    window: Option<LiveAgyWindow>,
    now: SystemTime,
    zone: TimeZone,
    display: usage_limits::display::UsageDisplay,
) -> Line<'static> {
    let mut spans = vec![Span::raw(format!("  {label:<6} "))];
    spans.extend(usage_limits::bar(
        window.map(|value| value.used_percent),
        TEAL,
        true,
        display,
    ));
    let reset = match window {
        None => "Unknown".to_owned(),
        Some(LiveAgyWindow { reset_at: None, .. }) => "-".to_owned(),
        Some(LiveAgyWindow {
            reset_at: Some(time),
            ..
        }) => {
            let date = cells::format_system_time_in_zone(time, zone);
            match time.duration_since(now) {
                Ok(left) => format!("{date} (in {})", cells::format_duration(left)),
                Err(_) => format!("{date} (passed)"),
            }
        }
    };
    spans.push(Span::raw(format!("  reset {reset}")));
    Line::from(spans)
}

fn compact_window(
    label: &str,
    window: Option<LiveAgyWindow>,
    line: Line<'static>,
) -> CompactWindow {
    CompactWindow {
        label: label.to_owned(),
        line,
        reset: window.and_then(|value| {
            value.reset_at.map(|time| {
                time.duration_since(UNIX_EPOCH)
                    .map(|duration| duration.as_secs().max(1))
                    .unwrap_or(1)
            })
        }),
    }
}

fn full_lines(
    view: &AgyPaneView,
    now: SystemTime,
    zone: TimeZone,
    display: usage_limits::display::UsageDisplay,
) -> Vec<Line<'static>> {
    let mut lines = vec![state_line(view, now)];
    if let AgyPaneView::Fresh(usage, _) = view {
        let name_style = Style::default().fg(WHITE).add_modifier(Modifier::BOLD);
        for group in &usage.groups {
            lines.push(Line::styled(group.name.clone(), name_style));
            lines.push(window_line(
                "5h",
                group.five_hour,
                now,
                zone.clone(),
                display,
            ));
            lines.push(window_line(
                "weekly",
                group.weekly,
                now,
                zone.clone(),
                display,
            ));
        }
    }
    lines
}

pub(super) fn needed_height(
    width: u16,
    view: &AgyPaneView,
    now: SystemTime,
    zone: TimeZone,
    display: usage_limits::display::UsageDisplay,
) -> u16 {
    match view {
        AgyPaneView::Fresh(..) => {
            let inner_width = width.saturating_sub(2);
            let lines = full_lines(view, now, zone, display);
            usage_limits::wrapped_height(&lines, inner_width)
                .max(1)
                .saturating_add(2)
        }
        AgyPaneView::Refreshing
        | AgyPaneView::Stale(_)
        | AgyPaneView::Failed(_)
        | AgyPaneView::Unknown => 3,
    }
}

pub(super) fn render(
    frame: &mut ratatui::Frame<'_>,
    area: Rect,
    view: &AgyPaneView,
    now: SystemTime,
    zone: TimeZone,
    display: usage_limits::display::UsageDisplay,
    focused: bool,
) {
    let title = if matches!(view, AgyPaneView::Stale(_)) {
        " Stale Antigravity plan "
    } else {
        " Antigravity plan "
    };
    let block = Block::default()
        .title(title)
        .title_style(if focused {
            Style::default()
                .fg(WHITE)
                .bg(SELECTED_BG)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(DIM_WHITE)
        })
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .style(Style::default().fg(DIM_WHITE));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let AgyPaneView::Fresh(usage, _) = view else {
        frame.render_widget(
            Paragraph::new(vec![state_line(view, now)]).wrap(Wrap { trim: false }),
            inner,
        );
        return;
    };
    let full = full_lines(view, now, zone.clone(), display);
    if usage_limits::wrapped_height(&full, inner.width) <= inner.height {
        frame.render_widget(Paragraph::new(full).wrap(Wrap { trim: false }), inner);
        return;
    }
    let seconds = now.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
    let name_style = Style::default().fg(WHITE).add_modifier(Modifier::BOLD);
    let mut two_lines = vec![state_line(view, now)];
    for group in &usage.groups {
        let five = window_line("5h", group.five_hour, now, zone.clone(), display);
        let week = window_line("weekly", group.weekly, now, zone.clone(), display);
        two_lines.push(Line::styled(
            cells::ellipsize(&group.name, usize::from(inner.width)),
            name_style,
        ));
        two_lines.push(usage_limits::compact_line(
            "",
            Style::default(),
            [
                compact_window("5h", group.five_hour, five),
                compact_window("weekly", group.weekly, week),
            ],
            usize::from(inner.width),
            seconds,
        ));
    }
    if two_lines.len() <= usize::from(inner.height)
        && usage_limits::wrapped_height(&two_lines, inner.width) <= inner.height
    {
        frame.render_widget(Paragraph::new(two_lines).wrap(Wrap { trim: false }), inner);
        return;
    }
    let mut compact = if inner.height <= 2 {
        Vec::new()
    } else {
        vec![state_line(view, now)]
    };
    let available = usize::from(inner.height).saturating_sub(compact.len());
    if available > 0 {
        let overflow = usage.groups.len() > available;
        let shown = if overflow {
            available.saturating_sub(1)
        } else {
            usage.groups.len()
        };
        for group in usage.groups.iter().take(shown) {
            let five = window_line("5h", group.five_hour, now, zone.clone(), display);
            let week = window_line("weekly", group.weekly, now, zone.clone(), display);
            compact.push(usage_limits::compact_line(
                &group.name,
                name_style,
                [
                    compact_window("5h", group.five_hour, five),
                    compact_window("weekly", group.weekly, week),
                ],
                usize::from(inner.width),
                seconds,
            ));
        }
        if overflow {
            let omitted = usage.groups.len() - shown;
            compact.push(Line::styled(
                format!("… {omitted} more"),
                Style::default().fg(DIM_WHITE),
            ));
        }
    }
    frame.render_widget(Paragraph::new(compact), inner);
}
