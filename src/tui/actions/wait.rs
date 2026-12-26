use super::{Finished, HandoffMode};
use crate::tui::{Stop, StopSignals, Tty};
use rustix::process::{Signal, WaitId, WaitIdOptions, kill_process, kill_process_group, waitid};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

const STOP_GRACE: Duration = Duration::from_secs(5);

pub(super) struct Watch<'a> {
    pub(super) closed: &'a dyn Fn() -> bool,
    pub(super) signals: &'a StopSignals,
    pub(super) grace: Duration,
}

impl Watch<'_> {
    pub(super) fn new() -> Self {
        Self {
            closed: &|| Tty::remember().closed(),
            signals: StopSignals::received(),
            grace: STOP_GRACE,
        }
    }
}

pub(super) fn continue_until_exit(
    pid: rustix::process::Pid,
    mode: HandoffMode,
    watch: &Watch<'_>,
) -> Finished {
    let _ = kill_process_group(pid, Signal::CONT);
    let options = WaitIdOptions::EXITED
        | WaitIdOptions::STOPPED
        | WaitIdOptions::NOWAIT
        | WaitIdOptions::NOHANG;
    let mut asked = None;
    loop {
        match waitid(WaitId::Pid(pid), options) {
            Ok(Some(status)) if status.stopped() => {
                let _ = kill_process_group(pid, Signal::CONT);
            }
            Ok(Some(status)) => break mode.finish(status.exit_status()),
            Ok(None) | Err(rustix::io::Errno::INTR) => {}
            Err(_) => break Finished::failed("could not wait"),
        }
        let closed = (watch.closed)();
        if closed {
            watch.signals.begin(Stop::Hangup);
        }
        if watch.signals.requested.load(Ordering::Acquire) {
            let asked = asked.get_or_insert_with(|| {
                let _ = kill_process(pid, Signal::TERM);
                Instant::now()
            });
            if closed || watch.signals.is_forced() || asked.elapsed() >= watch.grace {
                break Finished::failed("stopped with the proxy");
            }
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}
