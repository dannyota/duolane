use super::*;
#[path = "agy_dashboard.rs"]
mod dashboard;
#[path = "agy_details.rs"]
mod details;
use crossterm::event::KeyEvent;
use ratatui::text::Span;
use std::sync::atomic::{AtomicBool, Ordering};

fn path_text(path: &std::path::Path, home: Option<&std::path::Path>) -> String {
    if let Some(rest) = home.and_then(|home| path.strip_prefix(home).ok()) {
        return format!("~/{}", rest.to_string_lossy());
    }
    path.to_string_lossy().into_owned()
}

fn cancel_prompt(id: uuid::Uuid, session: &str, project: &str, width: usize) -> Option<String> {
    let suffix = format!(" · {}? y/N", &id.to_string()[..8]);
    let fixed = cells::display_width("Cancel  · ") + cells::display_width(&suffix);
    let available = width.checked_sub(fixed)?;
    let session_width = cells::display_width(session).min(available.div_ceil(2));
    let project_width = cells::display_width(project).min(available - session_width);
    Some(format!(
        "Cancel {} · {}{}",
        agy_text::fit(session, session_width),
        agy_text::fit(project, project_width),
        suffix
    ))
}

struct SigttouGuard(libc::sigset_t);

impl SigttouGuard {
    fn new() -> Option<Self> {
        unsafe {
            let mut signals = std::mem::zeroed();
            let mut previous = std::mem::zeroed();
            if libc::sigemptyset(&mut signals) != 0
                || libc::sigaddset(&mut signals, libc::SIGTTOU) != 0
                || libc::pthread_sigmask(libc::SIG_BLOCK, &signals, &mut previous) != 0
            {
                return None;
            }
            Some(Self(previous))
        }
    }
}

impl Drop for SigttouGuard {
    fn drop(&mut self) {
        unsafe {
            libc::pthread_sigmask(libc::SIG_SETMASK, &self.0, std::ptr::null_mut());
        }
    }
}

struct BridgeTerminalGuard<'a> {
    hub: &'a crate::agy::Bridge,
    terminal: Option<std::mem::ManuallyDrop<Terminal<CrosstermBackend<Stdout>>>>,
}

impl Drop for BridgeTerminalGuard<'_> {
    fn drop(&mut self) {
        self.hub.begin_shutdown();
        let Some(_signal_guard) = SigttouGuard::new() else {
            return;
        };
        let _ = disable_raw_mode();
        let _ = execute!(
            io::stdout(),
            event::DisableBracketedPaste,
            crossterm::cursor::Show,
            LeaveAlternateScreen
        );
    }
}

#[derive(Default)]
struct QuitPrompt(Option<Option<uuid::Uuid>>, Vec<uuid::Uuid>);

impl QuitPrompt {
    fn open(&mut self, request: Option<uuid::Uuid>) {
        self.0 = Some(request);
    }
    fn is_open(&self) -> bool {
        self.0.is_some()
    }
    fn valid(&self, request: Option<uuid::Uuid>) -> bool {
        self.0 == Some(request)
    }
    fn reconcile(&mut self, request: Option<uuid::Uuid>) {
        if self.is_open() && !self.valid(request) {
            self.0 = None;
        }
    }
    fn bind_running(&mut self, ids: Vec<uuid::Uuid>) {
        self.1 = ids;
    }
    fn reconcile_running(&mut self, ids: &[uuid::Uuid]) {
        if self.is_open() && self.1 != ids {
            self.clear();
        }
    }
    fn clear(&mut self) {
        self.0 = None;
        self.1.clear();
    }
}

#[derive(Debug, PartialEq, Eq)]
enum KeyAction {
    Quit,
    ShowPrompt,
    ClearPrompt,
    Reject,
    Review,
    None,
}

fn key_action(
    key: KeyEvent,
    pending: bool,
    review: bool,
    confirming: bool,
    running: u64,
) -> KeyAction {
    let ctrl_c = key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL);
    let quit = ctrl_c || key.code == KeyCode::Char('q') && key.modifiers == KeyModifiers::NONE;
    if confirming {
        return if key.code == KeyCode::Char('y') && key.modifiers == KeyModifiers::NONE {
            KeyAction::Quit
        } else {
            KeyAction::ClearPrompt
        };
    }
    if pending && !ctrl_c {
        return if !review && key.code == KeyCode::Esc && key.modifiers == KeyModifiers::NONE {
            KeyAction::Reject
        } else {
            KeyAction::Review
        };
    }
    if quit {
        if running == 0 {
            KeyAction::Quit
        } else {
            KeyAction::ShowPrompt
        }
    } else {
        KeyAction::None
    }
}

