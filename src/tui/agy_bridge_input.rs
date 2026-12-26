use crossterm::event::{Event, KeyCode, KeyEventKind, KeyModifiers};
use std::io;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Disposition {
    Ignore,
    Process,
    Reject(uuid::Uuid),
}

pub(super) fn disposition(
    event: &Event,
    stamp: Instant,
    shown: Option<(uuid::Uuid, Instant)>,
    current: Option<uuid::Uuid>,
    draining: bool,
) -> Disposition {
    if matches!(event, Event::Resize(_, _) | Event::Paste(_)) {
        return Disposition::Process;
    }
    if matches!(event, Event::Key(key) if key.kind == KeyEventKind::Release) {
        return Disposition::Ignore;
    }
    if let Some(id) = current {
        if !shown.is_some_and(|(shown_id, at)| shown_id == id && stamp >= at) {
            return Disposition::Ignore;
        }
        if matches!(event, Event::Key(key) if key.kind != KeyEventKind::Release && (key.code == KeyCode::Esc && key.modifiers == KeyModifiers::NONE || key.modifiers.contains(KeyModifiers::ALT)))
        {
            return Disposition::Reject(id);
        }
    }
    if draining && !matches!(event, Event::Key(_)) {
        Disposition::Ignore
    } else {
        Disposition::Process
    }
}

pub(super) struct EventSource {
    receiver: mpsc::Receiver<io::Result<(Event, Instant)>>,
    stop: Arc<AtomicBool>,
    closed: fn() -> bool,
    thread: Option<JoinHandle<()>>,
}

impl EventSource {
    pub(super) fn terminal(stop: Arc<AtomicBool>) -> Self {
        let closed = || crate::tui::Tty::remember().closed();
        Self::spawn_with_stop(
            stop,
            crate::tui::terminal_input::read_terminal,
            || {},
            closed,
        )
    }

    #[cfg(test)]
    pub(super) fn spawn(
        poll: impl FnMut(Duration) -> io::Result<Option<Event>> + Send + 'static,
        done: impl FnOnce() + Send + 'static,
    ) -> Self {
        Self::spawn_with_stop(Arc::new(AtomicBool::new(false)), poll, done, || false)
    }

    pub(super) fn spawn_with_stop(
        stop: Arc<AtomicBool>,
        mut poll: impl FnMut(Duration) -> io::Result<Option<Event>> + Send + 'static,
        done: impl FnOnce() + Send + 'static,
        closed: fn() -> bool,
    ) -> Self {
        let (sender, receiver) = mpsc::channel();
        let worker_stop = stop.clone();
        let thread = thread::spawn(move || {
            while !worker_stop.load(Ordering::Acquire) {
                match poll(Duration::from_millis(25)) {
                    Ok(Some(event)) => {
                        let stamp = Instant::now();
                        if sender.send(Ok((event, stamp))).is_err() {
                            break;
                        }
                    }
                    Ok(None) => {}
                    Err(error) => {
                        let _ = sender.send(Err(error));
                        break;
                    }
                }
            }
            done();
        });
        Self {
            receiver,
            stop,
            closed,
            thread: Some(thread),
        }
    }

    pub(super) fn recv_timeout(
        &mut self,
        timeout: Duration,
    ) -> io::Result<Option<(Event, Instant)>> {
        match self.receiver.recv_timeout(timeout) {
            Ok(result) => result.map(Some),
            Err(mpsc::RecvTimeoutError::Timeout) if (self.closed)() => {
                Err(crate::tui::terminal_input::hangup_error())
            }
            Err(mpsc::RecvTimeoutError::Timeout) => Ok(None),
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                Err(io::Error::other("terminal input stopped"))
            }
        }
    }

    pub(super) fn try_recv(&mut self) -> io::Result<Option<(Event, Instant)>> {
        match self.receiver.try_recv() {
            Ok(result) => result.map(Some),
            Err(mpsc::TryRecvError::Empty) => Ok(None),
            Err(mpsc::TryRecvError::Disconnected) => {
                Err(io::Error::other("terminal input stopped"))
            }
        }
    }
}

impl Drop for EventSource {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let deadline = Instant::now() + Duration::from_millis(200);
            while !thread.is_finished() && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(2));
            }
            if thread.is_finished() {
                let _ = thread.join();
            }
        }
    }
}
