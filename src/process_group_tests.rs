use super::probe::{LateMembers, WATCHDOG};
use super::*;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command};

fn sleeping_leader() -> Child {
    Command::new("/bin/sleep")
        .arg("90")
        .process_group(0)
        .spawn()
        .unwrap()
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
    stop_group(child.id());
    assert!(started.elapsed() < WATCHDOG);
    late.assert_killed();
    child.wait().unwrap();
}

#[test]
fn stopping_a_group_kills_again_after_the_leader_exits() {
    let mut child = sleeping_leader();
    let late = LateMembers::join_after_exit(1);
    let started = Instant::now();
    stop_group(child.id());
    assert!(started.elapsed() < WATCHDOG);
    late.assert_killed();
    child.wait().unwrap();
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
    child.wait().unwrap();
}

#[test]
fn stopping_the_children_ends_each_group_and_spares_a_plain_child() {
    let mut leaders = [sleeping_leader(), sleeping_leader()];
    let mut plain = Command::new("/bin/sleep").arg("90").spawn().unwrap();
    stop_children();
    let stopped = leaders.each_ref().map(|child| leader(child.id()));
    let spared = leader(plain.id());
    for child in leaders.iter_mut().chain([&mut plain]) {
        child.kill().unwrap();
        child.wait().unwrap();
    }
    assert_eq!(stopped, [Leader::Exited, Leader::Exited]);
    assert_eq!(spared, Leader::Running);
}
