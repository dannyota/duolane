use crate::agy::acp::{Client, Launch};
use crate::agy::children::Children;
use crate::process_group::probe::{LateMembers, WATCHDOG};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::process::Command;
use std::sync::Arc;
use std::time::Instant;

#[test]
fn registry_kill_reaches_a_member_that_joins_after_the_first_kill() {
    let mut child = Command::new("/bin/sleep")
        .arg("90")
        .process_group(0)
        .spawn()
        .unwrap();
    let registry = Children::new();
    registry.insert(child.id()).unwrap();
    let late = LateMembers::join(1);
    registry.kill();
    late.assert_killed();
    child.wait().unwrap();
}

fn sleeping_agy() -> (tempfile::TempDir, std::path::PathBuf, std::fs::File) {
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("agy");
    std::fs::write(&program, "#!/bin/sh\nexec /bin/sleep 90\n").unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    let workspace = std::fs::File::open(dir.path()).unwrap();
    (dir, program, workspace)
}

fn session() -> (tempfile::TempDir, Client) {
    let (dir, program, workspace) = sleeping_agy();
    let client = Client::start(&program, &workspace, true).unwrap();
    (dir, client)
}

fn start_refused(children: Children) {
    let (_dir, program, workspace) = sleeping_agy();
    let started = Client::start_shared(
        &program,
        &workspace,
        Launch::Bypass,
        Arc::new(children),
        None,
    );
    assert!(started.is_err());
}

async fn stop_a_session(late: impl FnOnce() -> LateMembers) {
    let (_dir, mut client) = session();
    let late = late();
    client.stop_immediately().await.unwrap();
    drop(client);
    late.assert_killed();
}

#[tokio::test]
async fn session_stop_reaches_a_member_that_joins_after_the_first_kill() {
    stop_a_session(|| LateMembers::join(1)).await;
}

#[tokio::test]
async fn session_stop_kills_again_after_the_leader_exits() {
    stop_a_session(|| LateMembers::join_after_exit(1)).await;
}

#[tokio::test]
async fn a_cancelled_session_stop_leaves_the_kill_to_drop() {
    let (_dir, mut client) = session();
    let late = LateMembers::join(2);
    {
        let mut stop = std::pin::pin!(client.stop_immediately());
        let ready = std::future::poll_fn(|context| {
            let poll = std::future::Future::poll(stop.as_mut(), context);
            std::task::Poll::Ready(poll.is_ready())
        })
        .await;
        assert!(!ready);
        assert_eq!(late.count(), 1);
    }
    drop(client);
    assert_eq!(late.count(), 2);
    late.assert_killed();
}

#[tokio::test]
async fn a_session_stop_yields_between_the_kills_after_the_leader_exits() {
    let (_dir, mut client) = session();
    let late = LateMembers::join_after_exit(1);
    {
        let mut stop = std::pin::pin!(client.stop_immediately());
        let ready = std::future::poll_fn(|context| {
            let poll = std::future::Future::poll(stop.as_mut(), context);
            if late.count() == 1 || poll.is_ready() {
                std::task::Poll::Ready(poll.is_ready())
            } else {
                std::task::Poll::Pending
            }
        })
        .await;
        assert!(!ready);
        stop.await.unwrap();
    }
    late.assert_killed();
}

#[tokio::test]
async fn dropping_a_running_session_reaches_a_late_member() {
    let (_dir, client) = session();
    let late = LateMembers::join(1);
    drop(client);
    late.assert_killed();
}

#[tokio::test]
async fn abandoning_a_session_kills_again_after_the_leader_exits() {
    let (_dir, client) = session();
    let late = LateMembers::join_after_exit(1);
    let started = Instant::now();
    client.abandon();
    assert!(started.elapsed() < WATCHDOG);
    late.assert_killed();
}

#[tokio::test]
async fn a_refused_session_kills_again_after_the_leader_exits() {
    let children = Children::new();
    children.kill();
    let late = LateMembers::join_after_exit(1);
    let started = Instant::now();
    start_refused(children);
    assert!(started.elapsed() < WATCHDOG);
    late.assert_killed();
}

#[test]
fn a_session_without_pipes_kills_again_after_the_leader_exits() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let handle = runtime.handle().clone();
    drop(runtime);
    let _context = handle.enter();
    let late = LateMembers::join_after_exit(1);
    let started = Instant::now();
    start_refused(Children::new());
    assert!(started.elapsed() < WATCHDOG);
    late.assert_killed();
}
