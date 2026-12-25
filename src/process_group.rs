use rustix::io::Errno;
use rustix::process::{Pid, Signal, WaitId, WaitIdOptions, kill_process_group, waitid};
use std::time::{Duration, Instant};

const KILL_BOUND: Duration = Duration::from_millis(100);
const KILL_GAP: Duration = Duration::from_millis(2);
const EMPTY_KILLS: u8 = 2;

pub(crate) fn kill_groups(leaders: &[u32]) {
    kill_until(leaders, KILL_BOUND, cfg!(target_os = "linux"), signal);
}

async fn kill_groups_paced(leaders: &[u32]) {
    let mut pass = Pass::new(leaders, KILL_BOUND, cfg!(target_os = "linux"));
    while pass.round(&mut signal) {
        tokio::time::sleep(KILL_GAP).await;
    }
}

fn signal(group: Pid) -> bool {
    kill_process_group(group, Signal::KILL).is_ok()
}

fn kill_until(
    leaders: &[u32],
    bound: Duration,
    two_passes: bool,
    mut send: impl FnMut(Pid) -> bool,
) {
    let mut pass = Pass::new(leaders, bound, two_passes);
    while pass.round(&mut send) {
        std::thread::sleep(KILL_GAP);
    }
}

struct Pass {
    #[cfg(test)]
    leaders: Vec<u32>,
    groups: Vec<(Pid, u8)>,
    deadline: Instant,
    two_passes: bool,
    rounds: u32,
}

impl Pass {
    fn new(leaders: &[u32], bound: Duration, two_passes: bool) -> Self {
        Self {
            #[cfg(test)]
            leaders: leaders.to_vec(),
            groups: leaders
                .iter()
                .filter_map(|leader| Some((Pid::from_raw(*leader as i32)?, 0)))
                .collect(),
            deadline: Instant::now() + bound,
            two_passes,
            rounds: 0,
        }
    }

    fn round(&mut self, send: &mut impl FnMut(Pid) -> bool) -> bool {
        self.groups.retain_mut(|(group, empty)| {
            *empty = if send(*group) { 0 } else { *empty + 1 };
            *empty < EMPTY_KILLS
        });
        self.rounds = self.rounds.saturating_add(1);
        #[cfg(test)]
        probe::after_kill(&self.leaders);
        let bounded = self.rounds >= 2 && (self.two_passes || Instant::now() >= self.deadline);
        !(self.groups.is_empty() || bounded)
    }
}

pub(crate) async fn kill_group_paced(id: u32) {
    kill_groups_paced(&[id]).await;
}

pub(crate) async fn kill_exited_group_paced(id: u32) {
    #[cfg(test)]
    probe::after_exit(id);
    kill_groups_paced(&[id]).await;
}

#[derive(Debug, PartialEq)]
pub(crate) enum Leader {
    Running,
    Exited,
    Reaped,
}

pub(crate) fn leader(id: u32) -> Leader {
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

pub(crate) fn stop_group(id: u32) {
    if leader(id) != Leader::Reaped {
        kill_groups(&[id]);
        kill_group_after_exit(id);
    }
}

pub(crate) fn kill_group_after_exit(id: u32) {
    let Some(pid) = Pid::from_raw(id as i32) else {
        return;
    };
    let options = WaitIdOptions::EXITED | WaitIdOptions::NOWAIT;
    loop {
        match waitid(WaitId::Pid(pid), options) {
            Err(Errno::INTR) => continue,
            Ok(_) => {
                #[cfg(test)]
                probe::after_exit(id);
                return kill_groups(&[id]);
            }
            Err(_) => return,
        }
    }
}

#[cfg(test)]
pub(crate) mod probe {
    use super::{Leader, leader};
    use std::cell::{Cell, RefCell};
    use std::os::unix::process::{CommandExt, ExitStatusExt};
    use std::process::{Child, Command};
    use std::rc::Rc;
    use std::time::{Duration, Instant};

    pub(crate) const WATCHDOG: Duration = Duration::from_secs(60);

    type Probe = Box<dyn FnMut(Point, &[u32])>;

    #[derive(Clone, Copy, PartialEq)]
    pub(super) enum Point {
        Killed,
        Exited,
    }

    thread_local! {
        static PROBE: RefCell<Option<Probe>> = const { RefCell::new(None) };
    }

    fn run(point: Point, leaders: &[u32]) {
        PROBE.with_borrow_mut(|probe| {
            if let Some(probe) = probe {
                probe(point, leaders);
            }
        });
    }

    pub(super) fn after_kill(leaders: &[u32]) {
        run(Point::Killed, leaders);
    }

    pub(super) fn after_exit(id: u32) {
        run(Point::Exited, &[id]);
    }

    #[derive(Clone, Default)]
    pub(crate) struct LateMembers {
        members: Rc<RefCell<Vec<Child>>>,
        signalled_reaped: Rc<Cell<bool>>,
    }

    impl LateMembers {
        pub(crate) fn join(most: usize) -> Self {
            Self::join_at(Point::Killed, most)
        }

        pub(crate) fn join_after_exit(most: usize) -> Self {
            Self::join_at(Point::Exited, most)
        }

        fn join_at(joins: Point, most: usize) -> Self {
            let late = Self::default();
            let seen = late.clone();
            PROBE.set(Some(Box::new(move |point, leaders| {
                for id in leaders.iter().copied().filter(|id| *id != 0) {
                    if leader(id) == Leader::Reaped {
                        seen.signalled_reaped.set(true);
                    } else if point == joins && seen.members.borrow().len() < most {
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

        pub(crate) fn count(&self) -> usize {
            self.members.borrow().len()
        }

        pub(crate) fn stop_joining(&self) {
            PROBE.set(None);
        }

        pub(crate) fn assert_killed(&self) {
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
#[path = "process_group_tests.rs"]
mod tests;
