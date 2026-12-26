use super::{MonitorApp, MonitorExit, MonitorPhase};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

const SLICE: Duration = Duration::from_millis(50);

pub(super) const CLOSED_LIMIT: Duration = Duration::from_secs(30);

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

    pub(super) fn finish(
        &mut self,
        ended: anyhow::Result<MonitorExit>,
        mut closed: impl FnMut() -> bool,
        closed_limit: Duration,
        force_quit: &AtomicBool,
        leave: impl FnOnce() -> std::io::Result<()>,
    ) -> anyhow::Result<MonitorExit> {
        let exit = ended.or_else(|error| {
            self.begin_shutdown();
            let lost = super::terminal_input::lost_terminal(&error);
            let mut closed = || lost || closed();
            if !self.server_stops(&mut closed, closed_limit, force_quit) {
                Ok(MonitorExit::ForceQuit)
            } else if closed() {
                Ok(MonitorExit::ShutdownComplete)
            } else {
                Err(error)
            }
        });
        let _ = leave();
        exit
    }

    fn server_stops(
        &self,
        mut closed: impl FnMut() -> bool,
        closed_limit: Duration,
        force_quit: &AtomicBool,
    ) -> bool {
        let mut closed_at = None;
        while !self.shutdown_is_complete() {
            if closed_at.is_none() && closed() {
                closed_at = Some(Instant::now());
            }
            let expired = closed_at.is_some_and(|at| at.elapsed() >= closed_limit);
            if expired || force_quit.load(Ordering::Acquire) {
                return false;
            }
            std::thread::sleep(SLICE.min(closed_limit));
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
        let brief = Duration::from_millis(1);
        assert!(!app.server_stops(|| true, brief, &keep));
        assert!(!app.server_stops(|| false, brief, &force));
        let mut looks = 0;
        let closes_later = || {
            looks += 1;
            looks > 2
        };
        assert!(!app.server_stops(closes_later, brief, &keep));

        held.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}")
            .unwrap();
        assert!(app.server_stops(|| true, TEST_WATCHDOG, &keep));
        let mut answer = String::new();
        client.read_to_string(&mut answer).unwrap();
        assert!(answer.starts_with("HTTP/1.1 200"));
    }

    #[test]
    fn a_decided_exit_survives_a_terminal_that_closes_afterwards() {
        let gone = std::cell::Cell::new(false);
        let force = AtomicBool::new(false);
        for decided in [
            MonitorExit::ForceQuit,
            MonitorExit::ShutdownComplete,
            MonitorExit::Detached,
        ] {
            gone.set(false);
            let mut app = crate::tui::mouse_tests::app();
            let exit = app.finish(
                Ok(decided),
                || gone.get(),
                CLOSED_LIMIT,
                &force,
                || {
                    gone.set(true);
                    Err(std::io::ErrorKind::BrokenPipe.into())
                },
            );
            assert_eq!(exit.unwrap(), decided);
            assert!(gone.get());
        }
        #[cfg(unix)]
        for limit in [Duration::ZERO, CLOSED_LIMIT] {
            let mut app = crate::tui::mouse_tests::app();
            let (completed, complete) = mpsc::channel();
            app.shutdown_complete = Some(complete);
            let expected = if limit.is_zero() {
                MonitorExit::ForceQuit
            } else {
                completed.send(()).unwrap();
                MonitorExit::ShutdownComplete
            };
            let write = std::io::Error::from_raw_os_error(libc::EIO);
            let exit = app.finish(
                Err(write.into()),
                || false,
                limit,
                &force,
                || Err(std::io::Error::from_raw_os_error(libc::EIO)),
            );
            assert_eq!(exit.unwrap(), expected);
        }
        gone.set(false);
        let mut app = crate::tui::mouse_tests::app();
        let failed = Err(anyhow::anyhow!("toy"));
        let exit = app.finish(
            failed,
            || gone.get(),
            CLOSED_LIMIT,
            &force,
            || {
                gone.set(true);
                Ok(())
            },
        );
        assert_eq!(exit.unwrap_err().to_string(), "toy");
    }

    #[cfg(unix)]
    #[derive(Clone, Copy, PartialEq)]
    enum Closes {
        BeforeSetup,
        BeforeDrawing,
        AfterAnotherError,
    }

    #[cfg(unix)]
    fn dashboard_exit(closes: Closes) -> anyhow::Result<MonitorExit> {
        use crate::monitor::snapshot::SnapshotUpdate;
        use std::os::fd::{FromRawFd, OwnedFd};
        let (mut master, mut slave) = (-1, -1);
        let null = std::ptr::null_mut();
        let opened = unsafe {
            libc::openpty(
                &mut master,
                &mut slave,
                null,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        assert_eq!(opened, 0);
        let (master, slave) =
            unsafe { (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave)) };
        let kept = (
            rustix::io::dup(std::io::stdin()).unwrap(),
            rustix::io::dup(std::io::stdout()).unwrap(),
        );
        rustix::stdio::dup2_stdin(&slave).unwrap();
        rustix::stdio::dup2_stdout(&slave).unwrap();

        let (shutdown, _stopped) = tokio::sync::oneshot::channel();
        let (completed, complete) = mpsc::channel();
        std::thread::spawn(move || {
            std::thread::sleep(TEST_WATCHDOG);
            let _ = completed.send(());
        });
        let registry = crate::registry::Registry::with_default_alias();
        let session = crate::tui::UiSession {
            shutdown: Some(shutdown),
            shutdown_complete: Some(complete),
            ..crate::tui::UiSession::mock(1, &registry)
        };
        let mut master = Some(master);
        if closes == Closes::BeforeSetup {
            crate::tui::terminal_input::remember_terminal();
            drop(master.take());
        }
        let state = crate::monitor::mock_state();
        let exit = crate::tui::run_monitor_within(
            || {
                if closes == Closes::AfterAnotherError {
                    let refuses_writes = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
                    rustix::stdio::dup2_stdout(&refuses_writes).unwrap();
                }
                drop(master.take());
                SnapshotUpdate::Live(state.clone().into())
            },
            session,
            Duration::from_millis(1),
        );
        rustix::stdio::dup2_stdin(&kept.0).unwrap();
        rustix::stdio::dup2_stdout(&kept.1).unwrap();
        exit
    }

    #[cfg(unix)]
    #[test]
    fn dashboard_of_a_closed_terminal_forces_the_quit_after_its_limit() {
        assert_eq!(CLOSED_LIMIT, Duration::from_secs(30));
        let exit = dashboard_exit(Closes::BeforeDrawing);
        assert_eq!(exit.unwrap(), MonitorExit::ForceQuit);
    }

    #[cfg(unix)]
    #[test]
    fn dashboard_checks_its_terminal_after_any_error() {
        let exit = dashboard_exit(Closes::AfterAnotherError);
        assert_eq!(exit.unwrap(), MonitorExit::ForceQuit);
    }

    #[cfg(unix)]
    #[test]
    fn terminal_that_closes_before_the_dashboard_starts_has_the_same_limit() {
        let exit = dashboard_exit(Closes::BeforeSetup);
        assert_eq!(exit.unwrap(), MonitorExit::ForceQuit);
    }
}
