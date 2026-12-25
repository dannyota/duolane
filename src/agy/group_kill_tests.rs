use crate::agy::acp::Client;
use crate::agy::children::Children;
use crate::process_group::probe::LateMembers;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::process::Command;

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

async fn stop_a_session(late: impl FnOnce() -> LateMembers) {
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("agy");
    std::fs::write(&program, "#!/bin/sh\nexec /bin/sleep 90\n").unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    let workspace = std::fs::File::open(dir.path()).unwrap();
    let mut client = Client::start(&program, &workspace, true).unwrap();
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
    stop_a_session(LateMembers::join_after_exit).await;
}
