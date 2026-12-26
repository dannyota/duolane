use super::input::{Input, Settled, enable_modes, is_interrupt, set_bracketed_paste, settle};
use super::terminal_input::TerminalInput;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use std::time::Duration;

pub(super) const OUTPUT_LIMIT: usize = 64 * 1024;
pub(super) const CAPTURE_TIMEOUT: Duration = Duration::from_secs(60);
const SUMMARY_CHARS: usize = 120;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Finished {
    pub(super) ok: bool,
    pub(super) warned: bool,
    pub(super) summary: String,
}

impl Finished {
    fn failed(summary: impl Into<String>) -> Self {
        Self {
            ok: false,
            warned: false,
            summary: summary.into(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct HandoffMode {
    pub(super) terminal_stderr: bool,
    pub(super) returns_on_success: bool,
    pub(super) warning: Option<(i32, &'static str)>,
}

#[cfg(unix)]
impl HandoffMode {
    fn finish(self, code: Option<i32>) -> Finished {
        match self.warning {
            Some((status, summary)) if code == Some(status) => Finished {
                ok: true,
                warned: true,
                summary: summary.into(),
            },
            _ => summarize(code, &[]),
        }
    }
}

pub(super) fn program() -> std::io::Result<PathBuf> {
    std::env::current_exe()
}

pub(super) fn clean(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for next in chars.by_ref() {
                    if ('\u{40}'..='\u{7e}').contains(&next) {
                        break;
                    }
                }
            }
            continue;
        }
        if c == '\n'
            || !(c.is_control()
                || matches!(
                    c,
                    '\u{200b}'..='\u{200f}'
                        | '\u{202a}'..='\u{202e}'
                        | '\u{2066}'..='\u{2069}'
                        | '\u{feff}'
                ))
        {
            out.push(c);
        }
    }
    out
}

fn last_line(text: &str) -> String {
    text.lines()
        .rev()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(|line| line.chars().take(SUMMARY_CHARS).collect())
        .unwrap_or_default()
}

fn summarize(code: Option<i32>, output: &[u8]) -> Finished {
    let line = last_line(&clean(output));
    let detail = |text: String| {
        if line.is_empty() {
            text
        } else {
            format!("{text}: {line}")
        }
    };
    match code {
        Some(0) => Finished {
            ok: true,
            warned: false,
            summary: if line.is_empty() {
                "finished".into()
            } else {
                line
            },
        },
        Some(code) => Finished::failed(detail(format!("failed with exit status {code}"))),
        None => Finished::failed(detail("stopped by a signal".into())),
    }
}

#[cfg(unix)]
pub(super) fn capture(
    program: &Path,
    args: &[String],
    timeout: Duration,
    cancelled: &AtomicBool,
) -> Finished {
    use crate::process_group::{Leader, leader, stop_group};
    use std::io::{ErrorKind, Read};
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};
    use std::time::Instant;

    let spawned = (|| {
        let (reader, writer) = std::io::pipe()?;
        rustix::fs::fcntl_setfl(&reader, rustix::fs::OFlags::NONBLOCK)?;
        let mut command = Command::new(program);
        command
            .args(args)
            .stdin(Stdio::null())
            .stdout(writer.try_clone()?)
            .stderr(writer)
            .process_group(0);
        let child = command.spawn()?;
        Ok::<_, std::io::Error>((child, reader))
    })();
    let (mut child, mut reader) = match spawned {
        Ok(spawned) => spawned,
        Err(error) => return Finished::failed(format!("could not start: {}", error.kind())),
    };
    let deadline = Instant::now() + timeout;
    let mut output = Vec::new();
    let mut eof = false;
    let mut exited = false;
    let result = loop {
        if cancelled.load(Ordering::Acquire) {
            break Err("cancelled".to_owned());
        }
        if Instant::now() >= deadline {
            break Err(format!("timed out after {}s", timeout.as_secs()));
        }
        let mut buffer = [0u8; 8192];
        if !eof {
            match reader.read(&mut buffer) {
                Ok(0) => eof = true,
                Ok(n) => {
                    output.extend_from_slice(&buffer[..n]);
                    if output.len() > OUTPUT_LIMIT {
                        break Err("stopped after 64 KiB of output".to_owned());
                    }
                }
                Err(error)
                    if error.kind() == ErrorKind::WouldBlock
                        || error.kind() == ErrorKind::Interrupted => {}
                Err(error) => break Err(format!("could not read: {}", error.kind())),
            }
        }
        if !exited {
            match leader(child.id()) {
                Leader::Running => {}
                Leader::Exited => exited = true,
                Leader::Reaped => break Err("could not wait".to_owned()),
            }
        }
        if eof && exited {
            break Ok(());
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    stop_group(child.id());
    let status = match child.wait() {
        Ok(status) => status,
        Err(error) => {
            let kind = error.kind();
            let _ = writeln!(
                std::io::stderr(),
                "could not reap account action child: {kind}"
            );
            return Finished::failed(format!("could not reap child: {}", error.kind()));
        }
    };
    match result {
        Ok(()) => summarize(status.code(), &output),
        Err(reason) => Finished::failed(reason),
    }
}

#[cfg(not(unix))]
pub(super) fn capture(_: &Path, _: &[String], _: Duration, _: &AtomicBool) -> Finished {
    Finished::failed("unsupported on this platform")
}

#[cfg(unix)]
struct IgnoreTtou {
    previous: libc::sigaction,
    active: bool,
}

#[cfg(unix)]
impl IgnoreTtou {
    fn install() -> Self {
        unsafe {
            let mut action: libc::sigaction = std::mem::zeroed();
            action.sa_sigaction = libc::SIG_IGN;
            libc::sigemptyset(&mut action.sa_mask);
            let mut previous = std::mem::zeroed();
            let active = libc::sigaction(libc::SIGTTOU, &action, &mut previous) == 0;
            Self { previous, active }
        }
    }
}

#[cfg(unix)]
impl Drop for IgnoreTtou {
    fn drop(&mut self) {
        if self.active {
            unsafe {
                libc::sigaction(libc::SIGTTOU, &self.previous, std::ptr::null_mut());
            }
        }
    }
}

#[cfg(unix)]
trait TerminalOps {
    type Saved;
    fn save(&mut self) -> std::io::Result<Self::Saved>;
    fn give(&mut self) -> std::io::Result<()>;
    fn wait(&mut self) -> Finished;
    fn take(&mut self) -> std::io::Result<()>;
    fn restore(&mut self, saved: Self::Saved) -> std::io::Result<()>;
}

#[cfg(unix)]
fn terminal_handoff(ops: &mut impl TerminalOps) -> std::io::Result<Finished> {
    let saved = ops.save()?;
    let give = ops.give();
    let finished = if give.is_ok() { Some(ops.wait()) } else { None };
    let take = if give.is_ok() { ops.take() } else { Ok(()) };
    let restore = ops.restore(saved);
    give?;
    take?;
    restore?;
    Ok(finished.unwrap_or_else(|| Finished::failed("could not start")))
}

#[derive(Debug)]
pub(super) struct TerminalHandoffError(pub(super) std::io::Error);

impl std::fmt::Display for TerminalHandoffError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "terminal handoff failed: {}", self.0)
    }
}

