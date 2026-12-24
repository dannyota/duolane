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

fn reset_time(window: Option<LiveAgyWindow>) -> Option<SystemTime> {
    window?.reset_at.filter(|time| *time != UNIX_EPOCH)
}

fn agy_pace(
    window: Option<LiveAgyWindow>,
    length_secs: u64,
    now: SystemTime,
) -> Option<usage_limits::pace::PaceWindow> {
    let reset_secs = reset_time(window)?
        .duration_since(UNIX_EPOCH)
        .ok()?
        .as_secs();
    let now_secs = now.duration_since(UNIX_EPOCH).ok()?.as_secs();
    (length_secs > 0 && reset_secs > 0 && reset_secs > now_secs).then_some(
        usage_limits::pace::PaceWindow {
            length_secs,
            reset_at: reset_secs,
            now: now_secs,
        },
    )
}

fn window_line(
    label: &str,
    window: Option<LiveAgyWindow>,
    length_secs: u64,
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
        agy_pace(window, length_secs, now),
    ));
    let reset = match (window, reset_time(window)) {
        (None, _) => "Unknown".to_owned(),
        (Some(_), None) => "-".to_owned(),
        (Some(_), Some(time)) => {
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
    length_secs: u64,
    now: SystemTime,
    display: usage_limits::display::UsageDisplay,
) -> CompactWindow {
    CompactWindow {
        label: label.to_owned(),
        used_percent: window.map(|value| value.used_percent),
        lane: TEAL,
        decimals: true,
        display,
        pace: agy_pace(window, length_secs, now),
        reset: reset_time(window).map(|time| {
            time.duration_since(UNIX_EPOCH)
                .map(|duration| duration.as_secs().max(1))
                .unwrap_or(1)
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
                usage_limits::pace::FIVE_HOUR_SECONDS,
                now,
                zone.clone(),
                display,
            ));
            lines.push(window_line(
                "weekly",
                group.weekly,
                usage_limits::pace::SEVEN_DAY_SECONDS,
                now,
                zone.clone(),
                display,
            ));
        }
    }
    lines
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
        two_lines.push(Line::styled(
            cells::ellipsize(&group.name, usize::from(inner.width)),
            name_style,
        ));
        two_lines.push(usage_limits::compact_line(
            "",
            Style::default(),
            [
                compact_window(
                    "5h",
                    group.five_hour,
                    usage_limits::pace::FIVE_HOUR_SECONDS,
                    now,
                    display,
                ),
                compact_window(
                    "weekly",
                    group.weekly,
                    usage_limits::pace::SEVEN_DAY_SECONDS,
                    now,
                    display,
                ),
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
            compact.push(usage_limits::compact_line(
                &group.name,
                name_style,
                [
                    compact_window(
                        "5h",
                        group.five_hour,
                        usage_limits::pace::FIVE_HOUR_SECONDS,
                        now,
                        display,
                    ),
                    compact_window(
                        "weekly",
                        group.weekly,
                        usage_limits::pace::SEVEN_DAY_SECONDS,
                        now,
                        display,
                    ),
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

#[cfg(test)]
#[path = "agy_usage_render_tests.rs"]
mod render_tests;