#[derive(Debug, PartialEq, Eq)]
enum QueueAction {
    Reject,
    Disarm,
    Ignore,
}

fn queued_action(input: &Event) -> QueueAction {
    match input {
        Event::Key(key) if key.kind == KeyEventKind::Press => {
            if key.code == KeyCode::Esc && key.modifiers == KeyModifiers::NONE {
                QueueAction::Reject
            } else {
                QueueAction::Disarm
            }
        }
        Event::Paste(_) => QueueAction::Disarm,
        _ => QueueAction::Ignore,
    }
}

#[derive(Default)]
struct ApprovalState {
    shown: Option<(uuid::Uuid, std::time::Instant)>,
    armed: Option<(uuid::Uuid, Option<std::time::Instant>)>,
}

impl ApprovalState {
    fn draw(&mut self, id: Option<uuid::Uuid>, full: bool, now: std::time::Instant) -> bool {
        let current = id.filter(|_| full);
        if self.shown.map(|(id, _)| id) != current {
            self.shown = current.map(|id| (id, now));
            self.armed = None;
        }
        if let Some((armed_id, drawn)) = &mut self.armed {
            if Some(*armed_id) != current {
                self.armed = None;
            } else if drawn.is_none() {
                *drawn = Some(now);
                return true;
            }
        }
        false
    }

    fn key(&mut self, id: uuid::Uuid, key: KeyEvent, now: std::time::Instant) -> bool {
        if self.armed.is_some_and(|(armed_id, _)| armed_id != id) {
            self.armed = None;
        }
        match (key.code, key.modifiers) {
            (KeyCode::Char('A'), KeyModifiers::SHIFT | KeyModifiers::NONE) => {
                if self
                    .shown
                    .is_some_and(|(shown_id, first)| shown_id == id && allow_ready(first, now))
                    && self.armed.is_none()
                {
                    self.armed = Some((id, None));
                }
                false
            }
            (KeyCode::Enter, KeyModifiers::NONE) => {
                self.armed.take().is_some_and(|(armed_id, drawn)| {
                    armed_id == id
                        && drawn.is_some_and(|first| {
                            now.saturating_duration_since(first) >= Duration::from_millis(300)
                        })
                })
            }
            _ => {
                self.armed = None;
                false
            }
        }
    }
}

fn allow_ready(first_shown: std::time::Instant, now: std::time::Instant) -> bool {
    now.saturating_duration_since(first_shown) >= Duration::from_millis(750)
}

fn track_request(
    shown: &mut Option<(uuid::Uuid, std::time::Instant)>,
    current: Option<uuid::Uuid>,
    now: std::time::Instant,
) -> bool {
    if shown.as_ref().map(|(id, _)| *id) == current {
        return false;
    }
    *shown = current.map(|id| (id, now));
    current.is_some()
}

fn reconcile_prompts(
    dashboard: &mut dashboard::Dashboard,
    confirming: &mut QuitPrompt,
    screen: &crate::agy::Screen,
    pending: Option<uuid::Uuid>,
) {
    confirming.reconcile(pending);
    confirming.reconcile_running(&dashboard::running_ids(screen));
    if pending.is_some() {
        dashboard.dismiss_prompt();
    }
}