impl std::error::Error for TerminalHandoffError {}

pub(super) fn terminal_handoff_error(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        cause.downcast_ref::<std::io::Error>().is_some_and(|error| {
            error
                .get_ref()
                .is_some_and(|inner| inner.is::<TerminalHandoffError>())
        })
    })
}

#[cfg(unix)]
fn continue_until_exit(pid: rustix::process::Pid, mode: HandoffMode) -> Finished {
    use rustix::process::{Signal, WaitId, WaitIdOptions, kill_process_group, waitid};
    let _ = kill_process_group(pid, Signal::CONT);
    let options = WaitIdOptions::EXITED | WaitIdOptions::STOPPED | WaitIdOptions::NOWAIT;
    loop {
        match waitid(WaitId::Pid(pid), options) {
            Ok(Some(status)) if status.stopped() => {
                let _ = kill_process_group(pid, Signal::CONT);
            }
            Ok(Some(status)) => break mode.finish(status.exit_status()),
            Ok(None) | Err(rustix::io::Errno::INTR) => {}
            Err(_) => break Finished::failed("could not wait"),
        }
    }
}

#[cfg(unix)]
pub(super) fn handoff(
    program: &Path,
    args: &[String],
    terminal: &std::fs::File,
    mode: HandoffMode,
) -> std::io::Result<Finished> {
    use crate::process_group::stop_group;
    use rustix::process::{WaitOptions, waitpid};
    use std::io::IsTerminal;
    use std::os::unix::process::CommandExt;

    let _ignore = IgnoreTtou::install();
    let ours = rustix::process::getpgrp();
    let mut command = std::process::Command::new(program);
    command
        .args(args)
        .stdin(terminal.try_clone()?)
        .process_group(0);
    let spawned = if mode.terminal_stderr && !std::io::stderr().is_terminal() {
        std::fs::OpenOptions::new()
            .write(true)
            .open("/dev/tty")
            .and_then(|terminal| command.stderr(terminal).spawn())
    } else {
        command.spawn()
    };
    let child = match spawned {
        Ok(child) => child,
        Err(error) => {
            return Ok(Finished::failed(format!(
                "could not start: {}",
                error.kind()
            )));
        }
    };
    let Some(pid) = i32::try_from(child.id())
        .ok()
        .and_then(rustix::process::Pid::from_raw)
    else {
        stop_group(child.id());
        return Err(std::io::Error::other("invalid child process id"));
    };
    struct Ops<'a> {
        terminal: &'a std::fs::File,
        pid: rustix::process::Pid,
        ours: rustix::process::Pid,
        mode: HandoffMode,
    }
    impl TerminalOps for Ops<'_> {
        type Saved = rustix::termios::Termios;
        fn save(&mut self) -> std::io::Result<Self::Saved> {
            rustix::termios::tcgetattr(self.terminal).map_err(Into::into)
        }
        fn give(&mut self) -> std::io::Result<()> {
            rustix::termios::tcsetpgrp(self.terminal, self.pid).map_err(|e| {
                std::io::Error::other(format!("could not give terminal foreground: {e}"))
            })
        }
        fn wait(&mut self) -> Finished {
            continue_until_exit(self.pid, self.mode)
        }
        fn take(&mut self) -> std::io::Result<()> {
            stop_group(self.pid.as_raw_pid() as u32);
            rustix::termios::tcsetpgrp(self.terminal, self.ours).map_err(|e| {
                std::io::Error::other(format!("could not reclaim terminal foreground: {e}"))
            })
        }
        fn restore(&mut self, saved: Self::Saved) -> std::io::Result<()> {
            rustix::termios::tcsetattr(self.terminal, rustix::termios::OptionalActions::Now, &saved)
                .map_err(|e| {
                    std::io::Error::other(format!("could not restore terminal attributes: {e}"))
                })
        }
    }
    let result = terminal_handoff(&mut Ops {
        terminal,
        pid,
        ours,
        mode,
    });
    stop_group(child.id());
    let _ = waitpid(Some(pid), WaitOptions::empty());
    result.map_err(|error| std::io::Error::other(TerminalHandoffError(error)))
}

