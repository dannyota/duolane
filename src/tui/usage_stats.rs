use super::*;
use crate::monitor::{Throughput, snapshot::CompletedSnapshot};
use ratatui::{
    text::{Line, Span},
    widgets::{Cell, Row, Table},
};
use std::collections::BTreeMap;

#[derive(Default)]
struct Group {
    count: usize,
    waits: Vec<f64>,
    generations: Vec<f64>,
    outputs: Vec<f64>,
    rate_tokens: f64,
    rate_seconds: f64,
}

fn median(values: &mut [f64]) -> Option<f64> {
    values.sort_by(f64::total_cmp);
    let n = values.len();
    if n == 0 {
        None
    } else if n % 2 == 1 {
        Some(values[n / 2])
    } else {
        Some((values[n / 2 - 1] + values[n / 2]) / 2.0)
    }
}

type GroupKey = (Option<String>, Option<String>, Option<String>);

fn groups(recent: &[CompletedSnapshot]) -> Vec<(GroupKey, Group)> {
    let mut groups = BTreeMap::<GroupKey, Group>::new();
    for row in recent {
        let key = (row.provider.clone(), row.model.clone(), row.effort.clone());
        let group = groups.entry(key).or_default();
        group.count += 1;
        if let Some(wait) = row
            .first_upstream_event_at
            .and_then(|started| started.duration_since(row.started_at).ok())
        {
            group.waits.push(wait.as_secs_f64());
        }
        if let Some(generation) = row.generation_duration {
            group.generations.push(generation.as_secs_f64());
        }
        if let Some(output) = row.output_tokens {
            group.outputs.push(output as f64);
        }
        if let (Throughput::TokensPerSecond(rate), Some(duration)) =
            (row.rate(), row.generation_duration)
        {
            let seconds = duration.as_secs_f64();
            if rate.is_finite() && rate >= 0.0 && seconds > 0.0 {
                group.rate_tokens += rate * seconds;
                group.rate_seconds += seconds;
            }
        }
    }
    let mut groups: Vec<_> = groups.into_iter().collect();
    groups.sort_by(|a, b| {
        a.0.0
            .cmp(&b.0.0)
            .then_with(|| b.1.count.cmp(&a.1.count))
            .then_with(|| a.0.cmp(&b.0))
    });
    groups
}

pub(super) fn lane_stats(
    recent: &[CompletedSnapshot],
    provider: &str,
) -> (Option<f64>, Option<f64>) {
    let matches_provider = |value: Option<&str>| match provider {
        "anthropic" | "claude" => matches!(value, Some("anthropic" | "claude")),
        _ => value == Some(provider),
    };
    let rows: Vec<_> = recent
        .iter()
        .filter(|r| matches_provider(r.provider.as_deref()))
        .cloned()
        .collect();
    let mut groups = groups(&rows);
    let mut waits: Vec<_> = groups
        .iter_mut()
        .flat_map(|(_, group)| std::mem::take(&mut group.waits))
        .collect();
    let tokens: f64 = groups.iter().map(|(_, group)| group.rate_tokens).sum();
    let seconds: f64 = groups.iter().map(|(_, group)| group.rate_seconds).sum();
    (
        median(&mut waits),
        (seconds > 0.0).then_some(tokens / seconds),
    )
}

fn number(value: Option<f64>, suffix: &str) -> String {
    value
        .map(|n| format!("{n:.1}{suffix}"))
        .unwrap_or_else(|| "-".into())
}

pub(super) fn layout(
    area: Rect,
    state: &MonitorSnapshot,
    accounts: &super::accounts::Accounts,
    now: std::time::SystemTime,
    zone: jiff::tz::TimeZone,
) -> [Rect; 3] {
    let top = accounts
        .needed_height(area, state, now, zone)
        .min(if accounts.local {
            area.height / 3 * 2
        } else {
            area.height / 2
        });
    let remaining = area.height.saturating_sub(top);
    let speed_rows = groups(&state.recent).len();
    let token_rows = state.sessions.len();
    let total = speed_rows + token_rows;
    let mut speed = (usize::from(remaining) * speed_rows)
        .checked_div(total)
        .map_or(remaining / 2, |height| height as u16);
    if remaining >= 8 {
        speed = speed.clamp(4, remaining - 4);
    }
    [
        Rect::new(area.x, area.y, area.width, top),
        Rect::new(area.x, area.y + top, area.width, speed),
        Rect::new(area.x, area.y + top + speed, area.width, remaining - speed),
    ]
}

