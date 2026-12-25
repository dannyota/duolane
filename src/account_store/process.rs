use anyhow::Result;
use std::fs::File;
use std::process::Command;
#[cfg(any(target_os = "macos", target_os = "linux"))]
use std::process::{Child, ExitStatus, Stdio};
#[cfg(any(target_os = "macos", target_os = "linux"))]
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(any(target_os = "macos", target_os = "linux"))]
use std::time::{Duration, Instant};

#[cfg(any(target_os = "macos", target_os = "linux"))]
const STOP_GRACE: Duration = Duration::from_secs(5);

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

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) fn run_bounded(
    command: &mut Command,
    timeout: Duration,
    cancelled: &AtomicBool,
) -> Result<Option<ExitStatus>> {
    use std::os::unix::process::CommandExt;
    if cancelled.load(Ordering::Relaxed) {
        return Ok(None);
    }
    let deadline = Instant::now() + timeout;
    let mut child = command.stdin(Stdio::null()).process_group(0).spawn()?;
    let status = poll(&mut child, || {
        cancelled.load(Ordering::Relaxed) || Instant::now() >= deadline
    });
    if !matches!(status, Ok(Some(_))) {
        signal_group(&child, rustix::process::Signal::KILL);
        child.wait()?;
    }
    status
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) fn run_in_terminal(
    command: &mut Command,
    cancelled: &AtomicBool,
) -> Result<Option<ExitStatus>> {
    if cancelled.load(Ordering::Relaxed) {
        return Ok(None);
    }
    let mut child = command.spawn()?;
    let status = poll(&mut child, || cancelled.load(Ordering::Relaxed));
    if !matches!(status, Ok(Some(_))) {
        if let Some(pid) = rustix::process::Pid::from_raw(child.id() as i32) {
            let _ = rustix::process::kill_process(pid, rustix::process::Signal::TERM);
        }
        let deadline = Instant::now() + STOP_GRACE;
        if !matches!(poll(&mut child, || Instant::now() >= deadline), Ok(Some(_))) {
            child.kill()?;
            child.wait()?;
        }
    }
    status
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn poll(child: &mut Child, stop: impl Fn() -> bool) -> Result<Option<ExitStatus>> {
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(Some(status));
        }
        if stop() {
            return Ok(None);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn signal_group(child: &Child, signal: rustix::process::Signal) {
    if let Some(pid) = rustix::process::Pid::from_raw(child.id() as i32) {
        let _ = rustix::process::kill_process_group(pid, signal);
    }
}

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, PipeReader, Read};
    use std::sync::mpsc;

    const WATCHDOG: Duration = Duration::from_secs(20);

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
        let (mut command, reader) = shell("sleep 30 & wait");
        let cancelled = AtomicBool::new(false);
        let status = run_bounded(&mut command, Duration::from_millis(100), &cancelled).unwrap();
        drop(command);
        assert!(status.is_none());
        assert_group_gone(reader);
    }

    #[test]
    fn bounded_run_kills_the_process_group_on_a_signal() {
        let (mut command, reader) = shell("sleep 30 & echo ready; wait");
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
}
