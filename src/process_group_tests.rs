use super::probe::{LateMembers, WATCHDOG};
use super::*;
use std::io::{Read, Write};
use std::process::Stdio;
use std::sync::mpsc;

fn sleeping_group(children: &Arc<Children>) -> Group {
    children
        .spawn(Command::new("/bin/sleep").arg("90"))
        .unwrap()
}

fn sleeping_leader() -> Group {
    sleeping_group(&Arc::default())
}

fn alive(pid: i32) -> bool {
    unsafe { libc::kill(pid, 0) == 0 }
}

fn until(mut check: impl FnMut() -> bool) {
    let started = Instant::now();
    while !check() {
        assert!(started.elapsed() < WATCHDOG);
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn one_empty_kill_does_not_end_the_pass() {
    let mut live = [false, true, false, false].into_iter();
    let mut sent = 0;
    kill_until(&[2], Duration::from_secs(60), false, |_| {
        sent += 1;
        live.next().unwrap_or(false)
    });
    assert_eq!(sent, 4);
}

#[test]
fn a_round_that_outlasts_the_bound_is_followed_by_another() {
    let mut sent = 0;
    kill_until(&[2], Duration::ZERO, false, |_| {
        sent += 1;
        true
    });
    assert_eq!(sent, 2);
}

#[test]
fn stopping_a_group_reaches_a_member_that_joins_after_the_first_kill() {
    let mut child = sleeping_leader();
    let late = LateMembers::join(1);
    let started = Instant::now();
    child.stop().unwrap();
    assert!(started.elapsed() < WATCHDOG);
    late.assert_killed();
}

#[test]
fn stopping_a_group_kills_again_after_the_leader_exits() {
    let mut child = sleeping_leader();
    let late = LateMembers::join_after_exit(1);
    let started = Instant::now();
    child.stop().unwrap();
    assert!(started.elapsed() < WATCHDOG);
    late.assert_killed();
}

#[test]
fn killing_is_bounded_while_members_keep_joining() {
    let mut child = sleeping_leader();
    let most = 200;
    let late = LateMembers::join(most);
    kill_groups(&[child.id()]);
    assert!(late.count() < most);
    late.stop_joining();
    kill_groups(&[child.id()]);
    late.assert_killed();
    child.stop().unwrap();
}

#[test]
fn a_kill_reaches_a_group_whose_leader_exited() {
    let children = Arc::<Children>::default();
    let mut command = Command::new("/bin/sh");
    command.args(["-c", "/bin/sleep 90 >/dev/null & echo $!"]);
    let mut group = children.spawn(command.stdout(Stdio::piped())).unwrap();
    let mut member = String::new();
    let mut stdout = group.stdout().unwrap();
    stdout.read_to_string(&mut member).unwrap();
    let member: i32 = member.trim().parse().unwrap();
    until(|| leader(group.id()) == Leader::Exited);
    assert!(alive(member));
    children.kill();
    until(|| !alive(member));
    assert!(leader(group.id()) == Leader::Exited);
}

#[test]
fn a_group_is_reaped_only_under_the_lock_that_a_kill_holds() {
    let children = Arc::<Children>::default();
    let mut group = sleeping_group(&children);
    let id = group.id();
    let held = children.state();
    group.kill();
    until(|| leader(id) == Leader::Exited);
    let (send, reaping) = mpsc::channel();
    let reaper = std::thread::spawn(move || {
        send.send(()).unwrap();
        group.try_reap().unwrap().is_some()
    });
    reaping.recv_timeout(WATCHDOG).unwrap();
    for _ in 0..50 {
        std::thread::sleep(Duration::from_millis(2));
        assert_eq!(leader(id), Leader::Exited);
    }
    drop(held);
    assert!(reaper.join().unwrap());
    assert!(children.state().groups.is_empty());
}

#[test]
fn a_kill_ends_a_process_that_is_still_starting_and_refuses_the_next() {
    use std::os::fd::OwnedFd;
    let children = Arc::<Children>::default();
    let (mut arrived, arrives) = std::io::pipe().unwrap();
    let (held, mut release) = std::io::pipe().unwrap();
    let (arrives, held) = (OwnedFd::from(arrives), OwnedFd::from(held));
    let mut command = Command::new("/bin/sleep");
    unsafe {
        command.arg("90").pre_exec(move || {
            let id = rustix::process::getpid().as_raw_pid();
            rustix::io::write(&arrives, &id.to_ne_bytes())?;
            rustix::io::read(&held, &mut [0_u8; 1])?;
            Ok(())
        });
    }
    let starter = children.clone();
    let starting = std::thread::spawn(move || starter.spawn(&mut command).is_err());
    let mut id = [0; 4];
    arrived.read_exact(&mut id).unwrap();
    let killer = children.clone();
    let (send, killed) = mpsc::channel();
    std::thread::spawn(move || {
        killer.kill();
        send.send(()).unwrap();
    });
    until(|| children.state().closed);
    release.write_all(b"x").unwrap();
    assert!(starting.join().unwrap());
    killed.recv_timeout(WATCHDOG).unwrap();
    assert!(!alive(i32::from_ne_bytes(id)));
    let refused = children.spawn(&mut Command::new("/bin/sleep"));
    assert!(refused.is_err());
}

#[test]
fn a_dropped_group_is_stopped_and_forgotten() {
    let children = Arc::<Children>::default();
    let group = sleeping_group(&children);
    let id = group.id() as i32;
    drop(group);
    assert!(!alive(id));
    assert!(children.state().groups.is_empty());
}

#[test]
fn nothing_is_sent_to_a_leader_that_someone_else_reaped() {
    let children = Arc::<Children>::default();
    let mut group = sleeping_group(&children);
    let id = group.id() as i32;
    let reaped = unsafe {
        libc::kill(id, libc::SIGKILL);
        libc::waitpid(id, std::ptr::null_mut(), 0)
    };
    assert_eq!(reaped, id);
    let sent = LateMembers::join(0);
    children.kill();
    assert!(group.stop().is_err());
    drop(group);
    assert!(!sent.signalled_reaped());
}

#[test]
fn the_startup_call_keeps_exited_children_for_their_parent() {
    unsafe { libc::signal(libc::SIGCHLD, libc::SIG_IGN) };
    keep_exited_children();
    let status = Command::new("/bin/sh").args(["-c", "exit 3"]).status();
    assert!(status.is_ok_and(|status| status.code() == Some(3)));
}
