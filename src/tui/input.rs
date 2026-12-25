use super::MonitorApp;
use crossterm::event::{self, Event, KeyCode, KeyModifiers};
use std::io;
use std::time::Duration;

pub(super) trait Input {
    fn waiting(&mut self, timeout: Duration) -> io::Result<bool>;
    fn read(&mut self) -> io::Result<Event>;
}

pub(super) struct TerminalInput;

impl Input for TerminalInput {
    fn waiting(&mut self, timeout: Duration) -> io::Result<bool> {
        event::poll(timeout)
    }

    fn read(&mut self) -> io::Result<Event> {
        event::read()
    }
}

pub(super) fn discard_waiting(input: &mut impl Input) -> io::Result<Option<Event>> {
    let mut interrupt = None;
    while input.waiting(Duration::ZERO)? {
        let found = input.read()?;
        if let Event::Key(key) = &found
            && key.code == KeyCode::Char('c')
            && key.modifiers.contains(KeyModifiers::CONTROL)
        {
            interrupt = Some(found);
        }
    }
    Ok(interrupt)
}

impl MonitorApp {
    pub(super) fn next_input(
        &mut self,
        input: &mut impl Input,
        timeout: Duration,
    ) -> io::Result<Option<Event>> {
        if self.accounts.confirmation_first_drawn()
            && let Some(interrupt) = discard_waiting(input)?
        {
            return Ok(Some(interrupt));
        }
        if input.waiting(timeout)? {
            input.read().map(Some)
        } else {
            Ok(None)
        }
    }
}
