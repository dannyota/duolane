use super::*;
#[path = "agy_cards.rs"]
mod cards;
#[path = "agy_code.rs"]
mod code;
#[path = "agy_dashboard.rs"]
mod dashboard;
#[path = "agy_details.rs"]
mod details;
#[path = "agy_bridge_input.rs"]
mod input;
#[path = "agy_mouse.rs"]
mod mouse;
#[path = "agy_output.rs"]
mod output;
#[path = "agy_bridge_loop.rs"]
pub(super) mod screen_loop;
#[path = "agy_selection.rs"]
mod selection;
#[path = "agy_bridge_usage.rs"]
mod usage;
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

fn run_session<R>(
    hub: &crate::agy::Bridge,
    restore: impl FnOnce(Option<input::EventSource>),
    body: impl FnOnce(&mut dashboard::Dashboard, &mut Option<input::EventSource>) -> R,
) -> R {
    struct SessionGuard<'a, F: FnOnce(Option<input::EventSource>)> {
        hub: &'a crate::agy::Bridge,
        source: Option<input::EventSource>,
        restore: Option<F>,
    }
    impl<F: FnOnce(Option<input::EventSource>)> Drop for SessionGuard<'_, F> {
        fn drop(&mut self) {
            self.hub.begin_shutdown();
            if let Some(restore) = self.restore.take() {
                restore(self.source.take());
            }
        }
    }
    let mut dashboard = dashboard::Dashboard::default();
    let mut guard = SessionGuard {
        hub,
        source: None,
        restore: Some(restore),
    };
    let result = body(&mut dashboard, &mut guard.source);
    dashboard.usage.request_cancel();
    drop(guard);
    result
}

fn restore_once(entered: &AtomicBool, restore: impl FnOnce()) {
    if entered.swap(false, Ordering::AcqRel) {
        restore();
    }
}

fn restore_terminal_output(entered: &AtomicBool, writer: &mut impl io::Write) {
    restore_terminal_output_with(entered, writer, || {
        let _ = disable_raw_mode();
    });
}

fn restore_terminal_output_with(
    entered: &AtomicBool,
    writer: &mut impl io::Write,
    disable: impl FnOnce(),
) {
    restore_once(entered, || {
        disable();
        let _output = output::lock();
        let _ = execute!(
            writer,
            event::DisableFocusChange,
            event::DisableMouseCapture,
            event::DisableBracketedPaste,
            crossterm::cursor::Show,
            LeaveAlternateScreen
        );
    });
}

pub(crate) fn restore_terminal(entered: &AtomicBool) {
    let Some(_signal_guard) = SigttouGuard::new() else {
        return;
    };
    restore_terminal_output(entered, &mut io::stdout());
}

fn stop_input_and_restore(source: Option<input::EventSource>, restore: impl FnOnce()) {
    drop(source);
    restore();
}

fn quit_hint(running: u64, width: u16) -> String {
    let full = format!("{} tasks running. Stop the bridge? y/N", running);
    if cells::display_width(&full) <= usize::from(width) {
        full
    } else {
        "Stop? y/N".to_owned()
    }
}

#[derive(Default)]
struct QuitPrompt(
    Option<Option<uuid::Uuid>>,
    Vec<uuid::Uuid>,
    Option<((u16, u16), std::time::Instant)>,
);