fn fit_width<'a>(values: impl Iterator<Item = Option<&'a str>>, cap: u16) -> u16 {
    let longest = values
        .map(|value| cells::display_width(value.unwrap_or("-")))
        .max()
        .unwrap_or(0)
        .max(7);
    longest.min(usize::from(cap)) as u16
}

fn model_cap(pane: u16) -> u16 {
    if pane >= 100 {
        layout::MODEL_WIDE_WIDTH
    } else {
        14
    }
}

fn fit_rows<'a>(mut rows: Vec<Row<'a>>, height: u16) -> (Vec<Row<'a>>, Option<String>) {
    let capacity = usize::from(height.saturating_sub(3));
    if rows.len() > capacity && capacity > 0 {
        let omitted = rows.len() - (capacity - 1);
        rows.truncate(capacity - 1);
        return (rows, Some(format!("… {omitted} more")));
    }
    (rows, None)
}

pub(super) fn render(
    frame: &mut ratatui::Frame<'_>,
    speed: Rect,
    tokens: Rect,
    state: &MonitorSnapshot,
    recent: &[CompletedSnapshot],
) {
    let groups = groups(recent);
    let speed_model = fit_width(
        groups.iter().map(|((_, model, _), _)| model.as_deref()),
        model_cap(speed.width),
    );
    let speed_fixed = 6 + speed_model + 6 + 4 + 6 + 6 + 6 + 11 + 8 + 2;
    let rows = groups
        .into_iter()
        .map(|((lane, model, effort), mut group)| {
            let wait = median(&mut group.waits);
            let generation = median(&mut group.generations);
            let output = median(&mut group.outputs);
            let rate = (group.rate_seconds > 0.0).then_some(group.rate_tokens / group.rate_seconds);
            let width = usize::from(speed.width.saturating_sub(speed_fixed));
            let waits = wait.map_or(0, |n| (n * 2.0).round().min(width as f64) as usize);
            let generation_cells = generation.map_or(0, |n| {
                (n * 2.0).round().min(width.saturating_sub(waits) as f64) as usize
            });
            Row::new(vec![
                Cell::from(if lane.as_deref() == Some("anthropic") {
                    "claude".into()
                } else {
                    lane.as_deref()
                        .unwrap_or("-")
                        .chars()
                        .filter(|c| !c.is_control())
                        .collect::<String>()
                }),
                Cell::from(
                    model
                        .as_deref()
                        .unwrap_or("-")
                        .chars()
                        .filter(|c| !c.is_control())
                        .collect::<String>(),
                ),
                Cell::from(
                    effort
                        .as_deref()
                        .unwrap_or("-")
                        .chars()
                        .filter(|c| !c.is_control())
                        .collect::<String>(),
                ),
                Cell::from(group.count.to_string()),
                Cell::from(number(wait, "s")),
                Cell::from(number(generation, "s")),
                Cell::from(number(output, "")),
                Cell::from(number(rate, " tok/s")),
                Cell::from(Line::from(vec![
                    Span::styled("░".repeat(waits), Style::default().fg(YELLOW)),
                    Span::styled("█".repeat(generation_cells), Style::default().fg(GREEN)),
                ])),
            ])
        })
        .collect();
    let (rows, omitted) = fit_rows(rows, speed.height);
    let table = Table::new(
        rows,
        [
            Constraint::Length(6),
            Constraint::Length(speed_model),
            Constraint::Length(6),
            Constraint::Length(4),
            Constraint::Length(6),
            Constraint::Length(6),
            Constraint::Length(6),
            Constraint::Length(11),
            Constraint::Fill(1),
        ],
    )
    .header(
        Row::new([
            "Lane", "Model", "Effort", "Reqs", "Wait", "Gen", "Out", "Rate", "Time",
        ])
        .style(Style::default().fg(TEAL)),
    )
    .block(cells::panel("Speed by model", false));
    frame.render_widget(table, speed);
    if let Some(text) = omitted {
        frame.render_widget(
            Paragraph::new(text),
            Rect::new(
                speed.x + 1,
                speed.bottom() - 2,
                speed.width.saturating_sub(2),
                1,
            ),
        );
    }
    let mut sessions: Vec<_> = state.sessions.iter().collect();
    sessions.sort_by_key(|row| std::cmp::Reverse(row.output_tokens));
    let total: u128 = sessions
        .iter()
        .map(|row| u128::from(row.output_tokens))
        .sum();
    let token_project = fit_width(
        sessions.iter().map(|row| row.project.as_deref()),
        if tokens.width >= 100 { 24 } else { 14 },
    );
    let token_model = fit_width(
        sessions.iter().map(|row| row.model.as_deref()),
        model_cap(tokens.width),
    );
    let token_fixed = token_project + 8 + 6 + token_model + 7 + 7 + 6 + 7 + 2;
    let rows = sessions
        .into_iter()
        .map(|row| {
            let share = if total == 0 {
                0.0
            } else {
                row.output_tokens as f64 * 100.0 / total as f64
            };
            let width = usize::from(tokens.width.saturating_sub(token_fixed));
            let bars = ((share / 100.0) * width as f64).round() as usize;
            Row::new(vec![
                row.project.clone().unwrap_or_else(|| "-".into()),
                row.label(),
                row.provider.clone().unwrap_or_else(|| "-".into()),
                row.model.clone().unwrap_or_else(|| "-".into()),
                cells::compact_tokens(row.input_tokens),
                cells::compact_tokens(row.output_tokens),
                format!("{share:.1}%"),
                "█".repeat(bars),
            ])
        })
        .collect();
    let (rows, omitted) = fit_rows(rows, tokens.height);
    let table = Table::new(
        rows,
        [
            Constraint::Length(token_project),
            Constraint::Length(8),
            Constraint::Length(6),
            Constraint::Length(token_model),
            Constraint::Length(7),
            Constraint::Length(7),
            Constraint::Length(6),
            Constraint::Fill(1),
        ],
    )
    .header(
        Row::new([
            "Project",
            "ID",
            "Lane",
            "Model",
            "In",
            "Out",
            "Share",
            "Share of output",
        ])
        .style(Style::default().fg(TEAL)),
    )
    .block(cells::panel("Tokens by session", false));
    frame.render_widget(table, tokens);
    if let Some(text) = omitted {
        frame.render_widget(
            Paragraph::new(text),
            Rect::new(
                tokens.x + 1,
                tokens.bottom() - 2,
                tokens.width.saturating_sub(2),
                1,
            ),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn medians_and_pooled_rate_ignore_requests_without_token_rates() {
        let state = crate::monitor::mock_state();
        let original = state.recent[0].clone();
        let mut rows = Vec::new();
        for (wait, duration, output) in [(2, 2, Some(20)), (4, 4, Some(80)), (8, 6, None)] {
            let mut row = original.clone();
            row.provider = Some("lane".into());
            row.model = Some("model".into());
            row.effort = None;
            row.first_upstream_event_at = Some(row.started_at + Duration::from_secs(wait));
            row.generation_duration = Some(Duration::from_secs(duration));
            row.output_tokens = output;
            let snapshot: CompletedSnapshot = row.into();
            let mut json = serde_json::to_value(snapshot).unwrap();
            json["throughput"] = match output {
                Some(tokens) => {
                    serde_json::json!({"unit": "tokens_per_second", "value": tokens as f64 / duration as f64})
                }
                None => serde_json::json!({"unit": "bytes_per_second", "value": 10.0}),
            };
            rows.push(serde_json::from_value(json).unwrap());
        }
        let mut groups = groups(&rows);
        assert_eq!(groups.len(), 1);
        let group = &mut groups[0].1;
        assert_eq!(group.count, 3);
        assert_eq!(median(&mut group.waits), Some(4.0));
        assert_eq!(median(&mut group.generations), Some(4.0));
        assert_eq!(median(&mut group.outputs), Some(50.0));
        assert!((group.rate_tokens / group.rate_seconds - 100.0 / 6.0).abs() < 0.001);
        assert!(super::groups(&[]).is_empty());
    }
}