#[cfg(not(unix))]
pub(super) fn handoff(
    _: &Path,
    _: &[String],
    _: &std::fs::File,
    _: HandoffMode,
) -> std::io::Result<Finished> {
    Ok(Finished::failed("unsupported on this platform"))
}

#[cfg(unix)]
fn open_terminal() -> std::io::Result<std::fs::File> {
    let terminal = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/tty")?;
    rustix::termios::tcgetattr(&terminal)?;
    if rustix::termios::tcgetpgrp(&terminal)? != rustix::process::getpgrp() {
        return Err(std::io::Error::other("terminal is not in foreground"));
    }
    Ok(terminal_device(terminal))
}

#[cfg(unix)]
fn terminal_device(alias: std::fs::File) -> std::fs::File {
    use rustix::fs::OFlags;
    use std::os::fd::AsFd;
    let Ok(session) = rustix::termios::tcgetsid(&alias) else {
        return alias;
    };
    let Ok(alias_stat) = rustix::fs::fstat(&alias) else {
        return alias;
    };
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    let stderr = std::io::stderr();
    [stdin.as_fd(), stdout.as_fd(), stderr.as_fd()]
        .into_iter()
        .find(|fd| {
            rustix::fs::fcntl_getfl(fd).is_ok_and(|flags| flags & OFlags::RWMODE != OFlags::WRONLY)
                && rustix::fs::fstat(fd).is_ok_and(|stat| stat.st_rdev != alias_stat.st_rdev)
                && rustix::termios::tcgetsid(fd).ok() == Some(session)
        })
        .and_then(|fd| fd.try_clone_to_owned().ok())
        .map_or(alias, std::fs::File::from)
}

#[cfg(not(unix))]
fn open_terminal() -> std::io::Result<std::fs::File> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "terminal unavailable",
    ))
}

pub(super) fn run_handoff(
    terminal: &mut ratatui::Terminal<ratatui::backend::CrosstermBackend<std::io::Stdout>>,
    label: &str,
    args: &[String],
    mode: HandoffMode,
    signal: &AtomicBool,
) -> std::io::Result<(Finished, bool)> {
    with_terminal(open_terminal, |tty| {
        run_handoff_ready(terminal, label, args, tty, mode, signal)
    })
}

fn with_terminal<T>(
    open: impl FnOnce() -> std::io::Result<T>,
    run: impl FnOnce(T) -> std::io::Result<(Finished, bool)>,
) -> std::io::Result<(Finished, bool)> {
    match open() {
        Ok(tty) => run(tty),
        Err(error) => {
            let text = format!("terminal unavailable: {}", error.kind());
            Ok((Finished::failed(text), false))
        }
    }
}

