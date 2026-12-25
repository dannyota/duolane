use super::probe::LateMembers;
use super::*;
use crate::agy::acp::Client;
use crate::agy::children::Children;
use std::os::unix::fs::PermissionsExt;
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
fn registry_kill_reaches_a_member_that_joins_after_the_first_kill() {
    let mut child = sleeping_leader();
    let registry = Children::new();
    registry.insert(child.id()).unwrap();
    let late = LateMembers::join(1);
    registry.kill();
    late.assert_killed();
    child.wait().unwrap();
}

#[test]
fn registry_kill_is_bounded_while_members_keep_joining() {
    let mut child = sleeping_leader();
    let registry = Children::new();
    registry.insert(child.id()).unwrap();
    let most = 200;
    let late = LateMembers::join(most);
    registry.kill();
    assert!(late.count() < most);
    late.stop_joining();
    kill_groups(&[child.id()]);
    late.assert_killed();
    child.wait().unwrap();
}

#[tokio::test]
async fn session_stop_reaches_a_member_that_joins_after_the_first_kill() {
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("agy");
    std::fs::write(&program, "#!/bin/sh\nexec /bin/sleep 90\n").unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    let workspace = std::fs::File::open(dir.path()).unwrap();
    let mut client = Client::start(&program, &workspace, true).unwrap();
    let late = LateMembers::join(1);
    client.stop_immediately().await.unwrap();
    drop(client);
    late.assert_killed();
}
