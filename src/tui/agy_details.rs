use super::*;
use crate::agy::{Screen, ScreenEvent};
use crate::tui::agy_text::{fit, fit_middle, screen_text, wrap};
use ratatui::text::Line;
use std::time::{Instant, SystemTime};
use uuid::Uuid;

pub(super) struct Details {
    pub id: Uuid,
    pub wrapping: bool,
    offset: Option<usize>,
    total: usize,
    visible: usize,
    anchor: Option<(u64, usize)>,
    positions: Vec<(u64, usize)>,
}

impl Details {
    pub fn new(id: Uuid) -> Self {
        Self {
            id,
            wrapping: true,
            offset: None,
            total: 0,
            visible: 0,
            anchor: None,
            positions: Vec::new(),
        }
    }
    pub fn scroll(&mut self, down: bool, lines: usize) {
        let newest = self.total.saturating_sub(self.visible);
        if down {
            let next = self.offset.unwrap_or(newest).saturating_add(lines);
            self.offset = (next < newest).then_some(next);
        } else if newest > 0 {
            self.offset = Some(self.offset.unwrap_or(newest).saturating_sub(lines));
        }
        self.anchor = self
            .offset
            .and_then(|offset| self.positions.get(offset).copied());
    }
    pub fn follow(&mut self) {
        self.offset = None;
        self.anchor = None;
    }
    pub fn toggle_wrap(&mut self) {
        self.wrapping = !self.wrapping;
    }
    pub fn key(&mut self, key: KeyCode) {
        match key {
            KeyCode::Up => self.scroll(false, 1),
            KeyCode::Down => self.scroll(true, 1),
            KeyCode::Char('f') => self.follow(),
            KeyCode::Char('w') => self.toggle_wrap(),
            _ => {}
        }
    }
}

pub(super) fn footer(
    frame: &mut ratatui::Frame<'_>,
    screen: &Screen,
    details: Option<&Details>,
    area: Rect,
    compact: bool,
    targets: &mut Vec<(Rect, mouse::FooterAction)>,
) {
    let running = screen
        .tasks
        .iter()
        .any(|task| Some(task.id) == details.map(|d| d.id) && task.status == "running");
    let hints = [
        mouse::FooterHint::label(if compact { "↑↓" } else { "↑↓ scroll" }),
        mouse::FooterHint::action("f follow", mouse::FooterAction::Follow),
        mouse::FooterHint::action("w wrap", mouse::FooterAction::Wrap),
        mouse::FooterHint::action_dimmed("c cancel", mouse::FooterAction::Cancel, !running),
        mouse::FooterHint::action("? help", mouse::FooterAction::Help),
        mouse::FooterHint::action("Esc back", mouse::FooterAction::Escape),
        mouse::FooterHint::action(
            if compact { "q quit" } else { "q / Ctrl+C quit" },
            mouse::FooterAction::Quit,
        ),
    ];
    mouse::render_footer_hints(frame, area, &hints, targets);
}

fn clock(screen: &Screen, instant: Instant) -> String {
    let wall = screen
        .started_wall
        .checked_add(instant.saturating_duration_since(screen.started))
        .unwrap_or(SystemTime::UNIX_EPOCH);
    let time = time::OffsetDateTime::from(wall);
    format!(
        "{:02}:{:02}:{:02} UTC",
        time.hour(),
        time.minute(),
        time.second()
    )
}

fn field<'a>(event: &'a ScreenEvent, key: &str) -> &'a str {
    event.event.get(key).and_then(|v| v.as_str()).unwrap_or("")
}

struct ToolState {
    title: String,
    status: String,
    start: String,
    completion: Option<String>,
}

type EventRow = (u64, Option<String>, String, bool, Option<ToolState>);

