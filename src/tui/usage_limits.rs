use super::*;

pub(super) mod display;
pub(in crate::tui) mod pace;
use ratatui::text::{Line, Span};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub(in crate::tui) fn bar_color(used: f64, lane: Color) -> Color {
    if used >= 80.0 {
        RED
    } else if used >= 50.0 {
        YELLOW
    } else {
        lane
    }
}

pub(super) fn bar(
    value: Option<f64>,
    lane: Color,
    decimals: bool,
    display: display::UsageDisplay,
    pace: Option<pace::PaceWindow>,
) -> Vec<Span<'static>> {
    let Some(raw) = value.filter(|v| v.is_finite() && (0.0..=100.0).contains(v)) else {
        return vec![Span::raw("Unknown")];
    };
    let used = pace::round_displayed(raw, decimals);
    let color = bar_color(used, lane);
    let rendered = pace::pace_bar(used, display, 10, pace);
    let (shown, word) = if display.is_left() {
        (display.shown_f64(used), " left")
    } else {
        (used, "")
    };
    let mut spans = rendered.bar_spans(Style::default(), color);
    spans.push(Span::raw(if decimals {
        format!(" {shown:.1}%{word}")
    } else {
        format!(" {shown:.0}%{word}")
    }));
    spans.extend(rendered.mark_spans(Style::default(), color));
    spans
}

fn line_width(line: &Line<'_>) -> usize {
    line.spans
        .iter()
        .map(|span| cells::display_width(&span.content))
        .sum()
}

#[cfg(unix)]
pub(super) fn claude_fit(
    label: &str,
    limits: Option<&crate::claude_accounts::limits::Limits>,
    length: u64,
    now: u64,
    display: display::UsageDisplay,
    max_width: usize,
) -> Line<'static> {
    let window = limits.and_then(|limits| {
        if length == 18_000 {
            limits.five_hour.as_ref()
        } else {
            limits.seven_day.as_ref()
        }
    });
    let valid = window.filter(|w| w.used.is_finite() && (0.0..=100.0).contains(&w.used));
    let value = valid.zip(limits).map(|(w, l)| {
        crate::claude_accounts::roster::percent(w, l.observed_at, length, now) as f64
    });
    let mut spans = vec![Span::raw(format!("  {label:<5} "))];
    spans.extend(bar(value, PURPLE, false, display, None));
    let reset = valid
        .and_then(|w| w.resets_at)
        .filter(|v| *v > now)
        .map(|v| crate::claude_accounts::roster::span(v - now))
        .unwrap_or_else(|| "Unknown".into());
    let base: usize = spans
        .iter()
        .map(|span| cells::display_width(&span.content))
        .sum();
    let labeled = format!("  reset {reset}");
    let suffix = if !display.is_left() || base + cells::display_width(&labeled) <= max_width {
        labeled
    } else {
        format!("  {reset}")
    };
    spans.push(Span::raw(suffix));
    Line::from(spans)
}

#[cfg(not(unix))]
pub(super) fn claude_fit(
    label: &str,
    _: Option<&crate::claude_accounts::limits::Limits>,
    _: u64,
    _: u64,
    _: display::UsageDisplay,
    _: usize,
) -> Line<'static> {
    Line::from(format!("  {label:<5} Unknown"))
}

pub(super) fn codex_label(
    label: &str,
    window: Option<&crate::monitor::CodexQuotaWindow>,
) -> String {
    match window.and_then(|w| w.window_minutes) {
        Some(300) => "5h".to_owned(),
        Some(10080) => "week".to_owned(),
        Some(n) if (1..=525_600_000).contains(&n) => format!("{label} ({n}m)"),
        _ => label.to_owned(),
    }
}

