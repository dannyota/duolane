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
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum TaskFilter {
    #[default]
    All,
    Running,
    Failed,
}

impl TaskFilter {
    pub(super) const ALL: [Self; 3] = [Self::All, Self::Running, Self::Failed];

    pub(super) fn next(self) -> Self {
        match self {
            Self::All => Self::Running,
            Self::Running => Self::Failed,
            Self::Failed => Self::All,
        }
    }

    pub(super) fn matches(self, task: &ScreenTask) -> bool {
        match self {
            Self::All => true,
            Self::Running => task.status == "running",
            Self::Failed => !matches!(task.status.as_str(), "running" | "completed" | "cancelled"),
        }
    }

    pub(super) fn label(self, counts: TaskChipCounts) -> String {
        let (name, count) = match self {
            Self::All => ("All", counts.all),
            Self::Running => ("Running", counts.running),
            Self::Failed => ("Failed", counts.failed),
        };
        if count > 0 {
            format!("{name} {count}")
        } else {
            name.into()
        }
    }
}

#[derive(Clone, Copy, Default)]
pub(super) struct TaskChipCounts {
    pub(super) all: usize,
    pub(super) running: usize,
    pub(super) failed: usize,
}

fn chip_counts(screen: &Screen, filter: Option<&Path>) -> TaskChipCounts {
    let mut counts = TaskChipCounts::default();
    for task in screen
        .tasks
        .iter()
        .filter(|task| filter.is_none_or(|path| task.project == path))
    {
        counts.all += 1;
        if TaskFilter::Running.matches(task) {
            counts.running += 1;
        } else if TaskFilter::Failed.matches(task) {
            counts.failed += 1;
        }
    }
    counts
}

