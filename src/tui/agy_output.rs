use super::*;
use crate::tui::{clipboard, selection::Effect};
use std::sync::{Mutex, MutexGuard};
use std::time::Instant;

static OUTPUT: Mutex<()> = Mutex::new(());

pub(super) fn lock() -> MutexGuard<'static, ()> {
    OUTPUT.lock().unwrap_or_else(|error| error.into_inner())
}

#[derive(Default)]
pub(super) struct Notices(Option<(&'static str, Instant)>);

impl Notices {
    pub fn text(&self, now: Instant) -> Option<&'static str> {
        self.0
            .filter(|(_, at)| now.saturating_duration_since(*at) < Duration::from_secs(2))
            .map(|(text, _)| text)
    }

    pub fn send(
        &mut self,
        intent: Effect<()>,
        writer: &mut impl FnMut(&str) -> io::Result<clipboard::CopyResult>,
        now: impl FnOnce() -> Instant,
    ) -> bool {
        let result = match intent {
            Effect::Copy(text) => writer(&text),
            Effect::TooLarge => Ok(clipboard::CopyResult::TooLarge),
            _ => return false,
        };
        let now = now();
        let message = match result {
            Ok(clipboard::CopyResult::Sent) => "Copy sent to terminal",
            Ok(clipboard::CopyResult::TooLarge) => "Copy not sent: selection exceeds 64 KiB",
            Ok(clipboard::CopyResult::Empty) => return false,
            Err(_) => {
                self.0 = Some(("Copy request failed", now));
                return true;
            }
        };
        self.0 = Some((message, now));
        false
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn run_loop_owned<H: screen_loop::ScreenBridge>(
    hub: &H,
    stop: &AtomicBool,
    terminal: &mut Terminal<CrosstermBackend<Stdout>>,
    source: &mut impl screen_loop::Events,
    clock: &impl screen_loop::Clock,
    size: &mut impl screen_loop::TerminalSize<CrosstermBackend<Stdout>>,
    entered: &AtomicBool,
    dashboard: &mut dashboard::Dashboard,
) -> Result<(), anyhow::Error> {
    screen_loop::run_loop_with_dashboard(
        hub,
        stop,
        terminal,
        source,
        clock,
        size,
        &mut mouse::MouseState::default(),
        Some((entered, &mut |backend, text| {
            crate::tui::clipboard::send(backend, text)
        })),
        dashboard,
    )
}

#[cfg(test)]
#[path = "agy_output_tests.rs"]
mod tests;