fn run_handoff_ready(
    terminal: &mut ratatui::Terminal<ratatui::backend::CrosstermBackend<std::io::Stdout>>,
    label: &str,
    args: &[String],
    tty: std::fs::File,
    mode: HandoffMode,
    signal: &AtomicBool,
) -> std::io::Result<(Finished, bool)> {
    use crossterm::terminal::{disable_raw_mode, enable_raw_mode};
    let mut stdout = std::io::stdout();
    leave_dashboard(&mut stdout)?;
    disable_raw_mode()?;
    terminal.show_cursor()?;
    writeln!(stdout, "\n$ duolane {}\n", args.join(" "))?;
    let finished = match program() {
        Ok(program) => handoff(&program, args, &tty, mode)?,
        Err(error) => Finished::failed(format!("could not start: {}", error.kind())),
    };
    enable_raw_mode()?;
    let input = &mut TerminalInput;
    let interrupted = show_result(&mut stdout, label, &finished, mode, signal, input)?;
    enter_dashboard(&mut stdout)?;
    terminal.hide_cursor()?;
    terminal.clear()?;
    Ok((finished, interrupted))
}

fn show_result(
    writer: &mut impl std::io::Write,
    label: &str,
    finished: &Finished,
    mode: HandoffMode,
    signal: &AtomicBool,
    input: &mut impl Input,
) -> std::io::Result<bool> {
    use crossterm::event::{Event, KeyCode, KeyEventKind};
    set_bracketed_paste(writer, true);
    let interrupted = loop {
        match settle(input, is_interrupt)? {
            Settled::Quiet => break false,
            Settled::Stopped(_) => break true,
            Settled::Flooded if signal.load(Ordering::Acquire) => break true,
            Settled::Flooded => {}
        }
    };
    let failed = if finished.ok { "" } else { "failed, " };
    write!(writer, "\r\n{label}: {failed}{}\r\n", finished.summary)?;
    if interrupted || finished.ok && !finished.warned && mode.returns_on_success {
        writer.flush()?;
        return Ok(interrupted);
    }
    write!(writer, "Press Enter to return to the dashboard.\r\n")?;
    writer.flush()?;
    loop {
        if signal.load(Ordering::Acquire) {
            return Ok(true);
        }
        if !input.waiting(Duration::from_millis(250))? {
            continue;
        }
        let event = input.read()?;
        if is_interrupt(&event) {
            return Ok(true);
        }
        if let Event::Key(key) = event
            && key.kind == KeyEventKind::Press
            && key.code == KeyCode::Enter
        {
            return Ok(false);
        }
    }
}

fn leave_dashboard(writer: &mut impl std::io::Write) -> std::io::Result<()> {
    set_bracketed_paste(writer, false);
    crossterm::execute!(
        writer,
        crossterm::event::DisableFocusChange,
        crossterm::event::DisableMouseCapture,
        crossterm::terminal::LeaveAlternateScreen
    )
}

fn enter_dashboard(writer: &mut impl std::io::Write) -> std::io::Result<()> {
    crossterm::execute!(writer, crossterm::terminal::EnterAlternateScreen)?;
    enable_modes(writer)
}

struct Job {
    label: String,
    receiver: mpsc::Receiver<Finished>,
    cancel: Arc<AtomicBool>,
    thread: std::thread::JoinHandle<()>,
}

#[derive(Default)]
pub(super) struct Runner {
    job: Option<Job>,
}

impl Runner {
    pub(super) fn running(&self) -> Option<&str> {
        self.job.as_ref().map(|job| job.label.as_str())
    }

    pub(super) fn start(
        &mut self,
        label: String,
        run: impl FnOnce(Arc<AtomicBool>) -> Finished + Send + 'static,
    ) -> bool {
        if self.job.is_some() {
            return false;
        }
        let (sender, receiver) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let signal = cancel.clone();
        let Ok(thread) = std::thread::Builder::new()
            .name("account-action".into())
            .spawn(move || {
                let _ = sender.send(run(signal));
            })
        else {
            return false;
        };
        self.job = Some(Job {
            label,
            receiver,
            cancel,
            thread,
        });
        true
    }

    pub(super) fn poll(&mut self) -> Option<(String, Finished)> {
        let job = self.job.as_ref()?;
        let finished = match job.receiver.try_recv() {
            Err(mpsc::TryRecvError::Empty) => return None,
            Ok(finished) => finished,
            Err(mpsc::TryRecvError::Disconnected) => Finished::failed("stopped unexpectedly"),
        };
        self.job.take().map(|job| {
            let _ = job.thread.join();
            (job.label, finished)
        })
    }
}

impl Runner {
    pub(super) fn stop(&mut self) {
        if let Some(job) = self.job.take() {
            job.cancel.store(true, Ordering::Release);
            if job.thread.join().is_err() {
                let _ = writeln!(
                    std::io::stderr(),
                    "account action thread failed during shutdown"
                );
            }
        }
    }
}

impl Drop for Runner {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
pub(super) mod tests;
