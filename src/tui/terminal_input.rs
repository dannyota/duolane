use super::input::{Input, is_interrupt};
use crossterm::event::{self, Event};
use std::io::{self, IsTerminal};
use std::time::{Duration, Instant};

#[cfg(unix)]
const SLICE: Duration = Duration::from_millis(50);
const READ_AHEAD: usize = 1000;

#[cfg(unix)]
pub(crate) fn read_terminal(timeout: Duration) -> io::Result<Option<Event>> {
    let terminal = Tty::remember().device.as_ref();
    hangup::read(terminal, timeout, event::poll, event::read)
}

pub struct Tty {
    input: bool,
    output: bool,
    #[cfg(unix)]
    device: Option<std::os::fd::OwnedFd>,
}

impl Tty {
    pub fn remember() -> &'static Self {
        static TTY: std::sync::OnceLock<Tty> = std::sync::OnceLock::new();
        TTY.get_or_init(|| Self {
            input: io::stdin().is_terminal(),
            output: io::stdout().is_terminal(),
            #[cfg(unix)]
            device: hangup::find(),
        })
    }

    pub fn is_input(&self) -> bool {
        self.input
    }

    pub fn is_output(&self) -> bool {
        self.output
    }

    pub fn closed(&self) -> bool {
        #[cfg(unix)]
        let closed = self.device.as_ref().is_some_and(hangup::closed);
        #[cfg(not(unix))]
        let closed = false;
        closed
    }
}

pub(super) fn interrupted() -> bool {
    if !crossterm::terminal::is_raw_mode_enabled().unwrap_or(false) {
        return false;
    }
    let input = &mut TerminalInput;
    for _ in 0..READ_AHEAD {
        if !input.waiting(Duration::ZERO).unwrap_or(false) {
            break;
        }
        if input.read().is_ok_and(|event| is_interrupt(&event)) {
            return true;
        }
    }
    false
}

#[cfg(unix)]
pub(super) fn hangup_error() -> io::Error {
    io::Error::new(io::ErrorKind::BrokenPipe, "the terminal closed")
}

#[cfg(unix)]
mod hangup {
    use super::*;
    use rustix::event::{PollFd, PollFlags, Timespec, poll};
    use std::os::fd::{AsFd, BorrowedFd, OwnedFd};

    fn look(terminal: BorrowedFd<'_>, timeout: Duration) -> PollFlags {
        let mut watched = [PollFd::new(&terminal, PollFlags::IN)];
        let timeout = Timespec::try_from(timeout).ok();
        match poll(&mut watched, timeout.as_ref()) {
            Ok(_) => watched[0].revents(),
            Err(_) => PollFlags::empty(),
        }
    }

    pub(super) fn find() -> Option<OwnedFd> {
        let (stdin, stdout, stderr) = (io::stdin(), io::stdout(), io::stderr());
        [stdin.as_fd(), stdout.as_fd(), stderr.as_fd()]
            .into_iter()
            .find(|fd| {
                rustix::termios::isatty(fd) && !look(*fd, Duration::ZERO).contains(PollFlags::NVAL)
            })
            .and_then(|fd| fd.try_clone_to_owned().ok())
    }

    pub(super) fn gone(terminal: &OwnedFd, seen: PollFlags) -> bool {
        seen.intersects(PollFlags::HUP | PollFlags::ERR | PollFlags::NVAL)
            || rustix::termios::tcgetattr(terminal).is_err()
    }

    pub(super) fn closed(terminal: &OwnedFd) -> bool {
        gone(terminal, look(terminal.as_fd(), Duration::ZERO))
    }

    pub(super) fn read(
        terminal: Option<&OwnedFd>,
        timeout: Duration,
        mut waiting: impl FnMut(Duration) -> io::Result<bool>,
        mut next: impl FnMut() -> io::Result<Event>,
    ) -> io::Result<Option<Event>> {
        let Some(terminal) = terminal else {
            return if waiting(timeout)? {
                next().map(Some)
            } else {
                Ok(None)
            };
        };
        let deadline = Instant::now() + timeout;
        let mut pause = Duration::ZERO;
        loop {
            let seen = look(terminal.as_fd(), pause);
            if gone(terminal, seen) {
                return Err(hangup_error());
            }
            if waiting(Duration::ZERO)? {
                return next().map(Some);
            }
            if seen.contains(PollFlags::IN) {
                std::thread::sleep(Duration::from_millis(5));
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(None);
            }
            pause = left.min(SLICE);
        }
    }
}

#[cfg(unix)]
struct Reader {
    ask: std::sync::mpsc::Sender<Duration>,
    replies: std::sync::mpsc::Receiver<io::Result<Option<Event>>>,
    closed: Box<dyn Fn() -> bool + Send>,
    grace: Duration,
    asked: bool,
    late: bool,
    next: Option<Event>,
}

#[cfg(unix)]
impl Reader {
    fn start(
        mut read: impl FnMut(Duration) -> io::Result<Option<Event>> + Send + 'static,
        closed: impl Fn() -> bool + Send + 'static,
        grace: Duration,
    ) -> io::Result<Self> {
        let (ask, asked) = std::sync::mpsc::channel();
        let (reply, replies) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .name("terminal-input".into())
            .spawn(move || {
                for timeout in asked {
                    if reply.send(read(timeout)).is_err() {
                        break;
                    }
                }
            })?;
        Ok(Self {
            ask,
            replies,
            closed: Box::new(closed),
            grace,
            asked: false,
            late: false,
            next: None,
        })
    }

