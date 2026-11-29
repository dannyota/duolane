use super::*;
use crossterm::event::KeyEvent;
use ratatui::text::Span;
use std::{
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

struct BridgeTerminalGuard<'a> {
    hub: &'a crate::agy::Hub,
    terminal: Option<std::mem::ManuallyDrop<Terminal<CrosstermBackend<Stdout>>>>,
}

impl Drop for BridgeTerminalGuard<'_> {
    fn drop(&mut self) {
        self.hub.begin_shutdown();
        let _ = disable_raw_mode();
        let _ = execute!(
            io::stdout(),
            event::DisableBracketedPaste,
            crossterm::cursor::Show,
            LeaveAlternateScreen
        );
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
        } else if quit {
            KeyAction::ShowPrompt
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

fn render_header(frame: &mut ratatui::Frame<'_>, workspace: &str) {
    let area = frame.area();
    if area.height == 0 {
        return;
    }
    let text = crate::text::terminal_text(&format!("Antigravity bridge {workspace}"));
    let width = usize::from(area.width);
    let rendered = if Span::raw(text.as_str()).width() <= width {
        text
    } else if width == 0 {
        String::new()
    } else {
        let mut result = String::new();
        let mut used = 0;
        for ch in text.chars() {
            let char_width = Span::raw(ch.to_string()).width();
            if used + char_width > width - 1 {
                break;
            }
            result.push(ch);
            used += char_width;
        }
        result.push('…');
        result
    };
    frame.render_widget(
        Paragraph::new(rendered),
        Rect::new(area.x, area.y, area.width, 1),
    );
}

pub(super) fn run(
    hub: crate::agy::Hub,
    workspace: &Path,
    stop: &AtomicBool,
) -> Result<(), anyhow::Error> {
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
    let mut confirming = false;
    let mut shown = None;
    let mut approval = ApprovalState::default();
    loop {
        if stop.load(Ordering::Acquire) {
            return Ok(());
        }
        let activity = hub.activity();
        if activity.running == 0 {
            confirming = false;
        }
        let pending = hub.pending_permission();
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
            render_header(frame, &workspace.to_string_lossy());
            if area.height > 1 {
                frame.render_widget(
                    Paragraph::new(format!(
                        "Running {}  Pending permissions {}  Completed {}  Failed {}  Cancelled {}",
                        activity.running,
                        activity.pending_permissions,
                        activity.completed,
                        activity.failed,
                        activity.cancelled
                    )),
                    Rect::new(area.x, area.y + 1, area.width, 1),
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
                    &pending.details,
                    approval.armed.is_some_and(|(id, _)| id == pending.id),
                );
            }
            if area.height > 0 {
                let hint = if confirming {
                    format!(
                        "Quit cancels {} running task(s). Press y to quit, any other key to stay.",
                        activity.running
                    )
                } else if pending.is_some() {
                    "Ctrl+C: quit".to_owned()
                } else {
                    "q / Ctrl+C: quit".to_owned()
                };
                if !hint.is_empty() {
                    frame.render_widget(
                        Paragraph::new(hint),
                        Rect::new(area.x, area.y + area.height - 1, area.width, 1),
                    );
                }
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
                let action = key_action(
                    key,
                    pending.is_some(),
                    review.is_some(),
                    confirming,
                    hub.activity().running,
                );
                if action != KeyAction::Review {
                    approval.armed = None;
                }
                match action {
                    KeyAction::Quit => return Ok(()),
                    KeyAction::ShowPrompt => confirming = true,
                    KeyAction::ClearPrompt => confirming = false,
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
mod tests {
    use super::*;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use ratatui::{Terminal, backend::TestBackend};

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    #[test]
    fn quit_without_running_tasks_is_immediate() {
        assert_eq!(
            key_action(key(KeyCode::Char('q')), false, false, false, 0),
            KeyAction::Quit
        );
    }

    #[test]
    fn running_tasks_require_confirmation_and_escape_cancels() {
        let quit = key(KeyCode::Char('q'));
        assert_eq!(
            key_action(quit, false, false, false, 2),
            KeyAction::ShowPrompt
        );
        assert_eq!(
            key_action(key(KeyCode::Esc), false, false, true, 2),
            KeyAction::ClearPrompt
        );
        for _ in 0..4 {
            assert_eq!(
                key_action(quit, false, false, true, 2),
                KeyAction::ShowPrompt
            );
        }
        assert_eq!(
            key_action(key(KeyCode::Char('y')), false, false, true, 2),
            KeyAction::Quit
        );
    }

    #[test]
    fn escape_clears_quit_prompt_before_rejecting_permission() {
        let escape = key(KeyCode::Esc);
        assert_eq!(
            key_action(escape, true, false, true, 2),
            KeyAction::ClearPrompt
        );
        assert_eq!(key_action(escape, true, false, false, 2), KeyAction::Reject);
    }

    #[test]
    fn new_request_resets_allow_delay() {
        let start = std::time::Instant::now();
        let first = uuid::Uuid::new_v4();
        let second = uuid::Uuid::new_v4();
        let mut shown = None;
        assert!(track_request(&mut shown, Some(first), start));
        assert!(!allow_ready(
            shown.unwrap().1,
            start + Duration::from_millis(100)
        ));
        assert!(allow_ready(
            shown.unwrap().1,
            start + Duration::from_millis(800)
        ));
        let next = start + Duration::from_millis(800);
        assert!(track_request(&mut shown, Some(second), next));
        assert!(!allow_ready(
            shown.unwrap().1,
            next + Duration::from_millis(100)
        ));
    }

    #[test]
    fn fresh_zero_running_quits_without_prompt() {
        assert_eq!(
            key_action(key(KeyCode::Char('q')), false, false, false, 0),
            KeyAction::Quit
        );
    }

    #[test]
    fn approval_requires_fresh_two_key_sequence_for_same_request() {
        let first = uuid::Uuid::new_v4();
        let second = uuid::Uuid::new_v4();
        let a = key(KeyCode::Char('A'));
        let enter = key(KeyCode::Enter);
        let start = std::time::Instant::now();
        let now = start + Duration::from_millis(800);
        let mut state = ApprovalState::default();
        state.draw(Some(first), true, start);
        for _ in 0..4 {
            assert!(!state.key(first, a, now));
        }
        state.armed = None;
        for _ in 0..4 {
            assert!(!state.key(first, enter, now));
        }
        assert!(!state.key(first, a, start + Duration::from_millis(100)));
        assert!(!state.key(first, enter, now));
        assert!(!state.key(first, a, now));
        state.draw(Some(first), true, now);
        assert!(state.key(first, enter, now + Duration::from_millis(400)));
        assert!(!state.key(first, a, now));
        state.draw(Some(second), true, now);
        assert!(!state.key(second, enter, now + Duration::from_millis(400)));
        state.draw(Some(first), true, start);
        assert!(!state.key(first, a, now));
        assert!(!state.key(first, key(KeyCode::Char('x')), now));
        assert!(!state.key(first, enter, now + Duration::from_millis(400)));
    }

    #[test]
    fn confirmation_requires_time_and_rendered_footer() {
        let start = std::time::Instant::now();
        let id = uuid::Uuid::new_v4();
        let mut state = ApprovalState::default();
        state.draw(Some(id), true, start);
        let a = key(KeyCode::Char('A'));
        let enter = key(KeyCode::Enter);
        assert!(!state.key(id, a, start + Duration::from_millis(800)));
        state.draw(Some(id), true, start + Duration::from_millis(801));
        assert!(!state.key(id, enter, start + Duration::from_millis(850)));
        assert!(!state.key(id, a, start + Duration::from_millis(900)));
        assert!(!state.key(id, enter, start + Duration::from_millis(1300)));
        assert!(!state.key(id, a, start + Duration::from_millis(1400)));
        state.draw(Some(id), true, start + Duration::from_millis(1401));
        assert!(state.key(id, enter, start + Duration::from_millis(1800)));
    }

    #[test]
    fn resize_prompt_does_not_start_allow_clock() {
        let start = std::time::Instant::now();
        let id = uuid::Uuid::new_v4();
        let mut state = ApprovalState::default();
        state.draw(Some(id), false, start);
        state.draw(Some(id), true, start + Duration::from_secs(5));
        assert!(!state.key(
            id,
            key(KeyCode::Char('A')),
            start + Duration::from_millis(5100)
        ));
        assert!(state.armed.is_none());
    }

    #[test]
    fn confirmation_delay_starts_when_footer_is_drawn() {
        let start = std::time::Instant::now();
        let id = uuid::Uuid::new_v4();
        let mut state = ApprovalState::default();
        state.draw(Some(id), true, start);
        let a = key(KeyCode::Char('A'));
        let enter = key(KeyCode::Enter);
        state.key(id, a, start + Duration::from_millis(800));
        state.draw(Some(id), true, start + Duration::from_millis(1100));
        assert!(!state.key(id, enter, start + Duration::from_millis(1200)));
        state.key(id, a, start + Duration::from_millis(1300));
        state.draw(Some(id), true, start + Duration::from_millis(1400));
        assert!(state.key(id, enter, start + Duration::from_millis(1800)));
    }

    #[test]
    fn queued_keys_reject_or_disarm_without_approval() {
        assert_eq!(
            queued_action(&Event::Key(key(KeyCode::Esc))),
            QueueAction::Reject
        );
        assert_eq!(
            queued_action(&Event::Key(key(KeyCode::Char('x')))),
            QueueAction::Disarm
        );
        assert_eq!(
            queued_action(&Event::Key(key(KeyCode::Enter))),
            QueueAction::Disarm
        );
    }

    #[test]
    fn header_sanitizes_and_ellipsizes_workspace() {
        let mut terminal = Terminal::new(TestBackend::new(28, 4)).unwrap();
        terminal
            .draw(|frame| render_header(frame, "/safe/\u{1b}long-workspace-name"))
            .unwrap();
        let buffer = terminal.backend().buffer();
        let text: String = (0..28).map(|x| buffer[(x, 0)].symbol()).collect();
        assert!(text.starts_with("Antigravity bridge /safe/"));
        assert!(text.ends_with('…'));
        assert!(!text.contains('\u{1b}'));
    }
}
