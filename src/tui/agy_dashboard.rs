use super::*;
use crate::agy::{Screen, ScreenProject, ScreenTask};
use crate::tui::agy_text::{fit, fit_middle, screen_text};
use ratatui::{
    layout::Alignment,
    text::Line,
    widgets::{Cell, Row, Table},
};
use std::{
    cmp::Reverse,
    path::{Path, PathBuf},
    time::Instant,
};
use uuid::Uuid;
#[derive(Clone, Copy, PartialEq, Eq)]
enum Focus {
    Projects,
    Tasks,
}
#[derive(Clone)]
enum Prompt {
    Quit(Vec<Uuid>),
    Cancel(Uuid, String, String),
}
pub(super) struct Dashboard {
    home: Option<PathBuf>,
    pub selected: Option<Uuid>,
    project: Option<PathBuf>,
    filter: Option<PathBuf>,
    focus: Focus,
    pub help: bool,
    details: Option<details::Details>,
    prompt: Option<Prompt>,
    prompt_running: Vec<Uuid>,
    prompt_size: Option<(u16, u16)>,
    drawer: Option<bool>,
    note: Option<String>,
}
impl Default for Dashboard {
    fn default() -> Self {
        Self {
            home: std::env::var_os("HOME").map(PathBuf::from),
            selected: None,
            project: None,
            filter: None,
            focus: Focus::Tasks,
            help: false,
            details: None,
            prompt: None,
            prompt_running: Vec::new(),
            prompt_size: None,
            drawer: None,
            note: None,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Action {
    None,
    Quit,
    Cancel(Uuid),
}

fn projects(screen: &Screen) -> Vec<&ScreenProject> {
    let mut rows: Vec<_> = screen.projects.iter().collect();
    rows.sort_by(|a, b| {
        Reverse(a.running)
            .cmp(&Reverse(b.running))
            .then_with(|| Reverse(a.failed).cmp(&Reverse(b.failed)))
            .then_with(|| Reverse(a.last_activity).cmp(&Reverse(b.last_activity)))
            .then_with(|| a.path.cmp(&b.path))
    });
    rows
}
fn tasks<'a>(screen: &'a Screen, filter: Option<&Path>) -> Vec<&'a ScreenTask> {
    let mut rows: Vec<_> = screen
        .tasks
        .iter()
        .filter(|t| filter.is_none_or(|p| t.project == p))
        .collect();
    rows.sort_by(|a, b| {
        (
            a.ended.is_some(),
            Reverse(a.ended.unwrap_or(a.started)),
            a.id,
        )
            .cmp(&(
                b.ended.is_some(),
                Reverse(b.ended.unwrap_or(b.started)),
                b.id,
            ))
    });
    rows
}
fn label(task: &ScreenTask) -> String {
    task.title
        .clone()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            format!(
                "(untitled · {})",
                task.session_id.chars().take(8).collect::<String>()
            )
        })
}
pub(super) fn running_ids(screen: &Screen) -> Vec<Uuid> {
    let mut ids: Vec<_> = screen
        .tasks
        .iter()
        .filter(|task| task.status == "running")
        .map(|task| task.id)
        .collect();
    ids.sort_unstable();
    ids
}
impl Dashboard {
    fn reconcile_quit(&mut self, screen: &Screen) -> bool {
        let running = running_ids(screen);
        if self.prompt.is_some() && self.prompt_running != running {
            let finished =
                matches!(&self.prompt, Some(Prompt::Cancel(id, _, _)) if !running.contains(id));
            self.dismiss_prompt();
            if finished {
                self.note_finished();
            }
            return true;
        }
        false
    }
    pub(super) fn sync(&mut self, screen: &Screen) {
        self.reconcile_quit(screen);
        let ps = projects(screen);
        if !ps.iter().any(|p| Some(&p.path) == self.project.as_ref()) {
            self.project = ps.first().map(|p| p.path.clone());
        }
        let ts = tasks(screen, self.filter.as_deref());
        if !ts.iter().any(|t| Some(t.id) == self.selected) {
            self.selected = ts.first().map(|t| t.id);
        }
    }
    pub(super) fn events_selection(
        &self,
        width: u16,
        height: u16,
        screen: &Screen,
    ) -> Option<Uuid> {
        if let Some(details) = &self.details {
            return details::events_visible(screen, details.id, width, height)
                .then_some(details.id);
        }
        (width >= 5 && height >= 30 && self.drawer.unwrap_or(true))
            .then_some(self.selected)
            .flatten()
    }
    pub(super) fn dismiss_prompt(&mut self) {
        self.prompt = None;
        self.prompt_running.clear();
        self.prompt_size = None;
    }
    pub(super) fn validate_prompt_size(&mut self, size: std::io::Result<(u16, u16)>) {
        if size.ok() != self.prompt_size {
            self.prompt_size = None;
        }
    }
    pub(super) fn note_finished(&mut self) {
        self.note = Some("Task already finished".into());
    }
    pub(super) fn key(&mut self, key: KeyEvent, screen: &Screen, pending: bool) -> Action {
        let ctrl_c =
            key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL);
        if pending && !ctrl_c {
            return Action::None;
        }
        if self.reconcile_quit(screen) {
            return Action::None;
        }
        if let Some(prompt) = self.prompt.take() {
            return if key.code == KeyCode::Char('y') && key.modifiers == KeyModifiers::NONE {
                match prompt {
                    Prompt::Quit(_) => Action::Quit,
                    Prompt::Cancel(id, _, _) if self.prompt_size.take().is_some() => {
                        Action::Cancel(id)
                    }
                    Prompt::Cancel(_, _, _) => Action::None,
                }
            } else {
                Action::None
            };
        }
        if self.help {
            if matches!(key.code, KeyCode::Esc | KeyCode::Char('?')) {
                self.help = false;
            }
            return Action::None;
        }
        if ctrl_c || key.code == KeyCode::Char('q') && key.modifiers == KeyModifiers::NONE {
            let running = running_ids(screen);
            if running.is_empty() {
                return Action::Quit;
            }
            self.prompt_running = running.clone();
            self.prompt = Some(Prompt::Quit(running));
            return Action::None;
        }
        if key.modifiers != KeyModifiers::NONE
            && !(key.code == KeyCode::Char('?') && key.modifiers == KeyModifiers::SHIFT)
        {
            return Action::None;
        }
        self.note = None;
        if let Some(details) = &mut self.details {
            match key.code {
                KeyCode::Esc => {
                    self.details = None;
                    return Action::None;
                }
                KeyCode::Char('?') => {
                    self.help = true;
                    return Action::None;
                }
                KeyCode::Char('c') => {}
                key => {
                    details.key(key);
                    return Action::None;
                }
            }
        }
        match key.code {
            KeyCode::Char('?') => self.help = true,
            KeyCode::Char('l') => self.drawer = Some(!self.drawer.unwrap_or(true)),
            KeyCode::Tab => {
                self.focus = if self.focus == Focus::Tasks {
                    Focus::Projects
                } else {
                    Focus::Tasks
                }
            }
            KeyCode::Esc => self.filter = None,
            KeyCode::Enter if self.focus == Focus::Projects => {
                self.filter = self.project.clone();
                self.focus = Focus::Tasks;
            }
            KeyCode::Enter if self.focus == Focus::Tasks => {
                if let Some(id) = self.selected {
                    self.details = Some(details::Details::new(id));
                }
            }
            KeyCode::Char('p') => {
                let path = if self.focus == Focus::Projects {
                    self.project.clone()
                } else {
                    screen
                        .tasks
                        .iter()
                        .find(|t| Some(t.id) == self.selected)
                        .map(|t| t.project.clone())
                };
                self.filter = if self.filter == path { None } else { path };
            }
            KeyCode::Char('c') => {
                if let Some(t) = screen.tasks.iter().find(|t| {
                    Some(t.id) == self.details.as_ref().map(|d| d.id).or(self.selected)
                        && t.status == "running"
                }) {
                    let project = t
                        .project
                        .file_name()
                        .unwrap_or(t.project.as_os_str())
                        .to_string_lossy();
                    self.prompt_size = None;
                    self.prompt_running = running_ids(screen);
                    self.prompt = Some(Prompt::Cancel(
                        t.id,
                        screen_text(&label(t)),
                        screen_text(&project),
                    ));
                }
            }
            KeyCode::Up | KeyCode::Down => {
                let down = key.code == KeyCode::Down;
                if self.focus == Focus::Projects {
                    let rows = projects(screen);
                    let i = rows
                        .iter()
                        .position(|p| Some(&p.path) == self.project.as_ref())
                        .unwrap_or(0);
                    let n = if down {
                        (i + 1).min(rows.len().saturating_sub(1))
                    } else {
                        i.saturating_sub(1)
                    };
                    self.project = rows.get(n).map(|p| p.path.clone());
                } else {
                    let rows = tasks(screen, self.filter.as_deref());
                    let i = rows
                        .iter()
                        .position(|t| Some(t.id) == self.selected)
                        .unwrap_or(0);
                    let n = if down {
                        (i + 1).min(rows.len().saturating_sub(1))
                    } else {
                        i.saturating_sub(1)
                    };
                    self.selected = rows.get(n).map(|t| t.id);
                }
            }
            _ => {}
        }
        self.sync(screen);
        Action::None
    }
}
fn age(now: Instant, then: Instant) -> String {
    format_duration(now.saturating_duration_since(then))
}
fn count(n: usize, failed: bool) -> Cell<'static> {
    let text = if n == 0 {
        "·".to_owned()
    } else if failed {
        format!("!{n}")
    } else {
        n.to_string()
    };
    let style = if n == 0 {
        Style::default().fg(DIM)
    } else if failed {
        Style::default().fg(RED).add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(DIM_WHITE)
    };
    Cell::from(Line::styled(text, style).alignment(Alignment::Right))
}
fn event_text(event: &crate::agy::ScreenEvent) -> String {
    let e = &event.event;
    ["kind", "title", "status", "text"]
        .into_iter()
        .filter_map(|k| e.get(k).and_then(|v| v.as_str()))
        .collect::<Vec<_>>()
        .join(" · ")
}
pub(super) fn render(
    frame: &mut ratatui::Frame<'_>,
    screen: &Screen,
    state: &mut Dashboard,
    review: bool,
) {
    state.sync(screen);
    let area = frame.area();
    if area.height < 3 || area.width < 5 {
        return;
    }
    let now = Instant::now();
    frame.render_widget(Block::default().style(Style::default().bg(BG)), area);
    let header = Rect::new(area.x, area.y, area.width, 1);
    frame.render_widget(
        Paragraph::new("").style(Style::default().bg(PANEL_BG)),
        header,
    );
    let badge = if review { " REVIEW " } else { " BYPASS " };
    let mut spans = vec![
        Span::styled(
            " duolane agy ",
            Style::default().fg(TEAL).add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            badge,
            Style::default()
                .fg(BG)
                .bg(if review { GREEN } else { YELLOW })
                .add_modifier(Modifier::BOLD),
        ),
    ];
    if review && screen.pending_count > 0 {
        spans.push(Span::styled(
            format!(" {} pending ", screen.pending_count),
            Style::default().fg(BG).bg(YELLOW),
        ));
    }
    frame.render_widget(Paragraph::new(Line::from(spans)), header);
    let info = format!(
        "uptime {}  agy {}/{} ",
        age(now, screen.started),
        screen.processes_in_use,
        screen.process_limit
    );
    let color = if screen.processes_in_use >= screen.process_limit {
        RED
    } else if screen.processes_in_use >= 40 {
        YELLOW
    } else {
        DIM_WHITE
    };
    frame.render_widget(
        Paragraph::new(info)
            .alignment(Alignment::Right)
            .style(Style::default().fg(color)),
        header,
    );
    let ps = projects(screen);
    let pi = ps
        .iter()
        .position(|p| Some(&p.path) == state.project.as_ref())
        .unwrap_or(0);
    let start = pi.saturating_sub(4);
    let end = (start + 5).min(ps.len());
    let pheight = (ps.len().min(5) as u16 + 3)
        .max(4)
        .min(area.height.saturating_sub(5));
    let parea = Rect::new(area.x, area.y + 1, area.width, pheight);
    let title = if ps.len() > 5 {
        format!("Projects {}–{} of {}", start + 1, end, ps.len())
    } else {
        "Projects".into()
    };
    let rows = ps[start..end].iter().map(|p| {
        let selected = state.project.as_ref() == Some(&p.path) && state.focus == Focus::Projects;
        Row::new(vec![
            Cell::from(fit_middle(
                &path_text(&p.path, state.home.as_deref()),
                usize::from(area.width.saturating_sub(49)),
            )),
            count(p.running, false),
            count(p.done, false),
            count(p.failed, true),
            count(p.cancelled, false),
            Cell::from(
                p.last_activity
                    .map(|t| age(now, t))
                    .unwrap_or_else(|| "·".into()),
            ),
        ])
        .style(Style::default().fg(DIM_WHITE).bg(if selected {
            SELECTED_BG
        } else {
            PANEL_BG
        }))
    });
    frame.render_widget(
        Table::new(
            rows,
            [
                Constraint::Min(12),
                Constraint::Length(8),
                Constraint::Length(8),
                Constraint::Length(8),
                Constraint::Length(10),
                Constraint::Length(8),
            ],
        )
        .header(
            Row::new([
                "Project",
                "Running",
                "Done",
                "Failed",
                "Cancelled",
                "Activity",
            ])
            .style(Style::default().fg(TEAL)),
        )
        .block(cells::panel(&title, state.focus == Focus::Projects))
        .column_spacing(1),
        parea,
    );
    let drawer = state.drawer.unwrap_or(area.height >= 30) && area.height >= 30;
    let remaining = area.height.saturating_sub(pheight + 2);
    let dheight = if drawer {
        7.min(remaining.saturating_sub(4))
    } else {
        0
    };
    let tarea = Rect::new(
        area.x,
        parea.bottom(),
        area.width,
        remaining.saturating_sub(dheight),
    );
    let ts = tasks(screen, state.filter.as_deref());
    let ti = ts
        .iter()
        .position(|t| Some(t.id) == state.selected)
        .unwrap_or(0);
    let capacity = usize::from(tarea.height.saturating_sub(3));
    let start = ti.saturating_sub(capacity.saturating_sub(1));
    let rows = ts.iter().skip(start).take(capacity).map(|t| {
        let selected = Some(t.id) == state.selected;
        let fg = if selected { WHITE } else { DIM_WHITE };
        let status = match t.status.as_str() {
            "running" => ("● running", BLUE),
            "completed" => ("✓ done", GREEN),
            "cancelled" => ("× cancelled", DIM),
            _ => ("! failed", RED),
        };
        let project = t
            .project
            .file_name()
            .unwrap_or(t.project.as_os_str())
            .to_string_lossy();
        let model = t.model.as_deref().unwrap_or("…");
        let detail = t
            .outcome_message
            .clone()
            .or_else(|| t.last_event.as_ref().map(event_text))
            .unwrap_or_default();
        Row::new(vec![
            Cell::from(Span::styled(
                if selected { "▸" } else { " " },
                Style::default().fg(TEAL),
            )),
            Cell::from(Span::styled(status.0, Style::default().fg(status.1))),
            Cell::from(fit(&project, 14)),
            Cell::from(Span::styled(
                fit(&label(t), 24),
                Style::default().fg(
                    if selected || t.title.as_deref().is_some_and(|s| !s.is_empty()) {
                        fg
                    } else {
                        DIM
                    },
                ),
            )),
            Cell::from(Span::styled(
                fit(model, 15),
                Style::default().fg(if selected {
                    WHITE
                } else if t.model.is_some() {
                    PURPLE
                } else {
                    DIM
                }),
            )),
            Cell::from(
                Line::from(age(t.ended.unwrap_or(now), t.started)).alignment(Alignment::Right),
            ),
            Cell::from(Span::styled(
                fit(&detail, usize::from(area.width.saturating_sub(81))),
                Style::default().fg(if status.0 == "! failed" { RED } else { fg }),
            )),
        ])
        .style(
            Style::default()
                .fg(fg)
                .bg(if selected { SELECTED_BG } else { PANEL_BG }),
        )
    });
    let title = state
        .filter
        .as_ref()
        .map(|p| {
            format!(
                "Tasks · {}",
                fit_middle(&path_text(p, state.home.as_deref()), 40)
            )
        })
        .unwrap_or_else(|| "Tasks".into());
    frame.render_widget(
        Table::new(
            rows,
            [
                Constraint::Length(1),
                Constraint::Length(11),
                Constraint::Length(14),
                Constraint::Length(24),
                Constraint::Length(15),
                Constraint::Length(8),
                Constraint::Min(4),
            ],
        )
        .header(
            Row::new([
                "",
                "Status",
                "Project",
                "Session",
                "Model",
                "Elapsed",
                "Last event",
            ])
            .style(Style::default().fg(TEAL)),
        )
        .block(cells::panel(&title, state.focus == Focus::Tasks))
        .column_spacing(1),
        tarea,
    );
    if ts.is_empty() && tarea.height > 3 {
        frame.render_widget(
            Paragraph::new(
                "No task has started. Sessions reach this bridge through duolane agy mcp.",
            )
            .style(Style::default().fg(DIM)),
            Rect::new(tarea.x + 2, tarea.y + 2, tarea.width.saturating_sub(4), 1),
        );
    }
    if dheight > 0 {
        let da = Rect::new(area.x, tarea.bottom(), area.width, dheight);
        frame.render_widget(cells::panel("Live", false), da);
        if let Some(events) = screen
            .selected_events
            .as_ref()
            .filter(|e| Some(e.task_id) == state.selected)
        {
            let n = usize::from(dheight.saturating_sub(2));
            let lines: Vec<_> = events.events.iter().rev().take(n).collect();
            for (i, e) in lines.into_iter().rev().enumerate() {
                frame.render_widget(
                    Paragraph::new(fit(&event_text(e), usize::from(da.width.saturating_sub(4))))
                        .style(Style::default().fg(DIM_WHITE)),
                    Rect::new(da.x + 2, da.y + 1 + i as u16, da.width.saturating_sub(4), 1),
                );
            }
        }
    }
    if let Some(details) = &mut state.details {
        details::render(frame, screen, details, state.home.as_deref());
    }
    state.prompt_size = None;
    let footer = match &state.prompt {
        Some(Prompt::Quit(ids)) => Some(format!(
            "{} tasks running. Stop the bridge? y/N",
            ids.len()
        )),
        Some(Prompt::Cancel(id, session, project)) => {
            let text = cancel_prompt(*id, session, project, area.width.into());
            if text.is_some() { state.prompt_size = Some((area.width, area.height)); }
            text
        },
        None => Some(state.note.clone().unwrap_or_else(|| {
            " ↑↓ move  Tab focus  Enter filter  p project  l live  c cancel  ? help  q / Ctrl+C quit".into()
        })),
    };
    let footer_area = Rect::new(area.x, area.bottom() - 1, area.width, 1);
    let enter_action = if state.focus == Focus::Tasks {
        "details"
    } else {
        "filter"
    };
    if state.prompt.is_none() && state.note.is_none() && state.details.is_some() {
        details::footer(frame, screen, state.details.as_ref(), footer_area);
    } else if state.prompt.is_none() && state.note.is_none() {
        let running = screen
            .tasks
            .iter()
            .any(|task| Some(task.id) == state.selected && task.status == "running");
        let line = Line::from(vec![
            Span::styled(
                format!(" ↑↓ move  Tab focus  Enter {enter_action}  p project  l live  "),
                Style::default().fg(TEAL),
            ),
            Span::styled(
                "c cancel",
                Style::default().fg(if running { TEAL } else { DIM }),
            ),
            Span::styled("  ? help  q / Ctrl+C quit", Style::default().fg(TEAL)),
        ]);
        frame.render_widget(
            Paragraph::new(line).style(Style::default().bg(PANEL_BG)),
            footer_area,
        );
    } else {
        frame.render_widget(
            Paragraph::new(
                footer
                    .map(|text| fit(&text, area.width.into()))
                    .unwrap_or_default(),
            )
            .style(Style::default().fg(TEAL).bg(PANEL_BG)),
            footer_area,
        );
    }
    if state.help {
        let h = Rect::new(
            area.x + area.width / 4,
            area.y + area.height / 4,
            area.width / 2,
            9.min(area.height / 2),
        );
        frame.render_widget(ratatui::widgets::Clear, h);
        let help = if state.details.is_some() {
            "↑↓ scroll    f follow    w wrap\nc cancel task    Esc back\nq / Ctrl+C quit\n? or Esc close help".to_owned()
        } else {
            format!(
                "↑↓ move    Tab focus\nEnter {enter_action}    p toggle project\nl live drawer    c cancel task\nEsc clear filter    q / Ctrl+C quit\n? or Esc close help"
            )
        };
        frame.render_widget(
            Paragraph::new(help)
                .block(cells::panel("Keys", true))
                .style(Style::default().fg(WHITE)),
            h,
        );
    }
}

#[cfg(test)]
#[path = "agy_dashboard_tests.rs"]
mod tests;
