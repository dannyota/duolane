use std::ffi::OsString;
use std::io::{IsTerminal, Write};
use std::os::unix::process::ExitStatusExt;
use std::process::{Child, Command, ExitStatus};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};

use super::launch::Registration;

const POLL: Duration = Duration::from_millis(100);
const ANSWER_GRACE: Duration = Duration::from_millis(300);
const STOP_GRACE: Duration = Duration::from_secs(5);
const KEPT_FLAGS: [&str; 1] = ["--dangerously-skip-permissions"];
const KEPT_VALUE_FLAGS: [&str; 3] = ["--model", "--permission-mode", "--add-dir"];
const PRINT_FLAGS: [&str; 2] = ["-p", "--print"];
const FORWARDED: [libc::c_int; 2] = [libc::SIGTERM, libc::SIGHUP];
const WATCHED: [libc::c_int; 4] = [libc::SIGINT, libc::SIGQUIT, libc::SIGTERM, libc::SIGHUP];

static PENDING: AtomicU32 = AtomicU32::new(0);

extern "C" fn note_signal(signal: libc::c_int) {
    if (0..32).contains(&signal) {
        PENDING.fetch_or(1 << signal, Ordering::SeqCst);
    }
}

pub(super) type Prepare = fn(
    &[OsString],
    Option<(&str, Option<&str>)>,
    &str,
) -> Result<(Command, String, Option<std::fs::File>)>;

pub(super) enum Outcome {
    Exited(ExitStatus),
    Switch { target: String, session: String },
}

pub(super) fn switchable(arguments: &[OsString]) -> bool {
    std::io::stdin().is_terminal()
        && !std::env::var_os("CLAUDE_CONFIG_DIR").is_some_and(|value| !value.is_empty())
        && !arguments
            .iter()
            .take_while(|argument| *argument != "--")
            .any(|argument| {
                let bytes = argument.as_encoded_bytes();
                PRINT_FLAGS.iter().any(|flag| bytes == flag.as_bytes())
                    || bytes.starts_with(b"--print=")
            })
}

pub(super) fn resume_arguments(arguments: &[OsString], session: &str) -> Vec<OsString> {
    let mut kept = Vec::new();
    let mut words = arguments.iter().take_while(|argument| *argument != "--");
    while let Some(argument) = words.next() {
        let bytes = argument.as_encoded_bytes();
        if KEPT_FLAGS.iter().any(|flag| bytes == flag.as_bytes()) {
            kept.push(argument.clone());
        } else if let Some(flag) = KEPT_VALUE_FLAGS
            .iter()
            .find(|flag| bytes == flag.as_bytes())
        {
            if let Some(value) = words.next() {
                kept.push(OsString::from(flag));
                kept.push(value.clone());
            }
        } else if KEPT_VALUE_FLAGS.iter().any(|flag| {
            bytes
                .strip_prefix(flag.as_bytes())
                .is_some_and(|rest| rest.starts_with(b"="))
        }) {
            kept.push(argument.clone());
        }
    }
    kept.push(OsString::from("--resume"));
    kept.push(OsString::from(session));
    kept
}

fn install_handlers() -> Result<()> {
    for signal in WATCHED {
        unsafe {
            let mut action: libc::sigaction = std::mem::zeroed();
            action.sa_sigaction = note_signal as *const () as usize;
            action.sa_flags = libc::SA_RESTART;
            libc::sigemptyset(&mut action.sa_mask);
            if libc::sigaction(signal, &action, std::ptr::null_mut()) != 0 {
                return Err(std::io::Error::last_os_error().into());
            }
        }
    }
    Ok(())
}

struct Terminal(Option<rustix::termios::Termios>);

impl Terminal {
    fn save() -> Self {
        let stdin = std::io::stdin();
        Self(
            stdin
                .is_terminal()
                .then(|| rustix::termios::tcgetattr(&stdin).ok())
                .flatten(),
        )
    }

    fn restore(&self) {
        if let Some(saved) = &self.0 {
            let _ = rustix::termios::tcsetattr(
                std::io::stdin(),
                rustix::termios::OptionalActions::Now,
                saved,
            );
            let mut stderr = std::io::stderr();
            let _ = stderr.write_all(b"\x1b[?25h\r\n");
            let _ = stderr.flush();
        }
    }
}