    fn waiting(&mut self, timeout: Duration) -> io::Result<bool> {
        use std::sync::mpsc::RecvTimeoutError;
        if self.next.is_some() {
            return Ok(true);
        }
        let stopped = || io::Error::other("terminal input stopped");
        if !self.asked {
            self.ask.send(timeout).map_err(|_| stopped())?;
            self.asked = true;
        }
        let grace = if self.late {
            Duration::ZERO
        } else {
            self.grace
        };
        let limit = Instant::now() + timeout + grace;
        loop {
            let left = limit.saturating_duration_since(Instant::now());
            match self.replies.recv_timeout(left.min(SLICE)) {
                Ok(reply) => {
                    self.asked = false;
                    self.late = false;
                    self.next = reply?;
                    return Ok(self.next.is_some());
                }
                Err(RecvTimeoutError::Disconnected) => return Err(stopped()),
                Err(RecvTimeoutError::Timeout) if (self.closed)() => return Err(hangup_error()),
                Err(RecvTimeoutError::Timeout) if left.is_zero() => {
                    self.late = true;
                    return Ok(false);
                }
                Err(RecvTimeoutError::Timeout) => {}
            }
        }
    }
}

pub(super) struct TerminalInput;

#[cfg(unix)]
pub(crate) fn next_event() -> io::Result<Event> {
    TerminalInput.read()
}

#[cfg(unix)]
impl TerminalInput {
    fn with<T>(use_reader: impl FnOnce(&mut Reader) -> io::Result<T>) -> io::Result<T> {
        static READER: std::sync::Mutex<Option<Reader>> = std::sync::Mutex::new(None);
        let mut reader = READER
            .lock()
            .map_err(|_| io::Error::other("terminal input failed"))?;
        if reader.is_none() {
            *reader = Some(Reader::start(
                read_terminal,
                || Tty::remember().closed(),
                Duration::from_secs(2),
            )?);
        }
        match reader.as_mut() {
            Some(reader) => use_reader(reader),
            None => Err(io::Error::other("terminal input unavailable")),
        }
    }
}

#[cfg(unix)]
impl Input for TerminalInput {
    fn now(&self) -> Instant {
        Instant::now()
    }

    fn waiting(&mut self, timeout: Duration) -> io::Result<bool> {
        Self::with(|reader| reader.waiting(timeout))
    }

    fn read(&mut self) -> io::Result<Event> {
        Self::with(|reader| {
            loop {
                if let Some(event) = reader.next.take() {
                    return Ok(event);
                }
                reader.waiting(Duration::from_millis(250))?;
            }
        })
    }
}

#[cfg(not(unix))]
impl Input for TerminalInput {
    fn now(&self) -> Instant {
        Instant::now()
    }

    fn waiting(&mut self, timeout: Duration) -> io::Result<bool> {
        event::poll(timeout)
    }

    fn read(&mut self) -> io::Result<Event> {
        event::read()
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::fd::{FromRawFd, OwnedFd};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, mpsc};

    #[test]
    fn a_stuck_reader_leaves_the_caller_free_and_a_closed_terminal_is_an_error() {
        let closed = Arc::new(AtomicBool::new(false));
        let (release, stuck) = mpsc::channel::<()>();
        let watched = closed.clone();
        let mut reader = Reader::start(
            move |_| {
                let _ = stuck.recv();
                Ok(Some(Event::FocusGained))
            },
            move || watched.load(Ordering::Acquire),
            Duration::ZERO,
        )
        .unwrap();
        for _ in 0..2 {
            assert!(!reader.waiting(Duration::ZERO).unwrap());
        }
        closed.store(true, Ordering::Release);
        let error = reader.waiting(Duration::from_secs(20)).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
        closed.store(false, Ordering::Release);
        release.send(()).unwrap();
        assert!(reader.waiting(Duration::from_secs(600)).unwrap());
        assert!(reader.next.is_some());
    }

    #[test]
    fn a_late_reader_is_not_granted_the_extra_wait_again() {
        use std::sync::atomic::AtomicUsize;
        let looks = Arc::new(AtomicUsize::new(0));
        let (_release, stuck) = mpsc::channel::<()>();
        let counted = looks.clone();
        let mut reader = Reader::start(
            move |_| {
                let _ = stuck.recv();
                Ok(None)
            },
            move || {
                counted.fetch_add(1, Ordering::SeqCst);
                false
            },
            SLICE * 2,
        )
        .unwrap();
        assert!(!reader.waiting(Duration::ZERO).unwrap());
        assert!(looks.swap(0, Ordering::SeqCst) > 1);
        assert!(!reader.waiting(Duration::ZERO).unwrap());
        assert_eq!(looks.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_remembered_terminal_that_is_no_terminal_any_more_is_closed() {
        let (reader, _writer) = std::io::pipe().unwrap();
        let taken = OwnedFd::from(reader);
        assert!(hangup::gone(&taken, rustix::event::PollFlags::empty()));
        let read = hangup::read(
            Some(&taken),
            Duration::ZERO,
            |_| panic!("asked for input of a lost terminal"),
            || unreachable!(),
        );
        assert_eq!(read.unwrap_err().kind(), io::ErrorKind::BrokenPipe);
    }

    #[test]
    fn a_closed_terminal_is_never_handed_to_the_event_reader() {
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
        let open = hangup::read(
            Some(&slave),
            Duration::ZERO,
            |_| Ok(false),
            || unreachable!(),
        );
        assert!(open.unwrap().is_none());
        drop(master);
        let closed = hangup::read(
            Some(&slave),
            Duration::from_secs(600),
            |_| panic!("asked for input of a closed terminal"),
            || unreachable!(),
        );
        assert_eq!(closed.unwrap_err().kind(), io::ErrorKind::BrokenPipe);
    }
}
