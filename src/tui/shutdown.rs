use super::{MonitorApp, MonitorPhase};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

const SLICE: Duration = Duration::from_millis(50);

pub(super) fn server_limit(terminal_closed: bool) -> Option<Duration> {
    terminal_closed.then_some(Duration::from_secs(30))
}

impl MonitorApp {
    pub(super) fn handle_ctrl_c(&mut self) -> bool {
        if self.phase == MonitorPhase::ShuttingDown {
            true
        } else {
            self.begin_shutdown();
            false
        }
    }

    pub(super) fn request_shutdown_confirmation(&mut self) {
        if self.phase == MonitorPhase::Running {
            self.phase = MonitorPhase::ConfirmingShutdown;
        }
    }

    pub(super) fn cancel_shutdown_confirmation(&mut self) {
        if self.phase == MonitorPhase::ConfirmingShutdown {
            self.phase = MonitorPhase::Running;
        }
    }

    pub(super) fn begin_shutdown(&mut self) {
        if self.phase == MonitorPhase::ShuttingDown {
            return;
        }
        self.phase = MonitorPhase::ShuttingDown;
        self.accounts.shutdown();
        self.accounts.stop_action();
        if let Some(shutdown) = self.shutdown.take() {
            let _ = shutdown.send(());
        }
    }

    pub(super) fn shutdown_is_complete(&self) -> bool {
        let Some(shutdown_complete) = &self.shutdown_complete else {
            return self.phase == MonitorPhase::ShuttingDown;
        };
        match shutdown_complete.try_recv() {
            Ok(()) | Err(mpsc::TryRecvError::Disconnected) => true,
            Err(mpsc::TryRecvError::Empty) => false,
        }
    }

    pub(super) fn server_stops_within(
        &self,
        limit: Option<Duration>,
        force_quit: &AtomicBool,
    ) -> bool {
        let started = Instant::now();
        while !self.shutdown_is_complete() {
            let left = limit.map_or(SLICE, |limit| limit.saturating_sub(started.elapsed()));
            if left.is_zero() || force_quit.load(Ordering::Acquire) {
                return false;
            }
            std::thread::sleep(left.min(SLICE));
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_watchdog::TEST_WATCHDOG;
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::Arc;

    #[test]
    fn a_held_request_delays_the_server_only_until_the_limit_or_a_forced_quit() {
        let upstream = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", upstream.local_addr().unwrap());
        unsafe { std::env::set_var("DUOLANE_ANTHROPIC_BASE_URL", base) };
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let listener = runtime
            .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
            .unwrap();
        let address = listener.local_addr().unwrap();
        let (shutdown, stopped) = tokio::sync::oneshot::channel();
        let (completed, complete) = mpsc::channel();
        let registry = Arc::new(crate::registry::Registry::with_default_alias());
        runtime.spawn(async move {
            let _ = crate::server::serve_listeners_with_registry(
                listener,
                None,
                None,
                registry,
                async move {
                    let _ = stopped.await;
                },
            )
            .await;
            let _ = completed.send(());
        });
        let mut client = TcpStream::connect(address).unwrap();
        let body = r#"{"model":"claude-sonnet-5-6","max_tokens":1,"messages":[]}"#;
        write!(
            client,
            "POST /v1/messages HTTP/1.1\r\nHost: {address}\r\nContent-Type: application/json\r\nx-api-key: toy\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        let (accepted, held) = mpsc::channel();
        std::thread::spawn(move || accepted.send(upstream.accept().unwrap().0));
        let mut held = held.recv_timeout(TEST_WATCHDOG).unwrap();

        let mut app = crate::tui::mouse_tests::app();
        app.shutdown = Some(shutdown);
        app.shutdown_complete = Some(complete);
        app.begin_shutdown();
        let (keep, force) = (AtomicBool::new(false), AtomicBool::new(true));
        assert!(!app.server_stops_within(Some(Duration::from_millis(1)), &keep));
        assert!(!app.server_stops_within(None, &force));

        held.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}")
            .unwrap();
        assert!(app.server_stops_within(Some(TEST_WATCHDOG), &keep));
        let mut answer = String::new();
        client.read_to_string(&mut answer).unwrap();
        assert!(answer.starts_with("HTTP/1.1 200"));
    }

    #[test]
    fn only_a_closed_terminal_limits_the_wait() {
        assert_eq!(server_limit(true), Some(Duration::from_secs(30)));
        assert_eq!(server_limit(false), None);
    }
}
