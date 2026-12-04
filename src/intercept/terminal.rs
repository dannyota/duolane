use std::fs::File;
use std::io::{IsTerminal, Write};
use std::os::fd::AsFd;

use rustix::fs::{Mode, OFlags};
use rustix::termios::{OptionalActions, Termios};

const SHOW_CURSOR: &[u8] = b"\x1b[?25h";

struct IgnoreTtou {
    previous: libc::sigaction,
    active: bool,
}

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

impl Drop for IgnoreTtou {
    fn drop(&mut self) {
        if self.active {
            unsafe {
                libc::sigaction(libc::SIGTTOU, &self.previous, std::ptr::null_mut());
            }
        }
    }
}

struct Verified {
    tty: File,
    saved: Termios,
    stdout_matches: bool,
}

pub(super) struct Terminal(Option<Verified>);

impl Terminal {
    pub(super) fn save() -> Self {
        Self(verify())
    }

    pub(super) fn is_interactive_stdio(&self) -> bool {
        self.0
            .as_ref()
            .is_some_and(|verified| verified.stdout_matches)
    }

    pub(super) fn restore(&self) {
        let Some(verified) = &self.0 else {
            return;
        };
        let _ignore = IgnoreTtou::install();
        let _ = rustix::termios::tcsetattr(&verified.tty, OptionalActions::Now, &verified.saved);
        let mut tty = &verified.tty;
        let _ = tty.write_all(SHOW_CURSOR);
        let _ = tty.flush();
    }
}

fn same_controlling_terminal(fd: impl AsFd, tty_sid: rustix::process::Pid) -> bool {
    rustix::termios::tcgetsid(&fd).ok() == Some(tty_sid)
}

fn verify() -> Option<Verified> {
    let stdin = std::io::stdin();
    if !stdin.is_terminal() {
        return None;
    }
    let tty = File::from(
        rustix::fs::open(
            "/dev/tty",
            OFlags::RDWR | OFlags::NOCTTY | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .ok()?,
    );
    let tty_sid = rustix::termios::tcgetsid(&tty).ok()?;
    if !same_controlling_terminal(stdin.as_fd(), tty_sid) {
        return None;
    }
    let saved = rustix::termios::tcgetattr(&stdin).ok()?;
    let stdout = std::io::stdout();
    let stdout_matches = stdout.is_terminal() && same_controlling_terminal(stdout.as_fd(), tty_sid);
    Some(Verified {
        tty,
        saved,
        stdout_matches,
    })
}
