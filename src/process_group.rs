use rustix::io::Errno;
use rustix::process::{
    Pid, Signal, WaitId, WaitIdOptions, getppid, kill_process, kill_process_group, waitid,
};
use std::io;
use std::os::unix::process::CommandExt;
use std::process::{Child, ChildStdin, ChildStdout, Command, ExitStatus};
use std::sync::{Arc, Condvar, LazyLock, Mutex, MutexGuard};
use std::time::{Duration, Instant};

const KILL_BOUND: Duration = Duration::from_millis(100);
const KILL_GAP: Duration = Duration::from_millis(2);
const EMPTY_KILLS: u8 = 2;
const START_BOUND: Duration = Duration::from_secs(1);

pub fn keep_exited_children() {
    unsafe { libc::signal(libc::SIGCHLD, libc::SIG_DFL) };
}

fn handed_off() -> bool {
    let monitor = getppid().map(|pid| pid.as_raw_pid().to_string());
    monitor.is_some() && std::env::var(crate::account_store::HANDOFF).ok() == monitor
}

fn kill_groups(leaders: &[u32]) {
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

#[derive(Default)]
struct State {
    groups: Vec<u32>,
    starting: usize,
    closed: bool,
}

#[derive(Default)]
pub(crate) struct Children {
    state: Mutex<State>,
    started: Condvar,
}

impl Children {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn of_process() -> &'static Arc<Self> {
        static CHILDREN: LazyLock<Arc<Children>> = LazyLock::new(Default::default);
        &CHILDREN
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn spawn(self: &Arc<Self>, command: &mut Command) -> io::Result<Group> {
        self.start(command, true)
    }

    pub(crate) fn spawn_bounded(self: &Arc<Self>, command: &mut Command) -> io::Result<Group> {
        self.start(command, !handed_off())
    }

    fn start(self: &Arc<Self>, command: &mut Command, leads: bool) -> io::Result<Group> {
        let refused = || io::Error::other("no process may start any more");
        {
            let mut state = self.state();
            if state.closed {
                return Err(refused());
            }
            state.starting += 1;
        }
        if leads {
            command.process_group(0);
        }
        let spawned = command.spawn();
        let mut state = self.state();
        state.starting -= 1;
        self.started.notify_all();
        let group = Group {
            child: spawned?,
            children: self.clone(),
            leads,
            reaped: false,
        };
        if leads {
            state.groups.push(group.id());
        }
        if state.closed {
            group.kill();
            drop(state);
            drop(group);
            return Err(refused());
        }
        Ok(group)
    }

    pub(crate) fn kill(&self) {
        let mut state = self.state();
        state.closed = true;
        state.groups.retain(|id| leader(*id) != Leader::Reaped);
        kill_groups(&state.groups);
        let _ = self
            .started
            .wait_timeout_while(state, START_BOUND, |state| state.starting > 0);
    }
}

pub(crate) struct Group {
    child: Child,
    children: Arc<Children>,
    leads: bool,
    reaped: bool,
}

impl Group {
    pub(crate) fn id(&self) -> u32 {
        self.child.id()
    }

    pub(crate) fn stdin(&mut self) -> Option<ChildStdin> {
        self.child.stdin.take()
    }

    pub(crate) fn stdout(&mut self) -> Option<ChildStdout> {
        self.child.stdout.take()
    }

    pub(crate) fn reaped(&self) -> bool {
        self.reaped
    }

    pub(crate) fn kill(&self) {
        if self.reaped || leader(self.id()) == Leader::Reaped {
            return;
        }
        if self.leads {
            kill_groups(&[self.id()]);
        } else if let Some(pid) = Pid::from_raw(self.id() as i32) {
            let _ = kill_process(pid, Signal::KILL);
        }
    }

    pub(crate) fn kill_leader(&mut self) {
        let _ = self.child.kill();
    }

    pub(crate) fn try_reap(&mut self) -> io::Result<Option<ExitStatus>> {
        let mut state = self.children.state();
        let status = self.child.try_wait();
        let lost = |error: &io::Error| error.raw_os_error() == Some(libc::ECHILD);
        if matches!(&status, Ok(Some(_))) || status.as_ref().is_err_and(lost) {
            state.groups.retain(|group| *group != self.child.id());
            self.reaped = true;
        }
        status
    }

    pub(crate) fn stop(&mut self) -> io::Result<ExitStatus> {
        self.kill();
        if self.leads && !self.reaped {
            kill_group_after_exit(self.id());
        }
        loop {
            if let Some(status) = self.try_reap()? {
                return Ok(status);
            }
            std::thread::sleep(KILL_GAP);
        }
    }
}

impl Drop for Group {
    fn drop(&mut self) {
        if !self.reaped {
            let _ = self.stop();
        }
    }
}

fn kill_group_after_exit(id: u32) {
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

        pub(crate) fn signalled_reaped(&self) -> bool {
            self.signalled_reaped.get()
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