fn event_lines(screen: &Screen, state: &Details, width: usize) -> Vec<(u64, usize, String)> {
    let Some(events) = screen
        .selected_events
        .as_ref()
        .filter(|e| e.task_id == state.id)
    else {
        return vec![];
    };
    let mut rows: Vec<EventRow> = Vec::new();
    if events.dropped_older {
        rows.push((0, None, "older events were dropped".into(), false, None));
    }
    for (index, event) in events.events.iter().enumerate() {
        let cursor = event
            .event
            .get("cursor")
            .and_then(|v| v.as_u64())
            .unwrap_or(index as u64)
            .saturating_add(1);
        let kind = field(event, "kind");
        let time = clock(screen, event.received);
        let id = field(event, "tool_call_id");
        let title = screen_text(field(event, "title"));
        let status = screen_text(field(event, "status"));
        if matches!(kind, "tool_call" | "tool_call_update") {
            let prior = if kind == "tool_call_update"
                && !id.is_empty()
                && matches!(status.as_str(), "completed" | "failed")
            {
                rows.iter()
                    .position(|(_, key, _, _, _)| key.as_deref() == Some(id))
                    .and_then(|pos| rows.remove(pos).4)
            } else {
                None
            };
            let tool = if let Some(mut start) = prior {
                if start.title.is_empty() {
                    start.title = title;
                }
                start.status = status;
                start.completion = Some(time);
                start
            } else {
                ToolState {
                    title,
                    status,
                    start: time,
                    completion: None,
                }
            };
            let display_title = if tool.title.is_empty() {
                screen_text(id)
            } else {
                tool.title.clone()
            };
            let times = tool.completion.as_ref().map_or_else(
                || tool.start.clone(),
                |end| format!("{} → {}", tool.start, end),
            );
            let prefix = format!("{times} tool · {} · ", tool.status);
            let text = format!(
                "{}{}",
                prefix,
                fit(
                    &display_title,
                    width.saturating_sub(cells::display_width(&prefix))
                )
            );
            rows.push((
                cursor,
                (kind == "tool_call" && !id.is_empty()).then(|| id.to_owned()),
                text,
                false,
                Some(tool),
            ));
        } else {
            let text = if kind == "agent_message_chunk" {
                format!("{time} agent · {}", screen_text(field(event, "text")))
            } else if kind == "permission_resolved" {
                format!("{time} {}", super::dashboard::permission_text(event))
            } else {
                format!("{time} {}", screen_text(kind))
            };
            rows.push((cursor, None, text, kind == "agent_message_chunk", None));
        }
    }
    rows.into_iter()
        .flat_map(|(cursor, _, line, agent, _)| {
            let wrapped = if state.wrapping && agent {
                let prefix = line.find(" agent · ").map_or(0, |pos| {
                    cells::display_width(&line[..pos + " agent · ".len()])
                });
                wrap(&line, width, prefix)
            } else {
                vec![fit(&line, width)]
            };
            wrapped
                .into_iter()
                .enumerate()
                .map(move |(part, line)| (cursor, part, line))
        })
        .collect()
}

fn outcome(task: &crate::agy::ScreenTask, width: usize) -> Vec<String> {
    wrap(
        &format!(
            "{} · {}",
            screen_text(&task.status),
            screen_text(task.outcome_message.as_deref().unwrap_or(""))
        ),
        width,
        0,
    )
}

pub(super) fn events_visible(screen: &Screen, id: Uuid, width: u16, height: u16) -> bool {
    let Some(task) = screen.tasks.iter().find(|task| task.id == id) else {
        return false;
    };
    if width < 5 || height < 12 {
        return false;
    }
    let outcome_height = if matches!(task.status.as_str(), "running" | "completed") {
        0
    } else {
        outcome(task, usize::from(width.saturating_sub(4)))
            .len()
            .saturating_add(2)
            .min(usize::from(height.saturating_sub(9)))
    };
    usize::from(height.saturating_sub(11)) > outcome_height
}

#[cfg(test)]
pub(super) fn render(
    frame: &mut ratatui::Frame<'_>,
    screen: &Screen,
    state: &mut Details,
    home: Option<&std::path::Path>,
) {
    render_with_targets(frame, screen, state, home, &mut Vec::new());
}