pub(super) fn run(hub: crate::agy::Bridge, stop: &AtomicBool) -> Result<(), anyhow::Error> {
    let mut guard = BridgeTerminalGuard {
        hub: &hub,
        terminal: None,
    };
    enable_raw_mode()?;
    execute!(
        io::stdout(),
        EnterAlternateScreen,
        event::EnableBracketedPaste
    )?;
    guard.terminal = Some(std::mem::ManuallyDrop::new(Terminal::new(
        CrosstermBackend::new(io::stdout()),
    )?));
    let mut confirming = QuitPrompt::default();
    let mut dashboard = dashboard::Dashboard::default();
    let mut shown = None;
    let mut approval = ApprovalState::default();
    loop {
        if stop.load(Ordering::Acquire) {
            return Ok(());
        }
        let activity = hub.activity();
        if activity.running == 0 {
            confirming.clear();
        }
        let (width, height) = crossterm::terminal::size()?;
        let summary = hub.screen(None);
        let screen = match dashboard.events_selection(width, height, &summary) {
            Some(id) => hub.screen(Some(id)),
            None => summary,
        };
        let pending = if hub.review() {
            screen.pending.clone()
        } else {
            None
        };
        reconcile_prompts(
            &mut dashboard,
            &mut confirming,
            &screen,
            pending.as_ref().map(|request| request.id),
        );
        if approval
            .armed
            .is_some_and(|(id, _)| Some(id) != pending.as_ref().map(|request| request.id))
        {
            approval.armed = None;
        }
        let mut review = None;
        let terminal = guard
            .terminal
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("terminal unavailable"))?;
        terminal.draw(|frame| {
            let area = frame.area();
            let hint = if confirming.is_open() {
                format!("{} tasks running. Stop the bridge? y/N", activity.running)
            } else if pending.is_some() {
                "Ctrl+C: quit".to_owned()
            } else {
                "q / Ctrl+C: quit".to_owned()
            };
            dashboard::render(frame, &screen, &mut dashboard, hub.review());
            if confirming.is_open() {
                frame.render_widget(
                    Paragraph::new(hint),
                    Rect::new(area.x, area.bottom().saturating_sub(1), area.width, 1),
                );
            }
            if let Some(pending) = &pending {
                let dialog = Rect::new(
                    area.x,
                    area.y + area.height.min(2),
                    area.width,
                    area.height.saturating_sub(3),
                );
                review = agy::render(
                    frame,
                    dialog,
                    pending.id,
                    &pending.workspace,
                    &pending.details,
                    approval.armed.is_some_and(|(id, _)| id == pending.id),
                );
            }
        })?;
        let armed_drawn = approval.draw(
            pending.as_ref().map(|request| request.id),
            review.is_some(),
            std::time::Instant::now(),
        );
        let new_request = track_request(
            &mut shown,
            pending.as_ref().map(|request| request.id),
            std::time::Instant::now(),
        );
        if new_request || armed_drawn {
            for _ in 0..256 {
                if !event::poll(Duration::ZERO)? {
                    break;
                }
                let input = event::read()?;
                if armed_drawn && !new_request {
                    match queued_action(&input) {
                        QueueAction::Reject => {
                            approval.armed = None;
                            if let Some(pending) = &pending {
                                hub.decide_permission(pending.id, false);
                            }
                        }
                        QueueAction::Disarm => approval.armed = None,
                        QueueAction::Ignore => {}
                    }
                }
            }
        }
        if event::poll(Duration::from_millis(250))? {
            let input = event::read()?;
            if matches!(input, Event::Paste(_)) {
                approval.armed = None;
            }
            if let Event::Key(key) = input
                && key.kind == KeyEventKind::Press
            {
                let current = if hub.review() {
                    hub.pending_permission().map(|request| request.id)
                } else {
                    None
                };
                if current != pending.as_ref().map(|request| request.id) {
                    confirming.reconcile(current);
                    dashboard.dismiss_prompt();
                    approval.armed = None;
                    continue;
                }
                if pending.is_none() && !confirming.is_open() {
                    let latest = hub.screen(None);
                    if hub.review() && latest.pending.is_some() {
                        dashboard.dismiss_prompt();
                        continue;
                    }
                    dashboard.validate_prompt_size(crossterm::terminal::size());
                    match dashboard.key(key, &latest, false) {
                        dashboard::Action::Quit => return Ok(()),
                        dashboard::Action::Cancel(id) => {
                            if hub.cancel_task(id) != crate::agy::CancelOutcome::Requested {
                                dashboard.note_finished();
                            }
                        }
                        dashboard::Action::None => {}
                    }
                    continue;
                }
                if confirming.is_open() {
                    let latest = hub.screen(None);
                    confirming.reconcile_running(&dashboard::running_ids(&latest));
                    if !confirming.is_open() {
                        continue;
                    }
                }
                let action = key_action(
                    key,
                    pending.is_some(),
                    review.is_some(),
                    confirming.valid(current),
                    hub.activity().running,
                );
                if action != KeyAction::Review {
                    approval.armed = None;
                }
                match action {
                    KeyAction::Quit => return Ok(()),
                    KeyAction::ShowPrompt => {
                        confirming.open(current);
                        confirming.bind_running(dashboard::running_ids(&hub.screen(None)));
                    }
                    KeyAction::ClearPrompt => confirming.clear(),
                    KeyAction::Reject => {
                        if let Some(pending) = &pending {
                            hub.decide_permission(pending.id, false);
                        }
                    }
                    KeyAction::Review => {
                        if let Some(pending) = &pending {
                            let approve = approval.key(pending.id, key, std::time::Instant::now());
                            if approve
                                || key.code == KeyCode::Esc && key.modifiers == KeyModifiers::NONE
                            {
                                agy::decide(
                                    &hub,
                                    review.as_ref(),
                                    key,
                                    true,
                                    crossterm::terminal::size(),
                                );
                            }
                        }
                    }
                    KeyAction::None => {}
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "agy_bridge_tests.rs"]
mod tests;
