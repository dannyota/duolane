use super::*;

#[test]
fn state_directory_must_be_absolute() {
    assert_eq!(
        checked_state_dir("state".into()).unwrap_err().to_string(),
        "the state directory must be an absolute path; set DUOLANE_STATE_DIR to one"
    );
    assert_eq!(
        checked_state_dir("/state".into()).unwrap(),
        PathBuf::from("/state")
    );
}

#[test]
fn bound_socket_must_be_in_locked_directory() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("state");
    fs::create_dir(&dir).unwrap();
    let guard = lock_socket_dir(&dir).unwrap();
    let listener = std::os::unix::net::UnixListener::bind(&guard.path).unwrap();
    assert!(guard.check_bound_socket().is_ok());
    drop(listener);
    fs::remove_file(&guard.path).unwrap();
    fs::rename(&dir, root.path().join("old")).unwrap();
    fs::create_dir(&dir).unwrap();
    let _replacement = std::os::unix::net::UnixListener::bind(&guard.path).unwrap();
    assert_eq!(
        guard.check_bound_socket().unwrap_err().to_string(),
        "state directory changed during startup"
    );
}

#[test]
fn guard_unlinks_in_original_directory_after_rename() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("state");
    std::fs::create_dir(&dir).unwrap();
    let guard = lock_socket_dir(&dir).unwrap();
    let name = guard.path.file_name().unwrap().to_owned();
    std::fs::rename(&dir, root.path().join("old")).unwrap();
    std::fs::create_dir(&dir).unwrap();
    std::fs::write(dir.join(&name), b"keep").unwrap();
    drop(guard);
    assert_eq!(std::fs::read(dir.join(name)).unwrap(), b"keep");
}

#[test]
fn stopping_errors_are_distinct_from_missing_sessions() {
    for input in [
        "workspace changed; restart the service",
        "service stopping",
        "agy process cleanup could not be confirmed; restart the service",
    ] {
        assert_eq!(
            safe_error(input),
            "Antigravity bridge is stopping or must be restarted"
        );
    }
    assert_eq!(
        safe_error("session not found"),
        "session not found in this workspace"
    );
}

#[test]
fn occupied_lock_and_non_socket_targets_are_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let guard = lock_socket_dir(dir.path()).unwrap();
    assert_eq!(guard.path.file_name().unwrap(), "bridge.sock");
    assert!(lock_socket_dir(dir.path()).is_err());
    let socket = guard.path.clone();
    drop(guard);
    std::fs::write(&socket, b"keep").unwrap();
    assert!(lock_socket_dir(dir.path()).is_err());
    assert_eq!(std::fs::read(&socket).unwrap(), b"keep");
    std::fs::remove_file(&socket).unwrap();
    assert!(lock_socket_dir(dir.path()).is_ok());
}

#[test]
fn hub_keeps_resolved_workspace_after_replacement() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("workspace");
    fs::create_dir(&path).unwrap();
    let original = Workspace::resolve(&path).unwrap();
    let original_ino = original.ino;
    fs::rename(&path, root.path().join("old")).unwrap();
    fs::create_dir(&path).unwrap();
    let replacement = Workspace::resolve(&path).unwrap();
    let hub = Hub::new(
        PathBuf::from("/unused"),
        original,
        File::open(root.path()).unwrap(),
        false,
    )
    .unwrap();
    assert_eq!(hub.workspace().2, original_ino);
    assert_ne!(hub.workspace().2, replacement.ino);
}

#[tokio::test]
async fn frame_requires_matching_workspace_identity() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = Workspace::resolve(dir.path()).unwrap();
    let bridge = Bridge::new(
        PathBuf::from("/unused"),
        Arc::new(File::open(dir.path()).unwrap()),
        true,
        false,
    );
    for (path, ino, expected) in [
        (
            workspace.path.join("other"),
            workspace.ino,
            "workspace mismatch",
        ),
        (
            workspace.path.clone(),
            workspace.ino.wrapping_add(1),
            "workspace mismatch",
        ),
        (workspace.path.clone(), workspace.ino, "agy request failed"),
    ] {
        let (mut client, server) = UnixStream::pair().unwrap();
        let task = tokio::spawn(handle(server, bridge.clone(), false));
        let frame = Frame {
            workspace: path,
            dev: workspace.dev,
            ino,
            request: Request::Status {
                task_id: "invalid".into(),
                cursor: None,
                wait_secs: None,
            },
        };
        wire::write(&mut client, &serde_json::to_value(frame).unwrap())
            .await
            .unwrap();
        let reply = wire::Reader::new(&mut client)
            .next()
            .await
            .unwrap()
            .unwrap();
        assert_eq!(reply["error"], expected);
        task.await.unwrap();
    }
}