fn forward(child: &Child) {
    let pending = PENDING.swap(0, Ordering::SeqCst);
    for signal in FORWARDED {
        if pending & (1 << signal) != 0
            && let Ok(pid) = i32::try_from(child.id())
        {
            unsafe {
                libc::kill(pid, signal);
            }
        }
    }
}

fn decide(registration: &Registration, request: &str, current: &str) -> Result<(String, String)> {
    let session = registration
        .session()
        .context("this session has not sent a request through duolane yet")?;
    let (target, summary) = crate::claude_accounts::in_place_target(request, current)?;
    let shown = summary
        .map(|summary| format!(" ({summary})"))
        .unwrap_or_default();
    registration.answer(Ok(&format!(
        "Switching to {target}{shown}; Claude Code restarts and resumes this session."
    )));
    Ok((target, session))
}

fn stop(child: &mut Child) -> Result<ExitStatus> {
    if let Ok(pid) = i32::try_from(child.id()) {
        unsafe {
            libc::kill(pid, libc::SIGTERM);
        }
    }
    let deadline = Instant::now() + STOP_GRACE;
    while Instant::now() < deadline {
        if let Some(status) = child.try_wait()? {
            return Ok(status);
        }
        std::thread::sleep(POLL);
    }
    child.kill()?;
    Ok(child.wait()?)
}

fn supervise(
    child: &mut Child,
    registration: Option<&Registration>,
    current: &str,
) -> Result<Outcome> {
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(Outcome::Exited(status));
        }
        forward(child);
        if let Some(registration) = registration
            && let Some(request) = registration.take_request()
        {
            match decide(registration, &request, current) {
                Ok((target, session)) => {
                    std::thread::sleep(ANSWER_GRACE);
                    stop(child)?;
                    return Ok(Outcome::Switch { target, session });
                }
                Err(error) => registration.answer(Err(&format!("{error:#}"))),
            }
        }
        std::thread::sleep(POLL);
    }
}

fn finish(status: ExitStatus) -> ! {
    if let Some(code) = status.code() {
        std::process::exit(code);
    }
    let signal = status.signal().unwrap_or(libc::SIGTERM);
    unsafe {
        libc::signal(signal, libc::SIG_DFL);
        libc::raise(signal);
    }
    std::process::exit(128 + signal)
}

pub(super) fn run(
    arguments: Vec<OsString>,
    first: (Command, String, Option<std::fs::File>),
    id: String,
    prepare: Prepare,
) -> Result<()> {
    let registration = if switchable(&arguments) {
        Registration::create(&id)
            .inspect_err(|error| eprintln!("note: switching in place is unavailable: {error:#}"))
            .ok()
    } else {
        None
    };
    install_handlers()?;
    let terminal = Terminal::save();
    let (mut command, mut current, mut lock) = first;
    loop {
        let mut child = command.spawn().map_err(super::wrapper::launch_error)?;
        drop(command);
        drop(lock);
        match supervise(&mut child, registration.as_ref(), &current)? {
            Outcome::Exited(status) => {
                drop(registration);
                finish(status)
            }
            Outcome::Switch { target, session } => {
                terminal.restore();
                if let Some(registration) = &registration {
                    registration.forget_session();
                }
                let resume = || format!("duolane claude --resume {session}");
                crate::claude_accounts::save_selection(&target, None)
                    .with_context(|| format!("selection not saved; run `{}`", resume()))?;
                eprintln!("duolane: resuming session {session} under {target}");
                (command, current, lock) = prepare(
                    &resume_arguments(&arguments, &session),
                    Some((&target, None)),
                    &id,
                )
                .with_context(|| format!("could not restart under {target}; run `{}`", resume()))?;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::resume_arguments;
    use std::ffi::OsString;

    fn words(values: &[&str]) -> Vec<OsString> {
        values.iter().map(OsString::from).collect()
    }

    #[test]
    fn resume_keeps_only_session_neutral_flags_and_resumes_by_id() {
        let original = words(&[
            "--model",
            "opus",
            "--continue",
            "--permission-mode=plan",
            "--dangerously-skip-permissions",
            "fix the bug",
            "--",
            "--model",
        ]);
        assert_eq!(
            resume_arguments(&original, "abc-1"),
            words(&[
                "--model",
                "opus",
                "--permission-mode=plan",
                "--dangerously-skip-permissions",
                "--resume",
                "abc-1",
            ])
        );
    }
}
