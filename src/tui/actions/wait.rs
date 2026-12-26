use super::{Finished, HandoffMode};
use crate::tui::{StopSignals, Tty};
use rustix::process::{Signal, WaitId, WaitIdOptions, kill_process, kill_process_group, waitid};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const STOP_GRACE: Duration = Duration::from_secs(5);
const FORCED_GRACE: Duration = Duration::from_secs(1);

pub(super) struct Watch<'a> {
    pub(super) closed: &'a dyn Fn() -> bool,
    pub(super) requested: &'a AtomicBool,
    pub(super) forced: &'a AtomicBool,
    pub(super) grace: Duration,
    pub(super) forced_grace: Duration,
}

impl<'a> Watch<'a> {
    pub(super) fn new(requested: &'a AtomicBool) -> Self {
        Self {
            closed: &|| Tty::remember().closed(),
            requested,
            forced: &StopSignals::received().forced,
            grace: STOP_GRACE,
            forced_grace: FORCED_GRACE,
        }
    }

    fn grace(&self) -> Option<Duration> {
        if self.forced.load(Ordering::Acquire) || (self.closed)() {
            Some(self.forced_grace)
        } else {
            self.requested.load(Ordering::Acquire).then_some(self.grace)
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
        if let Some(grace) = watch.grace() {
            let asked = asked.get_or_insert_with(|| {
                let _ = kill_process(pid, Signal::TERM);
                Instant::now()
            });
            if asked.elapsed() >= grace {
                break Finished::failed("stopped with the proxy");
            }
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}