#[tokio::test]
async fn reserved_connection_serves_cancel_and_rejects_list() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = Workspace::resolve(dir.path()).unwrap();
    let bridge = Bridge::new(
        "/unused".into(),
        Arc::new(File::open(dir.path()).unwrap()),
        false,
        false,
    );
    let guard = lock_socket_dir(dir.path()).unwrap();
    let socket = guard.path.clone();
    let listener = UnixListener::bind(&socket).unwrap();
    let service = Service::start(bridge, listener, guard);
    let mut occupied = Vec::new();
    for _ in 0..256 {
        occupied.push(UnixStream::connect(&socket).await.unwrap());
    }
    for (request, expected) in [
        (
            Request::Cancel {
                task_id: "missing".into(),
            },
            "agy request failed",
        ),
        (Request::List { cursor: None }, "bridge is busy"),
    ] {
        let mut client = UnixStream::connect(&socket).await.unwrap();
        wire::write(
            &mut client,
            &serde_json::to_value(Frame {
                workspace: workspace.path.clone(),
                dev: workspace.dev,
                ino: workspace.ino,
                request,
            })
            .unwrap(),
        )
        .await
        .unwrap();
        let reply = wire::Reader::new(&mut client)
            .next()
            .await
            .unwrap()
            .unwrap();
        assert_eq!(reply["error"], expected);
    }
    drop(occupied);
    service.stop().await;
}

#[tokio::test]
async fn shutdown_does_not_wait_for_partial_request() {
    use tokio::io::AsyncWriteExt;
    let dir = tempfile::tempdir().unwrap();
    let bridge = Bridge::new(
        PathBuf::from("/unused"),
        Arc::new(File::open(dir.path()).unwrap()),
        true,
        false,
    );
    let (mut client, server) = UnixStream::pair().unwrap();
    let mut requests = JoinSet::new();
    requests.spawn(handle(server, bridge.clone(), false));
    client.write_all(b"{").await.unwrap();
    tokio::task::yield_now().await;
    tokio::time::timeout(
        Duration::from_secs(1),
        stop_requests(&mut requests, &bridge),
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn concurrent_stop_waits_for_socket_cleanup() {
    let dir = tempfile::tempdir().unwrap();
    let guard = lock_socket_dir(dir.path()).unwrap();
    let path = guard.path.clone();
    let listener = UnixListener::bind(&path).unwrap();
    let bridge = Bridge::new(
        PathBuf::from("/unused"),
        Arc::new(File::open(dir.path()).unwrap()),
        true,
        false,
    );
    let service = Service::start(bridge, listener, guard);
    assert!(path.exists());
    tokio::time::timeout(Duration::from_secs(2), async {
        tokio::join!(service.stop(), service.stop());
        service.stop().await;
    })
    .await
    .unwrap();
    assert!(!path.exists());
}

#[tokio::test]
async fn socket_pair_accepts_same_owner_peers() {
    let (first, second) = UnixStream::pair().unwrap();
    assert!(check_peer(&first).is_ok());
    assert!(check_peer(&second).is_ok());
}

#[tokio::test]
async fn reserved_status_rejects_wait_over_limit() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = Workspace::resolve(dir.path()).unwrap();
    let bridge = Bridge::new(
        "/unused".into(),
        Arc::new(File::open(dir.path()).unwrap()),
        false,
        false,
    );
    let created = bridge
        .request(
            &workspace.path,
            workspace.dev,
            workspace.ino,
            Request::Send {
                session_id: "s".into(),
                message: "hello".into(),
                model: None,
                timeout_secs: None,
            },
        )
        .await
        .unwrap();
    let id = created["task_id"].as_str().unwrap().to_owned();
    for (reserved, wait, valid) in [(false, 61, false), (true, 61, false), (true, 60, true)] {
        let (mut client, server) = UnixStream::pair().unwrap();
        let task = tokio::spawn(handle(server, bridge.clone(), reserved));
        let frame = Frame {
            workspace: workspace.path.clone(),
            dev: workspace.dev,
            ino: workspace.ino,
            request: Request::Status {
                task_id: id.clone(),
                cursor: None,
                wait_secs: Some(wait),
            },
        };
        wire::write(&mut client, &serde_json::to_value(frame).unwrap())
            .await
            .unwrap();
        let reply = wire::Reader::new(&mut client)
            .next()
            .await
            .unwrap()
            .unwrap();
        assert_eq!(reply.get("result").is_some(), valid);
        task.await.unwrap();
    }
    bridge.begin_shutdown();
    bridge.closed().await;
}
