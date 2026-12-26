use crate::process_group::Children;
use anyhow::Result;
use std::fs::File;
use std::process::{Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

pub(crate) fn inherit_login_lock(command: &mut Command, lock: &File) -> Result<()> {
    use std::os::unix::process::CommandExt;
    let fd = rustix::io::fcntl_dupfd_cloexec(lock, 3)?;
    unsafe {
        command.pre_exec(move || {
            rustix::io::fcntl_setfd(&fd, rustix::io::FdFlags::empty()).map_err(Into::into)
        });
    }
    Ok(())
}

pub(crate) const STOP_GRACE: Duration = Duration::from_secs(5);
pub(crate) const HANDOFF: &str = "DUOLANE_HANDOFF";

fn handed_off() -> bool {
    let monitor = rustix::process::getppid().map(|pid| pid.as_raw_pid().to_string());
    monitor.is_some() && std::env::var(HANDOFF).ok() == monitor
}

pub(crate) fn run_bounded(
    command: &mut Command,
    timeout: Duration,
    cancelled: &AtomicBool,
) -> Result<Option<ExitStatus>> {
    if cancelled.load(Ordering::Relaxed) {
        return Ok(None);
    }
    let deadline = Instant::now() + timeout;
    let stop = || cancelled.load(Ordering::Relaxed) || Instant::now() >= deadline;
    command.stdin(Stdio::null());
    if handed_off() {
        return run(command, stop, Duration::ZERO);
    }
    let mut group = Children::of_process().spawn(command)?;
    poll(|| group.try_reap(), stop)
}

pub(crate) fn run_in_terminal(
    command: &mut Command,
    cancelled: &AtomicBool,
    grace: Duration,
) -> Result<Option<ExitStatus>> {
    let stop = || cancelled.load(Ordering::Relaxed);
    if stop() {
        return Ok(None);
    }
    run(command, stop, grace)
}

fn run(
    command: &mut Command,
    stop: impl Fn() -> bool,
    grace: Duration,
) -> Result<Option<ExitStatus>> {
    let mut child = command.spawn()?;
    let status = poll(|| child.try_wait(), stop);
    if !matches!(status, Ok(Some(_))) {
        if let Some(pid) = rustix::process::Pid::from_raw(child.id() as i32) {
            let _ = rustix::process::kill_process(pid, rustix::process::Signal::TERM);
        }
        let deadline = Instant::now() + grace;
        let late = || Instant::now() >= deadline;
        if !matches!(poll(|| child.try_wait(), late), Ok(Some(_))) {
            child.kill()?;
            child.wait()?;
        }
    }
    status
}

fn poll(
    mut exited: impl FnMut() -> std::io::Result<Option<ExitStatus>>,
    stop: impl Fn() -> bool,
) -> Result<Option<ExitStatus>> {
    loop {
        if let Some(status) = exited()? {
            return Ok(Some(status));
        }
        if stop() {
            return Ok(None);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, PipeReader, Read};
    use std::sync::mpsc;

    const WATCHDOG: Duration = crate::test_watchdog::TEST_WATCHDOG;

    fn shell(script: &str) -> (Command, PipeReader) {
        let (reader, writer) = std::io::pipe().unwrap();
        let mut command = Command::new("/bin/sh");
        command
            .args(["-c", script])
            .stdout(writer)
            .stderr(Stdio::null());
        (command, reader)
    }

    fn assert_group_gone(mut reader: impl Read + Send + 'static) {
        let (done, closed) = mpsc::channel();
        std::thread::spawn(move || done.send(reader.read_to_end(&mut Vec::new()).is_ok()));
        assert!(closed.recv_timeout(WATCHDOG).unwrap());
        let left = rustix::process::wait(rustix::process::WaitOptions::NOHANG);
        assert!(left.is_err(), "child was not reaped");
    }

    #[test]
    fn bounded_run_returns_the_exit_status() {
        let (mut command, _reader) = shell("exit 3");
        let cancelled = AtomicBool::new(false);
        let status = run_bounded(&mut command, WATCHDOG, &cancelled).unwrap();
        assert_eq!(status.and_then(|status| status.code()), Some(3));
    }

    #[test]
    fn bounded_run_stops_at_the_deadline() {
        let (mut command, reader) = shell("sleep 90 & wait");
        let cancelled = AtomicBool::new(false);
        let status = run_bounded(&mut command, Duration::from_millis(100), &cancelled).unwrap();
        drop(command);
        assert!(status.is_none());
        assert_group_gone(reader);
    }

    #[test]
    fn bounded_run_reaches_a_member_that_joins_after_the_first_kill() {
        let (mut command, _reader) = shell("exec sleep 90");
        let cancelled = AtomicBool::new(false);
        let late = crate::process_group::probe::LateMembers::join(1);
        let started = Instant::now();
        run_bounded(&mut command, Duration::from_millis(100), &cancelled).unwrap();
        assert!(started.elapsed() < crate::process_group::probe::WATCHDOG);
        late.assert_killed();
    }

    #[test]
    fn bounded_run_kills_the_process_group_on_a_signal() {
        let (mut command, reader) = shell("sleep 90 & echo ready; wait");
        let cancelled = std::sync::Arc::new(AtomicBool::new(false));
        let flag = cancelled.clone();
        let (send, ready) = mpsc::channel();
        std::thread::spawn(move || {
            let mut reader = BufReader::new(reader);
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            flag.store(true, Ordering::Relaxed);
            send.send(reader)
        });
        let status = run_bounded(&mut command, Duration::from_secs(120), &cancelled).unwrap();
        drop(command);
        assert!(status.is_none());
        assert_group_gone(ready.recv_timeout(WATCHDOG).unwrap());
    }

    fn stopped_in_terminal(script: &str, grace: Duration) -> String {
        let (mut command, reader) = shell(script);
        let cancelled = std::sync::Arc::new(AtomicBool::new(false));
        let flag = cancelled.clone();
        let (send, said) = mpsc::channel();
        std::thread::spawn(move || {
            let mut reader = BufReader::new(reader);
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            flag.store(true, Ordering::Relaxed);
            let mut rest = String::new();
            reader.read_to_string(&mut rest).unwrap();
            send.send(rest)
        });
        let (send, done) = mpsc::channel();
        std::thread::spawn(move || {
            let status = run_in_terminal(&mut command, &cancelled, grace).unwrap();
            drop(command);
            send.send(status.is_none())
        });
        assert!(
            done.recv_timeout(WATCHDOG)
                .expect("the child was not stopped")
        );
        said.recv_timeout(WATCHDOG).unwrap()
    }

    #[test]
    fn a_stopped_terminal_run_sends_sigterm_first() {
        let script =
            "trap 'echo term; kill $!; exit 0' TERM; sleep 90 >/dev/null & echo ready; wait";
        assert!(stopped_in_terminal(script, WATCHDOG * 2) == "term\n");
    }

    #[test]
    fn a_stopped_terminal_run_kills_a_child_that_ignores_sigterm() {
        let script = "trap '' TERM; echo ready; exec sleep 90";
        assert!(stopped_in_terminal(script, Duration::from_millis(100)).is_empty());
    }
}
