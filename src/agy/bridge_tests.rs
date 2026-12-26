use super::*;
use crate::agy::local::Workspace;

fn workspace(root: &Path, name: &str) -> Workspace {
    let path = root.join(name);
    std::fs::create_dir(&path).unwrap();
    Workspace::resolve(&path).unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stalled_open_does_not_block_other_projects_or_shutdown() {
    let dir = tempfile::tempdir().unwrap();
    let first = workspace(dir.path(), "first");
    let second = workspace(dir.path(), "second");
    let bridge = Bridge::new("/unused".into(), false, false);
    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let other = bridge.clone();
    let opening = tokio::task::spawn_blocking(move || {
        other
            .project_with_open(&first.path, first.dev, first.ino, |path| {
                started_tx.send(()).unwrap();
                release_rx.recv().unwrap();
                Workspace::resolve(path)
            })
            .err()
            .unwrap()
            .to_string()
    });
    started_rx.await.unwrap();
    let response = tokio::time::timeout(
        crate::test_watchdog::TEST_WATCHDOG,
        bridge.request(
            &second.path,
            second.dev,
            second.ino,
            Request::Status {
                task_id: "missing".into(),
                cursor: None,
                wait_secs: None,
                include_events: None,
                include_prompt: None,
            },
        ),
    )
    .await
    .unwrap();
    assert_eq!(
        response.unwrap_err().to_string(),
        "invalid task ID; use a UUID or a prefix of at least 8 characters"
    );
    bridge.begin_shutdown();
    tokio::time::timeout(crate::test_watchdog::TEST_WATCHDOG, bridge.closed())
        .await
        .unwrap();
    release_tx.send(()).unwrap();
    assert_eq!(opening.await.unwrap(), "service stopping");
}

#[test]
fn permissions_stay_in_registration_order_across_projects() {
    let bridge = Bridge::new("/unused".into(), true, true);
    let first = super::super::task::Task::new_shared(
        "a".into(),
        true,
        bridge.inner.permissions.clone(),
        "/a".into(),
    );
    let second = super::super::task::Task::new_shared(
        "b".into(),
        true,
        bridge.inner.permissions.clone(),
        "/b".into(),
    );
    let (a, _a_rx) = first
        .open_permission(
            "first".into(),
            tokio::time::Instant::now() + std::time::Duration::from_secs(60),
        )
        .unwrap();
    let (b, _b_rx) = second
        .open_permission(
            "second".into(),
            tokio::time::Instant::now() + std::time::Duration::from_secs(60),
        )
        .unwrap();
    assert_eq!(bridge.pending_permission().unwrap().id, a);
    assert_eq!(bridge.pending_permission().unwrap().id, a);
    assert!(first.decide_permission(a, true));
    assert_eq!(bridge.pending_permission().unwrap().id, b);
    second.cancel();
    assert!(bridge.pending_permission().is_none());
}

#[tokio::test]
async fn isolates_projects_and_replaces_only_when_idle() {
    let dir = tempfile::tempdir().unwrap();
    let first = workspace(dir.path(), "first");
    let second = workspace(dir.path(), "second");
    let bridge = Bridge::new("/unused".into(), false, false);
    let task = bridge
        .request(
            &first.path,
            first.dev,
            first.ino,
            Request::Send {
                session_id: "s".into(),
                message: "hello".into(),
                model: None,
                effort: None,
                timeout_secs: None,
            },
        )
        .await
        .unwrap();
    let id = task["task_id"].as_str().unwrap().to_owned();
    assert!(
        bridge
            .request(
                &second.path,
                second.dev,
                second.ino,
                Request::Status {
                    task_id: id.clone(),
                    cursor: None,
                    wait_secs: None,
                    include_events: None,
                    include_prompt: None,
                }
            )
            .await
            .is_err()
    );
    let (_, operation) = bridge.project(&first.path, first.dev, first.ino).unwrap();
    std::fs::rename(&first.path, dir.path().join("old")).unwrap();
    std::fs::create_dir(&first.path).unwrap();
    let replacement = Workspace::resolve(&first.path).unwrap();
    assert_eq!(
        bridge
            .request(
                &replacement.path,
                replacement.dev,
                replacement.ino,
                Request::Status {
                    task_id: id.clone(),
                    cursor: None,
                    wait_secs: None,
                    include_events: None,
                    include_prompt: None,
                }
            )
            .await
            .unwrap_err()
            .to_string(),
        "project directory was replaced while tasks are running"
    );
    drop(operation);
    tokio::time::timeout(crate::test_watchdog::TEST_WATCHDOG, async {
        loop {
            if !bridge.inner.state.lock().unwrap().projects[&first.path]
                .hub
                .busy()
            {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        bridge
            .request(
                &replacement.path,
                replacement.dev,
                replacement.ino,
                Request::Status {
                    task_id: id,
                    cursor: None,
                    wait_secs: None,
                    include_events: None,
                    include_prompt: None,
                }
            )
            .await
            .unwrap_err()
            .to_string(),
        "task not found in this workspace"
    );
    assert_eq!(bridge.projects().len(), 2);
    bridge.begin_shutdown();
    bridge.closed().await;
}

#[test]
fn evicts_only_idle_projects_and_limits_processes_across_hubs() {
    let dir = tempfile::tempdir().unwrap();
    let first = workspace(dir.path(), "first");
    let second = workspace(dir.path(), "second");
    let third = workspace(dir.path(), "third");
    let mut bridge = Bridge::new("/unused".into(), false, false);
    Arc::get_mut(&mut bridge.inner).unwrap().limit = 2;
    let (one, one_op) = bridge.project(&first.path, first.dev, first.ino).unwrap();
    let (two, two_op) = bridge
        .project(&second.path, second.dev, second.ino)
        .unwrap();
    assert_eq!(
        bridge
            .project(&third.path, third.dev, third.ino)
            .err()
            .unwrap()
            .to_string(),
        "too many active projects"
    );
    drop(one_op);
    let (_, third_op) = bridge.project(&third.path, third.dev, third.ino).unwrap();
    assert!(!bridge.projects().iter().any(|p| p.workspace == first.path));
    drop(third_op);
    drop(two_op);
    let mut reservations = Vec::new();
    for n in 0..50 {
        reservations.push(if n % 2 == 0 {
            one.reserve(None).unwrap()
        } else {
            two.reserve(None).unwrap()
        });
    }
    assert_eq!(
        one.reserve(None).err().unwrap().to_string(),
        "process limit reached"
    );
    reservations.pop();
    assert!(one.reserve(None).is_ok());
}

#[test]
fn records_survive_project_eviction() {
    let dir = tempfile::tempdir().unwrap();
    let first = workspace(dir.path(), "first");
    let second = workspace(dir.path(), "second");
    let mut bridge = Bridge::new("/unused".into(), false, false);
    Arc::get_mut(&mut bridge.inner).unwrap().limit = 1;
    let (hub, operation) = bridge.project(&first.path, first.dev, first.ino).unwrap();
    hub.remember("empty");
    drop(operation);
    drop(hub);
    drop(
        bridge
            .project(&second.path, second.dev, second.ino)
            .unwrap(),
    );
    let (hub, _) = bridge.project(&first.path, first.dev, first.ino).unwrap();
    assert!(hub.is_remembered("empty"));
}

#[tokio::test]
async fn records_survive_replacement_but_not_bridge_restart() {
    let dir = tempfile::tempdir().unwrap();
    let first = workspace(dir.path(), "workspace");
    let bridge = Bridge::new("/unused".into(), false, false);
    let (old_hub, operation) = bridge.project(&first.path, first.dev, first.ino).unwrap();
    old_hub.remember("empty");
    drop(operation);
    std::fs::rename(&first.path, dir.path().join("old")).unwrap();
    std::fs::create_dir(&first.path).unwrap();
    let replacement = Workspace::resolve(&first.path).unwrap();
    let (new_hub, operation) = bridge
        .project(&replacement.path, replacement.dev, replacement.ino)
        .unwrap();
    assert!(new_hub.is_remembered("empty"));
    drop(operation);
    bridge.begin_shutdown();
    bridge.closed().await;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::PermissionsExt;
    let digest = ring::digest::digest(&ring::digest::SHA256, first.path.as_os_str().as_bytes());
    let name = format!(
        "sessions-{}",
        digest
            .as_ref()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    );
    let legacy = dir.path().join(name);
    let contents = serde_json::json!({"workspace":first.path,"ids":["empty"]}).to_string();
    std::fs::write(&legacy, &contents).unwrap();
    std::fs::set_permissions(&legacy, std::fs::Permissions::from_mode(0o600)).unwrap();
    let new_bridge = Bridge::new("/unused".into(), false, false);
    let (restarted, operation) = new_bridge
        .project(&replacement.path, replacement.dev, replacement.ino)
        .unwrap();
    assert!(!restarted.is_remembered("empty"));
    assert_eq!(std::fs::read_to_string(legacy).unwrap(), contents);
    drop(operation);
    new_bridge.begin_shutdown();
    new_bridge.closed().await;
}

#[tokio::test]
async fn rejects_mismatched_directory_identity() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = Workspace::resolve(dir.path()).unwrap();
    let bridge = Bridge::new("/unused".into(), false, false);
    let result = bridge
        .request(
            &workspace.path,
            workspace.dev,
            workspace.ino.wrapping_add(1),
            Request::Status {
                task_id: "invalid".into(),
                cursor: None,
                wait_secs: None,
                include_events: None,
                include_prompt: None,
            },
        )
        .await;
    assert_eq!(result.unwrap_err().to_string(), "workspace mismatch");
    assert!(bridge.projects().is_empty());
}
