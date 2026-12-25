use super::{MonitorApp, MonitorPhase};
use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use std::io;
use std::time::{Duration, Instant};

pub(super) const QUIET: Duration = Duration::from_millis(150);
pub(super) const FLOOD: Duration = Duration::from_secs(1);

pub(super) trait Input {
    fn now(&self) -> Instant;
    fn waiting(&mut self, timeout: Duration) -> io::Result<bool>;
    fn read(&mut self) -> io::Result<Event>;
}

pub(super) struct TerminalInput;

impl Input for TerminalInput {
    fn now(&self) -> Instant {
        Instant::now()
    }

    fn waiting(&mut self, timeout: Duration) -> io::Result<bool> {
        event::poll(timeout)
    }

    fn read(&mut self) -> io::Result<Event> {
        event::read()
    }
}

pub(super) enum Settled {
    Quiet,
    Stopped(Event),
    Flooded,
}

pub(super) fn is_interrupt(event: &Event) -> bool {
    matches!(event, Event::Key(key) if key.kind == KeyEventKind::Press
        && key.code == KeyCode::Char('c')
        && key.modifiers.contains(KeyModifiers::CONTROL))
}

fn is_escape(event: &Event) -> bool {
    matches!(event, Event::Key(key) if key.kind == KeyEventKind::Press
        && key.code == KeyCode::Esc
        && key.modifiers == KeyModifiers::NONE)
}

pub(super) fn settle(
    input: &mut impl Input,
    stops: impl Fn(&Event) -> bool,
) -> io::Result<Settled> {
    let started = input.now();
    let mut last = started;
    loop {
        let now = input.now();
        if now.saturating_duration_since(started) >= FLOOD {
            return Ok(Settled::Flooded);
        }
        if !input.waiting((last + QUIET).saturating_duration_since(now))? {
            return Ok(Settled::Quiet);
        }
        let event = input.read()?;
        if stops(&event) {
            return Ok(Settled::Stopped(event));
        }
        if matches!(event, Event::Key(_) | Event::Paste(_)) {
            last = input.now();
        }
    }
}

pub(super) fn set_bracketed_paste(writer: &mut impl io::Write, on: bool) {
    let _ = if on {
        crossterm::execute!(writer, event::EnableBracketedPaste)
    } else {
        crossterm::execute!(writer, event::DisableBracketedPaste)
    };
}

pub(super) fn enable_modes(writer: &mut impl io::Write) -> io::Result<()> {
    crossterm::execute!(writer, event::EnableMouseCapture, event::EnableFocusChange)?;
    set_bracketed_paste(writer, true);
    Ok(())
}

pub(super) fn restore_screen(writer: &mut impl io::Write, modes: bool) {
    if modes {
        set_bracketed_paste(writer, false);
        let _ = crossterm::execute!(writer, event::DisableFocusChange);
        let _ = crossterm::execute!(writer, event::DisableMouseCapture);
    }
    let _ = crossterm::execute!(writer, crossterm::terminal::LeaveAlternateScreen);
}

impl MonitorApp {
    pub(super) fn after_handoff(&mut self, interrupted: bool) {
        if interrupted {
            self.begin_shutdown();
        }
    }

    pub(super) fn next_input(
        &mut self,
        input: &mut impl Input,
        timeout: Duration,
    ) -> io::Result<Option<Event>> {
        let quitting = self.phase == MonitorPhase::ConfirmingShutdown;
        let first = self.accounts.question_first_drawn(quitting);
        if first || self.accounts.input_flooded() {
            match settle(input, |event| is_interrupt(event) || is_escape(event))? {
                Settled::Quiet => self.accounts.set_input_flooded(false),
                Settled::Stopped(event) => {
                    self.accounts.set_input_flooded(false);
                    self.accounts.forget_question();
                    return Ok(Some(event));
                }
                Settled::Flooded => {
                    if quitting {
                        self.cancel_shutdown_confirmation();
                    } else if first {
                        self.accounts.close_flooded_question();
                    }
                    self.accounts.set_input_flooded(true);
                    return Ok(None);
                }
            }
        }
        if !input.waiting(timeout)? {
            return Ok(None);
        }
        let event = input.read()?;
        let typed = matches!(&event, Event::Key(key) if key.kind != KeyEventKind::Release)
            || matches!(event, Event::Paste(_));
        if typed
            && !is_interrupt(&event)
            && !is_escape(&event)
            && self.accounts.switcher_flooded(input.now())
        {
            self.accounts.set_input_flooded(true);
            return Ok(None);
        }
        Ok(Some(event))
    }

    pub(super) fn paste(&mut self, text: &str) {
        if self.usage_open
            && self.phase == MonitorPhase::Running
            && !self.show_help
            && !self.show_setup
            && self.accounts.typing()
        {
            for character in text.chars() {
                self.accounts.type_key(KeyCode::Char(character));
            }
        }
    }
}

#[cfg(test)]
pub(super) mod script {
    use super::*;
    use crossterm::event::KeyEvent;
    use std::collections::VecDeque;

    pub(in crate::tui) struct Script {
        start: Instant,
        now: Instant,
        events: VecDeque<(u64, Event)>,
    }

    pub(in crate::tui) fn key(code: KeyCode) -> Event {
        Event::Key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    pub(in crate::tui) fn interrupt() -> Event {
        Event::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL))
    }

    impl Script {
        pub(in crate::tui) fn new(events: impl IntoIterator<Item = (u64, Event)>) -> Self {
            let start = Instant::now();
            Self {
                start,
                now: start,
                events: events.into_iter().collect(),
            }
        }

        pub(in crate::tui) fn left(&self) -> usize {
            self.events.len()
        }

        pub(in crate::tui) fn elapsed(&self) -> Duration {
            self.now - self.start
        }
    }

    impl Input for Script {
        fn now(&self) -> Instant {
            self.now
        }

        fn waiting(&mut self, timeout: Duration) -> io::Result<bool> {
            let limit = self.now + timeout;
            let next = self.events.front();
            let next = next.map(|(at, _)| self.start + Duration::from_millis(*at));
            let ready = next.is_some_and(|next| next <= limit);
            self.now = self.now.max(next.filter(|_| ready).unwrap_or(limit));
            assert!(self.elapsed() < Duration::from_secs(60));
            Ok(ready)
        }

        fn read(&mut self) -> io::Result<Event> {
            Ok(self.events.pop_front().unwrap().1)
        }
    }
}