pub(super) fn codex_pace(
    window: Option<&crate::monitor::CodexQuotaWindow>,
    now: SystemTime,
) -> Option<pace::PaceWindow> {
    let window = window?;
    let minutes = window
        .window_minutes
        .filter(|n| (1..=525_600_000).contains(n))?;
    let length_secs = minutes.checked_mul(60)?;
    let reset_at = window
        .reset_at
        .filter(|v| (1..=253_402_300_799).contains(v))?;
    let now_secs = now.duration_since(UNIX_EPOCH).ok()?.as_secs();
    (reset_at > now_secs).then_some(pace::PaceWindow {
        length_secs,
        reset_at,
        now: now_secs,
    })
}

fn codex_line(
    label: &str,
    window: Option<&crate::monitor::CodexQuotaWindow>,
    now: SystemTime,
    zone: jiff::tz::TimeZone,
    display: display::UsageDisplay,
    pace: Option<pace::PaceWindow>,
    reset_label: bool,
) -> Line<'static> {
    let label = codex_label(label, window);
    let mut spans = vec![Span::raw(format!("  {label:<9} "))];
    spans.extend(bar(
        window.and_then(|w| w.used_percent),
        TEAL,
        true,
        display,
        pace,
    ));
    let reset = window
        .and_then(|w| w.reset_at)
        .filter(|v| (1..=253_402_300_799).contains(v))
        .and_then(|v| UNIX_EPOCH.checked_add(Duration::from_secs(v)))
        .map(|time| {
            let date = cells::format_system_time_in_zone(time, zone.clone());
            match time.duration_since(now) {
                Ok(left) => format!("{date} (in {})", cells::format_duration(left)),
                Err(_) => format!("{date} (passed)"),
            }
        })
        .unwrap_or_else(|| "Unknown".into());
    spans.push(Span::raw(if reset_label {
        format!("  reset {reset}")
    } else {
        format!("  {reset}")
    }));
    Line::from(spans)
}

pub(super) fn codex_in_zone(
    label: &str,
    window: Option<&crate::monitor::CodexQuotaWindow>,
    now: SystemTime,
    zone: jiff::tz::TimeZone,
    display: display::UsageDisplay,
) -> Line<'static> {
    codex_line(
        label,
        window,
        now,
        zone,
        display,
        codex_pace(window, now),
        true,
    )
}

pub(super) fn codex_overview(
    label: &str,
    window: Option<&crate::monitor::CodexQuotaWindow>,
    now: SystemTime,
    zone: jiff::tz::TimeZone,
    display: display::UsageDisplay,
    max_width: usize,
) -> Line<'static> {
    let full = codex_line(label, window, now, zone.clone(), display, None, true);
    if !display.is_left() || line_width(&full) <= max_width {
        return full;
    }
    codex_line(label, window, now, zone, display, None, false)
}

#[cfg(unix)]
fn relative_span(seconds: u64) -> String {
    crate::claude_accounts::roster::span(seconds)
}