pub(super) struct Dashboard {
    home: Option<PathBuf>,
    pub selected: Option<Uuid>,
    project: Option<PathBuf>,
    filter: Option<PathBuf>,
    pub(super) task_filter: TaskFilter,
    focus: Focus,
    compact: bool,
    pub help: bool,
    details: Option<details::Details>,
    prompt: Option<Prompt>,
    prompt_running: Vec<Uuid>,
    prompt_size: Option<(u16, u16)>,
    drawer: Option<bool>,
    drawer_height: u16,
    note: Option<String>,
    pub(super) usage_open: bool,
    pub(super) usage: usage::Usage,
}
impl Default for Dashboard {
    fn default() -> Self {
        Self {
            home: std::env::var_os("HOME").map(PathBuf::from),
            selected: None,
            project: None,
            filter: None,
            task_filter: TaskFilter::All,
            focus: Focus::Tasks,
            compact: false,
            help: false,
            details: None,
            prompt: None,
            prompt_running: Vec::new(),
            prompt_size: None,
            drawer: None,
            drawer_height: 7,
            note: None,
            usage_open: false,
            usage: usage::Usage::default(),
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
fn tasks<'a>(
    screen: &'a Screen,
    filter: Option<&Path>,
    task_filter: TaskFilter,
) -> Vec<&'a ScreenTask> {
    let mut rows: Vec<_> = screen
        .tasks
        .iter()
        .filter(|t| filter.is_none_or(|p| t.project == p) && task_filter.matches(t))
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
            self.project = None;
        }
        if !ps.iter().any(|p| Some(&p.path) == self.filter.as_ref()) {
            self.filter = None;
        }
        let ts = tasks(screen, self.filter.as_deref(), self.task_filter);
        if !ts.iter().any(|t| Some(t.id) == self.selected) {
            self.selected = ts.first().map(|t| t.id);
        }
    }
    pub(super) fn has_filter(&self) -> bool {
        self.filter.is_some() || self.task_filter != TaskFilter::All
    }
    pub(super) fn set_task_filter(&mut self, filter: TaskFilter, screen: &Screen) {
        if self.prompt.is_some() || self.help || self.details.is_some() || self.usage_open {
            return;
        }
        self.note = None;
        self.task_filter = filter;
        self.sync(screen);
    }
    fn cycle_task_filter(&mut self, screen: &Screen) {
        self.set_task_filter(self.task_filter.next(), screen);
    }
    fn clear_filter(&mut self) {
        if self.task_filter != TaskFilter::All {
            self.task_filter = TaskFilter::All;
        } else {
            self.filter = None;
        }
    }
    pub(super) fn events_selection(
        &self,
        width: u16,
        height: u16,
        screen: &Screen,
    ) -> Option<Uuid> {
        if self.usage_open {
            return None;
        }
        if let Some(details) = &self.details {
            return details::events_visible(screen, details.id, width, height)
                .then_some(details.id);
        }
        (width >= 100 && height >= 30 && self.drawer.unwrap_or(true))
            .then_some(self.selected)
            .flatten()
    }
    pub(super) fn dismiss_prompt(&mut self) {
        self.prompt = None;
        self.prompt_running.clear();
        self.prompt_size = None;
    }
    pub(super) fn visible_prompt_size(&self) -> Option<(u16, u16)> {
        self.prompt_size
    }
    pub(super) fn validate_prompt_size(&mut self, size: std::io::Result<(u16, u16)>) {
        if size.ok() != self.prompt_size {
            self.prompt_size = None;
        }
    }
    pub(super) fn confirm_tiny_stop(&mut self, screen: &Screen) -> bool {
        !self.reconcile_quit(screen) && matches!(self.prompt, Some(Prompt::Quit(_)))
    }
    pub(super) fn has_prompt(&self) -> bool {
        self.prompt.is_some()
    }
    pub(super) fn details_id(&self) -> Option<Uuid> {
        self.details.as_ref().map(|details| details.id)
    }
    pub(super) fn drawer_enabled(&self, size: (u16, u16)) -> bool {
        size.0 >= 100 && size.1 >= 30 && self.drawer.unwrap_or(true)
    }
    pub(super) fn set_drawer_height(&mut self, height: u16) {
        self.drawer_height = height.max(3);
    }
    fn request_quit(&mut self, screen: &Screen) -> Action {
        let running = running_ids(screen);
        if running.is_empty() {
            return Action::Quit;
        }
        self.prompt_running = running.clone();
        self.prompt_size = None;
        self.prompt = Some(Prompt::Quit(running));
        Action::None
    }
    fn request_cancel(&mut self, screen: &Screen) {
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
    fn toggle_project_filter(&mut self, screen: &Screen) {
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
    fn step_projects(&mut self, screen: &Screen, down: bool) {
        let rows = projects(screen);
        let i = rows
            .iter()
            .position(|p| Some(&p.path) == self.project.as_ref())
            .map_or(0, |i| i + 1);
        let n = if down {
            (i + 1).min(rows.len())
        } else {
            i.saturating_sub(1)
        };
        self.project = n
            .checked_sub(1)
            .and_then(|n| rows.get(n))
            .map(|p| p.path.clone());
    }
    fn step_tasks(&mut self, screen: &Screen, down: bool) {
        let rows = tasks(screen, self.filter.as_deref(), self.task_filter);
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
    pub(super) fn click_task(&mut self, id: Uuid, screen: &Screen) {
        if self.prompt.is_some() || self.help || self.details.is_some() {
            return;
        }
        self.note = None;
        self.selected = Some(id);
        self.focus = Focus::Tasks;
        self.details = Some(details::Details::new(id));
        self.sync(screen);
    }
    pub(super) fn click_project(&mut self, path: Option<PathBuf>, screen: &Screen) {
        if self.prompt.is_some() || self.help || self.details.is_some() {
            return;
        }
        self.note = None;
        self.project = path.clone();
        self.filter = path;
        self.focus = Focus::Tasks;
        self.sync(screen);
    }
    pub(super) fn click_project_summary(&mut self, screen: &Screen) {
        if self.prompt.is_some() || self.help || self.details.is_some() {
            return;
        }
        self.note = None;
        self.filter = None;
        self.sync(screen);
    }
    pub(super) fn wheel_details(&mut self, down: bool) {
        if self.prompt.is_some() || self.help {
            return;
        }
        if let Some(details) = &mut self.details {
            self.note = None;
            details.scroll(down, 3);
        }
    }
    pub(super) fn wheel_projects(&mut self, down: bool, screen: &Screen) {
        if self.prompt.is_some() || self.help || self.details.is_some() || self.compact {
            return;
        }
        self.note = None;
        self.focus = Focus::Projects;
        self.step_projects(screen, down);
        self.sync(screen);
    }
    pub(super) fn wheel_tasks(&mut self, down: bool, screen: &Screen) {
        if self.prompt.is_some() || self.help || self.details.is_some() {
            return;
        }
        self.note = None;
        self.focus = Focus::Tasks;
        self.step_tasks(screen, down);
        self.sync(screen);
    }
    pub(super) fn open_usage(&mut self, now: Instant) {
        if !self.usage_open && self.details.is_none() && self.prompt.is_none() && !self.help {
            self.note = None;
            self.usage_open = true;
            self.usage.open_at(now);
        }
    }

    pub(super) fn mouse_footer_at(
        &mut self,
        action: mouse::FooterAction,
        screen: &Screen,
        now: Instant,
    ) -> Action {
        if self.prompt.is_some() || self.help {
            return Action::None;
        }
        self.note = None;
        match action {
            mouse::FooterAction::Quit => return self.request_quit(screen),
            mouse::FooterAction::Refresh if self.usage_open => self.usage.refresh_at(now),
            mouse::FooterAction::Usage if !self.usage_open && self.details.is_none() => {
                self.usage_open = true;
                self.usage.open_at(now);
            }
            mouse::FooterAction::Help => self.help = true,
            mouse::FooterAction::Cancel => self.request_cancel(screen),
            mouse::FooterAction::Escape => {
                if self.usage_open {
                    self.usage_open = false;
                } else if self.details.is_some() {
                    self.details = None;
                } else {
                    self.clear_filter();
                }
            }
            mouse::FooterAction::Filter if !self.usage_open && self.details.is_none() => {
                self.cycle_task_filter(screen);
            }
            mouse::FooterAction::Follow => {
                if let Some(details) = &mut self.details {
                    details.follow();
                }
            }
            mouse::FooterAction::Wrap => {
                if let Some(details) = &mut self.details {
                    details.toggle_wrap();
                }
            }
            mouse::FooterAction::Tab if !self.compact && self.details.is_none() => {
                self.focus = if self.focus == Focus::Tasks {
                    Focus::Projects
                } else {
                    Focus::Tasks
                };
            }
            mouse::FooterAction::ProjectFilter if self.details.is_none() => {
                self.toggle_project_filter(screen);
            }
            mouse::FooterAction::ToggleDrawer if !self.compact && self.details.is_none() => {
                self.drawer = Some(!self.drawer.unwrap_or(true));
            }
            _ => {}
        }
        self.sync(screen);
        Action::None
    }
    pub(super) fn note_finished(&mut self) {
        self.note = Some("Task already finished".into());
    }
    #[cfg(test)]
    pub(super) fn key(&mut self, key: KeyEvent, screen: &Screen, pending: bool) -> Action {
        self.key_at(key, screen, pending, Instant::now())
    }
    pub(super) fn key_at(
        &mut self,
        key: KeyEvent,
        screen: &Screen,
        pending: bool,
        now: Instant,
    ) -> Action {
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
                    Prompt::Quit(_) if self.prompt_size.take().is_some() => Action::Quit,
                    Prompt::Quit(_) => Action::None,
                    Prompt::Cancel(id, _, _) if self.prompt_size.take().is_some() => {
                        Action::Cancel(id)
                    }
                    Prompt::Cancel(_, _, _) => Action::None,
                }
            } else {
                Action::None
            };
        }
        if ctrl_c
            || !self.help && key.code == KeyCode::Char('q') && key.modifiers == KeyModifiers::NONE
        {
            return self.request_quit(screen);
        }
        if self.help {
            if matches!(key.code, KeyCode::Esc | KeyCode::Char('?')) {
                self.help = false;
            }
            return Action::None;
        }
        if key.modifiers != KeyModifiers::NONE
            && !(key.code == KeyCode::Char('?') && key.modifiers == KeyModifiers::SHIFT)
        {
            return Action::None;
        }
        self.note = None;
        if self.usage_open {
            match key.code {
                KeyCode::Esc => {
                    self.usage_open = false;
                }
                KeyCode::Char('r') => self.usage.refresh_at(now),
                KeyCode::Char('?') => self.help = true,
                _ => {}
            }
            return Action::None;
        }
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
            KeyCode::Char('u') => {
                self.usage_open = true;
                self.usage.open_at(now);
            }
            KeyCode::Char('r') => self.usage.refresh_at(now),
            KeyCode::Char('l') => self.drawer = Some(!self.drawer.unwrap_or(true)),
            KeyCode::Tab if !self.compact => {
                self.focus = if self.focus == Focus::Tasks {
                    Focus::Projects
                } else {
                    Focus::Tasks
                }
            }
            KeyCode::Char('f') => self.cycle_task_filter(screen),
            KeyCode::Esc => self.clear_filter(),
            KeyCode::Enter if self.focus == Focus::Projects => {
                self.filter = self.project.clone();
                self.focus = Focus::Tasks;
            }
            KeyCode::Enter if self.focus == Focus::Tasks => {
                if let Some(id) = self.selected {
                    self.details = Some(details::Details::new(id));
                }
            }
            KeyCode::Char('p') => self.toggle_project_filter(screen),
            KeyCode::Char('c') => self.request_cancel(screen),
            KeyCode::Up | KeyCode::Down => {
                let down = key.code == KeyCode::Down;
                if self.focus == Focus::Projects {
                    self.step_projects(screen, down);
                } else {
                    self.step_tasks(screen, down);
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
fn event_text(event: &crate::agy::ScreenEvent) -> String {
    let e = &event.event;
    if e.get("kind").and_then(|v| v.as_str()) == Some("permission_resolved") {
        return permission_text(event);
    }
    ["kind", "title", "status", "text"]
        .into_iter()
        .filter_map(|k| e.get(k).and_then(|v| v.as_str()))
        .collect::<Vec<_>>()
        .join(" · ")
}
pub(super) fn permission_text(event: &crate::agy::ScreenEvent) -> String {
    let outcome = event.event.get("outcome").and_then(|v| v.as_str());
    let reason = event.event.get("reason").and_then(|v| v.as_str());
    let outcome = match outcome {
        Some("allowed") => "allowed",
        Some("rejected") => "rejected",
        Some("cancelled") => "cancelled",
        _ => return "permission".into(),
    };
    let reason = match reason {
        Some("user") => "by you",
        Some("automatic") => "bypass mode",
        Some("review_read") => "review read",
        Some("review_turn") => "review turn",
        Some("unknown_tool") => "unknown tool",
        Some("invalid_options") => "invalid options",
        Some("no_allow_option") => "no allow option",
        Some("missing_details") => "missing details",
        Some("sandbox_bypass") => "sandbox bypass",
        Some("too_large") => "too large to review",
        Some("no_reject_option") => "no reject option",
        Some("busy") => "another request pending",
        Some("review_unavailable") => "review unavailable",
        Some("expired") => "expired",
        Some("cancelled") => "task cancelled",
        Some("action_changed") => "action changed",
        _ => return "permission".into(),
    };
    format!("permission · {outcome} · {reason}")
}

pub(super) fn event_color(event: &crate::agy::ScreenEvent) -> ratatui::style::Color {
    if event.event.get("kind").and_then(|v| v.as_str()) == Some("permission_resolved")
        && matches!(
            event.event.get("outcome").and_then(|v| v.as_str()),
            Some("rejected" | "cancelled")
        )
    {
        RED
    } else {
        DIM_WHITE
    }
}
#[path = "agy_dashboard_footer.rs"]
mod footer;
#[path = "agy_dashboard_projects.rs"]
mod projects_panel;
#[path = "agy_dashboard_view.rs"]
mod view;
#[cfg(test)]
pub(super) use view::render;
pub(super) use view::render_with_targets;

#[cfg(test)]
#[path = "agy_dashboard_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "agy_dashboard_mouse_tests.rs"]
mod mouse_tests;

#[cfg(test)]
#[path = "agy_dashboard_usage_tests.rs"]
mod usage_tests;

#[cfg(test)]
#[path = "agy_dashboard_projects_tests.rs"]
mod projects_tests;