impl QuitPrompt {
    fn open(&mut self, request: Option<uuid::Uuid>) {
        self.0 = Some(request);
        self.2 = None;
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
    fn mark_drawn(&mut self, size: (u16, u16), at: std::time::Instant, visible: bool) {
        if !visible || !self.is_open() {
            self.2 = None;
        } else if !self.2.is_some_and(|(old, _)| old == size) {
            self.2 = Some((size, at));
        }
    }
    fn can_confirm(&self, size: Option<(u16, u16)>, at: std::time::Instant) -> bool {
        self.2
            .is_some_and(|(drawn, stamp)| Some(drawn) == size && at >= stamp)
    }
    fn clear(&mut self) {
        self.0 = None;
        self.1.clear();
        self.2 = None;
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
    if key.kind == KeyEventKind::Release {
        return KeyAction::None;
    }
    let ctrl_c = key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL);
    let quit = ctrl_c || key.code == KeyCode::Char('q') && key.modifiers == KeyModifiers::NONE;
    if pending && key.code == KeyCode::Esc && key.modifiers == KeyModifiers::NONE {
        return KeyAction::Reject;
    }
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

#[derive(Default)]
struct ApprovalState {
    id: Option<uuid::Uuid>,
    generation: Option<u64>,
    size: Option<(u16, u16)>,
    code: Option<code::ApprovalCode>,
    typed: String,
    drawn: Option<std::time::Instant>,
}

impl ApprovalState {
    fn reset(&mut self) {
        self.typed.clear();
        self.drawn = None;
    }

    fn prepare_code(&mut self) {
        if self.drawn.is_none() {
            loop {
                let next = code::ApprovalCode::new();
                if !self
                    .code
                    .as_ref()
                    .is_some_and(|old| old.matches(next.as_str()))
                {
                    self.code = Some(next);
                    break;
                }
            }
        }
    }

    fn reconcile(&mut self, id: Option<uuid::Uuid>, generation: u64, size: (u16, u16)) {
        if self.id != id || self.generation != Some(generation) || self.size != Some(size) {
            self.id = id;
            self.generation = Some(generation);
            self.size = Some(size);
            self.reset();
        }
    }

    fn event(&mut self, event: &Event) {
        if matches!(event, Event::Resize(_, _) | Event::Paste(_)) {
            self.reset();
        } else if matches!(event, Event::Key(key) if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL))
        {
            self.typed.clear();
        }
    }

    fn key(&mut self, key: KeyEvent, stamp: std::time::Instant) -> bool {
        if key.kind == KeyEventKind::Release || !self.drawn.is_some_and(|at| stamp >= at) {
            return false;
        }
        match (key.code, key.modifiers) {
            (KeyCode::Char(ch), KeyModifiers::NONE | KeyModifiers::SHIFT)
                if code::valid(ch) && self.typed.len() < 4 =>
            {
                self.typed.push(ch.to_ascii_uppercase())
            }
            (KeyCode::Backspace, KeyModifiers::NONE) => {
                self.typed.pop();
            }
            (KeyCode::Enter, KeyModifiers::NONE) => {
                let matches = self
                    .code
                    .as_ref()
                    .is_some_and(|code| code.matches(&self.typed));
                self.reset();
                return matches;
            }
            _ => self.reset(),
        }
        false
    }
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

pub(super) fn run(
    hub: crate::agy::Bridge,
    stop: &AtomicBool,
    entered: &AtomicBool,
    reader_stop: std::sync::Arc<AtomicBool>,
) -> Result<(), anyhow::Error> {
    run_session(
        &hub,
        |source| stop_input_and_restore(source, || restore_terminal(entered)),
        |dashboard, source_slot| {
            let ended = show(&hub, stop, entered, reader_stop, dashboard, source_slot);
            if ended.is_err() && crate::tui::Tty::remember().closed() {
                return Ok(());
            }
            ended
        },
    )
}

fn show(
    hub: &crate::agy::Bridge,
    stop: &AtomicBool,
    entered: &AtomicBool,
    reader_stop: std::sync::Arc<AtomicBool>,
    dashboard: &mut dashboard::Dashboard,
    source_slot: &mut Option<input::EventSource>,
) -> Result<(), anyhow::Error> {
    let mut terminal = None;
    let setup = (|| -> Result<(), anyhow::Error> {
        let _output = output::lock();
        if stop.load(Ordering::Acquire) {
            return Ok(());
        }
        enable_raw_mode()?;
        entered.store(true, Ordering::Release);
        execute!(
            io::stdout(),
            EnterAlternateScreen,
            event::EnableMouseCapture,
            event::EnableFocusChange,
            event::EnableBracketedPaste
        )?;
        terminal = Some(std::mem::ManuallyDrop::new(Terminal::new(
            CrosstermBackend::new(io::stdout()),
        )?));
        Ok(())
    })();
    setup?;
    if !entered.load(Ordering::Acquire) {
        return Ok(());
    }
    *source_slot = Some(input::EventSource::terminal(reader_stop));
    let terminal = terminal
        .as_mut()
        .ok_or_else(|| anyhow::anyhow!("terminal unavailable"))?;
    let source = source_slot
        .as_mut()
        .ok_or_else(|| anyhow::anyhow!("input unavailable"))?;
    output::run_loop_owned(
        hub,
        stop,
        terminal,
        source,
        &screen_loop::RealClock,
        &mut screen_loop::RealSize(std::io::stdin()),
        entered,
        dashboard,
    )
}

#[cfg(test)]
#[path = "agy_bridge_tests.rs"]
mod tests;
