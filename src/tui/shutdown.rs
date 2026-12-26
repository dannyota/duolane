use super::terminal_input::interrupted;
use super::{MonitorApp, MonitorExit, MonitorPhase};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

const SLICE: Duration = Duration::from_millis(50);

const FORCED_EXIT: i32 = 130;

pub(super) const CLOSED_LIMIT: Duration = Duration::from_secs(30);

pub struct StopSignals {
    pub(super) requested: AtomicBool,
    pub(super) forced: AtomicBool,
}

impl StopSignals {
    pub fn received() -> &'static Self {
        static RECEIVED: StopSignals = StopSignals {
            requested: AtomicBool::new(false),
            forced: AtomicBool::new(false),
        };
        &RECEIVED
    }

    pub fn request(&self) {
        self.requested.store(true, Ordering::Release);
    }

    pub fn force(&self) {
        self.forced.store(true, Ordering::Release);
    }
}

pub fn force_quit() -> ! {
    #[cfg(unix)]
    crate::process_group::stop_children();
    if crossterm::terminal::is_raw_mode_enabled().unwrap_or(false) {
        let mut screen = std::io::stdout();
        super::pointer::reset_shape(&mut screen);
        super::input::restore_screen(&mut screen, true);
        let _ = crossterm::terminal::disable_raw_mode();
    }
    std::process::exit(FORCED_EXIT)
}

pub(super) fn force_asked() -> bool {
    StopSignals::received().forced.load(Ordering::Acquire) || interrupted()
}

fn close_then_stop(
    listeners: tokio::sync::oneshot::Sender<()>,
    stop: impl FnOnce(),
    mut forced: impl FnMut() -> bool + Send,
    quit: impl FnOnce() + Send,
) {
    let _ = listeners.send(());
    let (stopped, watched) = mpsc::channel::<()>();
    std::thread::scope(|scope| {
        let watch = move || {
            while watched.recv_timeout(SLICE) == Err(mpsc::RecvTimeoutError::Timeout) {
                if forced() {
                    return quit();
                }
            }
        };
        let _ = std::thread::Builder::new().spawn_scoped(scope, watch);
        stop();
        drop(stopped);
    });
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
        let Some(listeners) = self.shutdown.take() else {
            return self.stop_workers();
        };
        close_then_stop(
            listeners,
            || self.stop_workers(),
            force_asked,
            || force_quit(),
        );
    }

    fn stop_workers(&mut self) {
        self.accounts.shutdown();
        self.accounts.stop_action();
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
        gone: bool,
        closed: impl FnMut() -> bool,
        closed_limit: Duration,
        forced: impl FnMut() -> bool,
        leave: impl FnOnce() -> std::io::Result<()>,
    ) -> anyhow::Result<MonitorExit> {
        let exit = ended.or_else(|error| {
            self.begin_shutdown();
            if !self.server_stops(closed, closed_limit, forced) {
                Ok(MonitorExit::ForceQuit)
            } else if gone {
                Ok(MonitorExit::ShutdownComplete)
            } else {
                Err(error)
            }
        });
        let _ = leave();
        #[cfg(unix)]
        crate::process_group::stop_children();
        exit
    }

    fn server_stops(
        &self,
        mut closed: impl FnMut() -> bool,
        closed_limit: Duration,
        mut forced: impl FnMut() -> bool,
    ) -> bool {
        let mut closed_at = None;
        while !self.shutdown_is_complete() {
            if closed_at.is_none() && closed() {
                closed_at = Some(Instant::now());
            }
            let expired = closed_at.is_some_and(|at| at.elapsed() >= closed_limit);
            if expired || forced() {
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
        let (keep, force) = (|| false, || true);
        let brief = Duration::from_millis(1);
        assert!(!app.server_stops(|| true, brief, keep));
        assert!(!app.server_stops(|| false, brief, force));
        let mut looks = 0;
        let closes_later = || {
            looks += 1;
            looks > 2
        };
        assert!(!app.server_stops(closes_later, brief, keep));

        held.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}")
            .unwrap();
        assert!(app.server_stops(|| true, TEST_WATCHDOG, keep));
        let mut answer = String::new();
        client.read_to_string(&mut answer).unwrap();
        assert!(answer.starts_with("HTTP/1.1 200"));
    }

    #[test]
    fn a_decided_exit_survives_a_terminal_that_closes_afterwards() {
        for decided in [
            MonitorExit::ForceQuit,
            MonitorExit::ShutdownComplete,
            MonitorExit::Detached,
        ] {
            let mut app = crate::tui::mouse_tests::app();
            let leave = || Err(std::io::ErrorKind::BrokenPipe.into());
            let exit = app.finish(Ok(decided), false, || true, CLOSED_LIMIT, || false, leave);
            assert_eq!(exit.unwrap(), decided);
        }
    }

    #[test]
    fn only_a_terminal_that_was_gone_with_the_error_makes_it_a_normal_end() {
        let end = |gone: bool, limit: Duration| {
            let mut app = crate::tui::mouse_tests::app();
            let (completed, complete) = mpsc::channel();
            app.shutdown_complete = Some(complete);
            let running = limit.is_zero().then_some(completed);
            let error = Err(std::io::Error::from(std::io::ErrorKind::BrokenPipe).into());
            let exit = app.finish(error, gone, || true, limit, || false, || Ok(()));
            drop(running);
            exit
        };
        assert_eq!(
            end(true, CLOSED_LIMIT).unwrap(),
            MonitorExit::ShutdownComplete
        );
        assert!(end(false, CLOSED_LIMIT).is_err());
        for gone in [true, false] {
            let exit = end(gone, Duration::ZERO);
            assert_eq!(exit.unwrap(), MonitorExit::ForceQuit);
        }
    }

    #[test]
    fn listeners_close_first_and_a_forced_quit_does_not_wait_for_the_workers() {
        let (listeners, mut closed) = tokio::sync::oneshot::channel();
        let stop = || assert_eq!(closed.try_recv(), Ok(()));
        close_then_stop(
            listeners,
            stop,
            || true,
            || panic!("the workers had stopped"),
        );

        let (listeners, _closed) = tokio::sync::oneshot::channel();
        let (quit, asked) = mpsc::channel();
        let stuck = || asked.recv_timeout(TEST_WATCHDOG).unwrap();
        close_then_stop(listeners, stuck, || true, move || quit.send(()).unwrap());
    }

    #[cfg(unix)]
    #[derive(Clone, Copy, PartialEq)]
    enum Closes {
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
        let state = crate::monitor::mock_state();
        let exit = crate::tui::run_monitor_within(
            crate::tui::Tty::remember(),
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
}