#[cfg(not(unix))]
fn relative_span(seconds: u64) -> String {
    match seconds {
        0..60 => "<1m".into(),
        60..3600 => format!("{}m", seconds / 60),
        3600..86400 => format!("{}h{}m", seconds / 3600, seconds % 3600 / 60),
        _ => format!("{}d{}h", seconds / 86400, seconds % 86400 / 3600),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum QuotaLayout {
    Full,
    TwoLines,
    OneLine,
}

pub(super) fn quota_layout(full_height: u16, available_height: u16) -> QuotaLayout {
    if full_height <= available_height {
        QuotaLayout::Full
    } else if available_height >= 2 {
        QuotaLayout::TwoLines
    } else {
        QuotaLayout::OneLine
    }
}

pub(super) struct CompactWindow {
    pub label: String,
    pub used_percent: Option<f64>,
    pub lane: Color,
    pub decimals: bool,
    pub display: display::UsageDisplay,
    pub pace: Option<pace::PaceWindow>,
    pub reset: Option<u64>,
}

struct CompactPart {
    leading_space: bool,
    label: String,
    value: String,
    marks: Vec<Span<'static>>,
    reset: String,
    bar: Vec<Span<'static>>,
}

impl CompactPart {
    fn width(&self) -> usize {
        usize::from(self.leading_space)
            + cells::display_width(&self.label)
            + 1
            + cells::display_width(&self.value)
            + self
                .marks
                .iter()
                .map(|span| cells::display_width(&span.content))
                .sum::<usize>()
            + 1
            + cells::display_width(&self.reset)
    }
}

pub(super) fn compact_line(
    name: &str,
    style: Style,
    windows: impl IntoIterator<Item = CompactWindow>,
    width: usize,
    now: u64,
) -> Line<'static> {
    let mut parts: Vec<CompactPart> = windows
        .into_iter()
        .map(|window| {
            let (value, marks, bar) = match window
                .used_percent
                .filter(|v| v.is_finite() && (0.0..=100.0).contains(v))
            {
                Some(raw) => {
                    let used = pace::round_displayed(raw, window.decimals);
                    let color = bar_color(used, window.lane);
                    let rendered = pace::pace_bar(used, window.display, 4, window.pace);
                    let (shown, word) = if window.display.is_left() {
                        (window.display.shown_f64(used), " left")
                    } else {
                        (used, "")
                    };
                    let value = if window.decimals {
                        format!("{shown:.1}%{word}")
                    } else {
                        format!("{shown:.0}%{word}")
                    };
                    (
                        value,
                        rendered.mark_spans(Style::default(), color),
                        rendered.bar_spans(Style::default(), color),
                    )
                }
                None => ("Unknown".into(), Vec::new(), Vec::new()),
            };
            let reset = window
                .reset
                .filter(|v| (1..=253_402_300_799).contains(v))
                .map(|v| {
                    if v <= now {
                        "passed".into()
                    } else {
                        relative_span(v - now)
                    }
                })
                .unwrap_or_else(|| "-".into());
            CompactPart {
                leading_space: true,
                label: window.label,
                value,
                marks,
                reset,
                bar,
            }
        })
        .collect();
    let mut required: usize = parts.iter().map(CompactPart::width).sum();
    let name_width = cells::display_width(name);
    if required > width || (name_width > 0 && width.saturating_sub(required) < name_width.min(2)) {
        for part in &mut parts {
            if part.label == "weekly" {
                part.label = "week".into();
            }
        }
        required = parts.iter().map(CompactPart::width).sum();
    }
    if name.is_empty() && parts.len() == 2 && required > width {
        for (part, (long, short)) in parts.iter_mut().zip([("Primary", "P"), ("Secondary", "S")]) {
            if part.label == long {
                part.label = short.into();
            }
        }
        required = parts.iter().map(CompactPart::width).sum();
    }
    let available = width.saturating_sub(required).min(name_width);
    if available == 0
        && required > width
        && let Some(first) = parts.first_mut()
        && first.leading_space
    {
        first.leading_space = false;
        required = parts.iter().map(CompactPart::width).sum();
    }
    let mut result = vec![Span::styled(cells::ellipsize(name, available), style)];
    let bars_width = parts.len().saturating_mul(5);
    let add_bars = available == name_width
        && !parts.is_empty()
        && width.saturating_sub(required.saturating_add(available)) >= bars_width
        && parts.iter().all(|part| !part.bar.is_empty());
    for part in parts {
        let lead = if part.leading_space { " " } else { "" };
        result.push(Span::raw(format!("{lead}{} {}", part.label, part.value)));
        result.extend(part.marks);
        result.push(Span::raw(format!(" {}", part.reset)));
        if add_bars {
            result.push(Span::raw(" "));
            result.extend(part.bar);
        }
    }
    Line::from(result)
}

pub(super) fn wrapped_height(lines: &[Line<'_>], width: u16) -> u16 {
    use ratatui::{
        buffer::Buffer,
        layout::Rect,
        widgets::{Paragraph, Widget, Wrap},
    };
    if width == 0 {
        return u16::MAX;
    }
    let height = u16::try_from(lines.len())
        .unwrap_or(u16::MAX)
        .saturating_mul(8)
        .clamp(64, 512);
    let area = Rect::new(0, 0, width, height);
    let mut buffer = Buffer::empty(area);
    Paragraph::new(lines.to_vec())
        .wrap(Wrap { trim: false })
        .render(area, &mut buffer);
    (0..area.height)
        .rev()
        .find(|y| (0..width).any(|x| buffer[(x, *y)].symbol() != " "))
        .map_or(0, |y| y + 1)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn compact_reset_distinguishes_past_and_future() {
        let window = |reset| CompactWindow {
            label: "5h".into(),
            used_percent: Some(42.0),
            lane: TEAL,
            decimals: true,
            display: display::UsageDisplay::Used,
            pace: (reset > 100).then_some(pace::PaceWindow {
                length_secs: pace::FIVE_HOUR_SECONDS,
                reset_at: reset,
                now: 100,
            }),
            reset: Some(reset),
        };
        let line =
            compact_line("", Style::default(), [window(99), window(101)], 80, 100).to_string();
        assert!(
            line.contains("42.0% passed") && line.contains("42.0% <1m"),
            "{line}"
        );
    }
    #[test]
    fn bar_thresholds_and_invalid_values() {
        for (value, expected) in [(49.0, TEAL), (50.0, YELLOW), (79.0, YELLOW), (80.0, RED)] {
            assert_eq!(
                bar(Some(value), TEAL, true, display::UsageDisplay::Used, None)[0]
                    .style
                    .fg,
                Some(expected)
            );
            let left = bar(Some(value), TEAL, true, display::UsageDisplay::Left, None);
            assert_eq!(left[0].style.fg, Some(expected));
            assert!(left[2].content.ends_with("% left"));
            assert_eq!(
                left[0].content.chars().count(),
                ((100.0 - value) / 10.0).round() as usize
            );
        }
        assert_eq!(
            bar(Some(101.0), TEAL, true, display::UsageDisplay::Used, None)[0].content,
            "Unknown"
        );
    }

    #[test]
    fn compact_line_shrinks_name_and_weekly_label_to_fit_width() {
        let now = 1_800_000_000;
        let five_reset = now + 10 * 3600 + 59 * 60;
        let week_reset = now + 23 * 3600 + 59 * 60;
        let make = |label: &str, reset| CompactWindow {
            label: label.into(),
            used_percent: Some(100.0),
            lane: TEAL,
            decimals: true,
            display: display::UsageDisplay::Used,
            pace: Some(pace::PaceWindow {
                length_secs: pace::FIVE_HOUR_SECONDS,
                reset_at: reset,
                now,
            }),
            reset: Some(reset),
        };
        for width in [54, 50, 42] {
            let line = compact_line(
                "Claude and GPT models",
                Style::default(),
                [make("5h", five_reset), make("weekly", week_reset)],
                width,
                now,
            )
            .to_string();
            assert!(
                cells::display_width(&line) <= width,
                "width {width}: {line}"
            );
            assert!(
                line.contains("10h59m") && line.contains("23h59m"),
                "width {width}: {line}"
            );
            if width == 42 {
                assert!(line.contains("week 100.0% ! 23h59m"), "{line}");
                assert!(line.starts_with("C…"), "{line}");
            }
        }
        let unnamed = compact_line(
            "",
            Style::default(),
            [make("5h", five_reset), make("weekly", week_reset)],
            40,
            now,
        )
        .to_string();
        assert!(cells::display_width(&unnamed) <= 40, "{unnamed}");
        assert!(unnamed.contains("week 100.0% ! 23h59m"), "{unnamed}");
    }

    #[test]
    fn wrapped_height_counts_beyond_64_rows_for_tall_narrow_panes() {
        let lines = vec![Line::from("a".repeat(40)); 25];
        assert_eq!(wrapped_height(&lines, 10), 100);
    }
}