pub(super) fn render_with_targets(
    frame: &mut ratatui::Frame<'_>,
    screen: &Screen,
    state: &mut Details,
    home: Option<&std::path::Path>,
    targets: &mut Vec<super::selection::Target>,
) {
    let area = frame.area();
    if area.width < 5 || area.height < 3 {
        return;
    }
    let body = Rect::new(
        area.x,
        area.y + 1,
        area.width,
        area.height.saturating_sub(2),
    );
    frame.render_widget(ratatui::widgets::Clear, body);
    let Some(task) = screen.tasks.iter().find(|t| t.id == state.id) else {
        frame.render_widget(
            Paragraph::new("This task is no longer retained. Esc goes back.")
                .block(cells::panel("Task details", true)),
            body,
        );
        return;
    };
    let title = task
        .title
        .as_ref()
        .filter(|s| !s.is_empty())
        .cloned()
        .unwrap_or_else(|| {
            format!(
                "(untitled · {})",
                task.session_id.chars().take(8).collect::<String>()
            )
        });
    let (status, color) = match task.status.as_str() {
        "running" => ("● running", BLUE),
        "completed" => ("✓ done", GREEN),
        "cancelled" => ("× cancelled", DIM),
        "timed_out" => ("! timed out", RED),
        "cancellation_unconfirmed" => ("! unconfirmed", RED),
        _ => ("! failed", RED),
    };
    let title = Line::from(vec![
        Span::styled(
            format!(
                " {} · ",
                fit(&title, usize::from(body.width.saturating_sub(25)))
            ),
            Style::default().fg(TEAL),
        ),
        Span::styled(status, Style::default().fg(color)),
    ]);
    frame.render_widget(
        Block::default()
            .borders(ratatui::widgets::Borders::ALL)
            .border_type(ratatui::widgets::BorderType::Rounded)
            .border_style(Style::default().fg(TEAL))
            .title(title)
            .style(Style::default().bg(PANEL_BG)),
        body,
    );
    let width = usize::from(body.width.saturating_sub(4));
    let path = path_text(&task.project, home);
    let now = Instant::now();
    let elapsed = format_duration(
        task.ended
            .unwrap_or(now)
            .saturating_duration_since(task.started),
    );
    let metadata = [
        format!("Project  {}", fit_middle(&path, width.saturating_sub(9))),
        format!(
            "Model    {}",
            fit(
                task.model.as_deref().unwrap_or("…"),
                width.saturating_sub(9)
            )
        ),
        format!(
            "Started  {} · elapsed {}",
            clock(screen, task.started),
            elapsed
        ),
        format!("Task ID  {}", task.id),
        format!("Session  {}", screen_text(&task.session_id)),
    ];
    let mut y = body.y + 1;
    for line in metadata {
        if y >= body.bottom().saturating_sub(1) {
            break;
        }
        frame.render_widget(
            Paragraph::new(fit(&line, width)).style(Style::default().fg(WHITE)),
            Rect::new(body.x + 2, y, width as u16, 1),
        );
        y += 1;
    }
    super::selection::register(
        targets,
        super::selection::RegionId::Metadata(task.id),
        Rect::new(body.x + 2, body.y + 1, width as u16, y - body.y - 1),
        body,
    );
    if !matches!(task.status.as_str(), "running" | "completed") && y + 3 < body.bottom() {
        let outcome = outcome(task, width);
        let height = (outcome.len().saturating_add(2))
            .min(usize::from(body.bottom().saturating_sub(y + 1))) as u16;
        let outcome_area = Rect::new(body.x + 1, y, body.width.saturating_sub(2), height);
        super::selection::register(
            targets,
            super::selection::RegionId::Outcome(task.id),
            outcome_area.inner(ratatui::layout::Margin::new(1, 1)),
            outcome_area,
        );
        frame.render_widget(
            Paragraph::new(outcome.join("\n"))
                .block(cells::panel("Outcome", false))
                .style(Style::default().fg(color)),
            outcome_area,
        );
        y += height;
    }
    let event_area = Rect::new(
        body.x + 1,
        y,
        body.width.saturating_sub(2),
        body.bottom().saturating_sub(y + 1),
    );
    if event_area.height <= 2 || event_area.width <= 2 {
        frame.render_widget(cells::panel("Events", false), event_area);
        return;
    }
    super::selection::register(
        targets,
        super::selection::RegionId::Events(task.id),
        event_area.inner(ratatui::layout::Margin::new(1, 1)),
        event_area,
    );
    let lines = event_lines(
        screen,
        state,
        usize::from(event_area.width.saturating_sub(2)),
    );
    state.total = lines.len();
    state.visible = usize::from(event_area.height.saturating_sub(2));
    let newest = state.total.saturating_sub(state.visible);
    let offset = state
        .anchor
        .and_then(|anchor| {
            lines
                .iter()
                .position(|(cursor, part, _)| (*cursor, *part) >= anchor)
        })
        .unwrap_or_else(|| state.offset.unwrap_or(newest))
        .min(newest);
    state.offset = (offset < newest).then_some(offset);
    state.positions = lines
        .iter()
        .map(|(cursor, part, _)| (*cursor, *part))
        .collect();
    state.anchor = state
        .offset
        .and_then(|offset| state.positions.get(offset).copied());
    let mode = if state.offset.is_none() {
        "FOLLOWING".to_owned()
    } else {
        format!(
            "PAUSED · {}–{}/{}",
            if lines.is_empty() { 0 } else { offset + 1 },
            (offset + state.visible).min(lines.len()),
            lines.len()
        )
    };
    frame.render_widget(cells::panel(&format!("Events · {mode}"), false), event_area);
    for (index, (cursor, _, line)) in lines.iter().skip(offset).take(state.visible).enumerate() {
        let color = screen
            .selected_events
            .as_ref()
            .and_then(|events| {
                events
                    .events
                    .iter()
                    .enumerate()
                    .find(|(index, event)| {
                        event
                            .event
                            .get("cursor")
                            .and_then(|v| v.as_u64())
                            .unwrap_or(*index as u64)
                            .saturating_add(1)
                            == *cursor
                    })
                    .map(|(_, event)| super::dashboard::event_color(event))
            })
            .unwrap_or(DIM_WHITE);
        frame.render_widget(
            Paragraph::new(line.as_str()).style(Style::default().fg(color)),
            Rect::new(
                event_area.x + 1,
                event_area.y + 1 + index as u16,
                event_area.width.saturating_sub(2),
                1,
            ),
        );
    }
}

#[cfg(test)]
#[path = "agy_details_tests.rs"]
mod tests;
