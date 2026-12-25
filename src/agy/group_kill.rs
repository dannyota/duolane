use rustix::io::Errno;
use rustix::process::{Pid, Signal, WaitId, WaitIdOptions, kill_process_group, waitid};
use std::time::{Duration, Instant};

const KILL_BOUND: Duration = Duration::from_millis(100);
const KILL_GAP: Duration = Duration::from_millis(2);
const EMPTY_KILLS: u8 = 2;

pub(super) fn kill_groups(leaders: &[u32]) {
    let deadline = Instant::now() + KILL_BOUND;
    let mut groups: Vec<(Pid, u8)> = leaders
        .iter()
        .filter_map(|leader| Some((Pid::from_raw(*leader as i32)?, 0)))
        .collect();
    let mut rounds = 0;
    loop {
        groups.retain_mut(|(group, empty)| {
            *empty = match kill_process_group(*group, Signal::KILL) {
                Ok(()) => 0,
                Err(_) => *empty + 1,
            };
            *empty < EMPTY_KILLS
        });
        rounds += 1;
        #[cfg(test)]
        probe::after_kill(leaders);
        let linux_done = cfg!(target_os = "linux") && rounds >= 2;
        if groups.is_empty() || linux_done || Instant::now() >= deadline {
            return;
        }
        std::thread::sleep(KILL_GAP);
    }
}

#[derive(Debug, PartialEq)]
pub(super) enum Leader {
    Running,
    Exited,
    Reaped,
}

pub(super) fn leader(id: u32) -> Leader {
    let Some(pid) = Pid::from_raw(id as i32) else {
        return Leader::Reaped;
    };
    let options = WaitIdOptions::EXITED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT;
    match waitid(WaitId::Pid(pid), options) {
        Ok(Some(_)) => Leader::Exited,
        Err(Errno::CHILD) => Leader::Reaped,
        _ => Leader::Running,
    }
}

pub(super) fn kill_group_after_exit(id: u32) {
    let Some(pid) = Pid::from_raw(id as i32) else {
        return;
    };
    let options = WaitIdOptions::EXITED | WaitIdOptions::NOWAIT;
    loop {
        match waitid(WaitId::Pid(pid), options) {
            Err(Errno::INTR) => continue,
            Ok(_) => return kill_groups(&[id]),
            Err(_) => return,
        }
    }
}

#[cfg(test)]
pub(super) mod probe {
    use super::{Leader, leader};
    use std::cell::{Cell, RefCell};
    use std::os::unix::process::{CommandExt, ExitStatusExt};
    use std::process::{Child, Command};
    use std::rc::Rc;
    use std::time::{Duration, Instant};

    const WATCHDOG: Duration = Duration::from_secs(60);

    type Probe = Box<dyn FnMut(&[u32])>;

    thread_local! {
        static PROBE: RefCell<Option<Probe>> = const { RefCell::new(None) };
    }

    pub(super) fn after_kill(leaders: &[u32]) {
        PROBE.with_borrow_mut(|probe| {
            if let Some(probe) = probe {
                probe(leaders);
            }
        });
    }

    #[derive(Clone, Default)]
    pub(in crate::agy) struct LateMembers {
        members: Rc<RefCell<Vec<Child>>>,
        signalled_reaped: Rc<Cell<bool>>,
    }

    impl LateMembers {
        pub(in crate::agy) fn join(most: usize) -> Self {
            let late = Self::default();
            let seen = late.clone();
            PROBE.set(Some(Box::new(move |leaders| {
                for id in leaders.iter().copied().filter(|id| *id != 0) {
                    if leader(id) == Leader::Reaped {
                        seen.signalled_reaped.set(true);
                    } else if seen.members.borrow().len() < most {
                        let member = Command::new("/bin/sleep")
                            .arg("90")
                            .process_group(id as i32)
                            .spawn()
                            .unwrap();
                        seen.members.borrow_mut().push(member);
                    }
                }
            })));
            late
        }

        pub(in crate::agy) fn count(&self) -> usize {
            self.members.borrow().len()
        }

        pub(in crate::agy) fn stop_joining(&self) {
            PROBE.set(None);
        }

        pub(in crate::agy) fn assert_killed(&self) {
            self.stop_joining();
            let mut members = self.members.borrow_mut();
            assert!(!members.is_empty(), "no kill reached the probe");
            let started = Instant::now();
            for member in members.iter_mut() {
                let status = loop {
                    if let Some(status) = member.try_wait().unwrap() {
                        break status;
                    }
                    assert!(started.elapsed() < WATCHDOG, "late member survived");
                    std::thread::sleep(Duration::from_millis(10));
                };
                assert_eq!(status.signal(), Some(libc::SIGKILL));
            }
            assert!(!self.signalled_reaped.get(), "signalled a reaped group");
        }
    }
}

#[cfg(test)]
#[path = "group_kill_tests.rs"]
mod tests;
