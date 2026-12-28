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
    assert_eq!(
        safe_error("unknown task"),
        "task not found in this workspace"
    );
    assert_eq!(safe_error("invalid task"), "agy request failed");
    assert_eq!(
        safe_error(super::super::task::INVALID_CURSOR),
        "invalid cursor; use next_cursor from the last status"
    );
    assert_eq!(safe_error("invalid cursor"), "agy request failed");
    for bad in [
        "turn timeout exceeds ceiling of 01800 seconds",
        "turn timeout exceeds ceiling of 86401 seconds",
        "turn timeout exceeds ceiling of 1800 seconds\nsecret",
    ] {
        assert_eq!(safe_error(bad), "agy request failed");
        assert_eq!(map_reply_error(Some(bad), "0.18.0"), "agy request failed");
    }
    assert_eq!(
        safe_error("model confirmation failed"),
        "requested model is unavailable"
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
    let hub = Hub::new(PathBuf::from("/unused"), original, false).unwrap();
    assert_eq!(hub.workspace().2, original_ino);
    assert_ne!(hub.workspace().2, replacement.ino);
}

#[tokio::test]
async fn frame_requires_matching_workspace_identity() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = Workspace::resolve(dir.path()).unwrap();
    let bridge = Bridge::new(PathBuf::from("/unused"), true, false);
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
        (
            workspace.path.clone(),
            workspace.ino,
            "invalid task ID; use a UUID or a prefix of at least 8 characters",
        ),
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
                include_events: None,
                include_prompt: None,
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
    let bridge = Bridge::new("/unused".into(), false, false);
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
            "invalid task ID; use a UUID or a prefix of at least 8 characters",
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
    let bridge = Bridge::new(PathBuf::from("/unused"), true, false);
    let (mut client, server) = UnixStream::pair().unwrap();
    let mut requests = JoinSet::new();
    let started = std::time::Instant::now();
    requests.spawn(handle(server, bridge.clone(), false));
    client.write_all(b"{").await.unwrap();
    tokio::task::yield_now().await;
    tokio::time::timeout(
        crate::test_watchdog::TEST_WATCHDOG,
        stop_requests(&mut requests, &bridge),
    )
    .await
    .unwrap();
    assert!(started.elapsed() < super::IO_TIMEOUT);
}

#[tokio::test]
async fn concurrent_stop_waits_for_socket_cleanup() {
    let dir = tempfile::tempdir().unwrap();
    let guard = lock_socket_dir(dir.path()).unwrap();
    let path = guard.path.clone();
    let listener = UnixListener::bind(&path).unwrap();
    let bridge = Bridge::new(PathBuf::from("/unused"), true, false);
    let service = Service::start(bridge, listener, guard);
    assert!(path.exists());
    tokio::time::timeout(crate::test_watchdog::TEST_WATCHDOG, async {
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
    let bridge = Bridge::new("/unused".into(), false, false);
    let created = bridge
        .request(
            &workspace.path,
            workspace.dev,
            workspace.ino,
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
                include_events: None,
                include_prompt: None,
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

#[tokio::test]
async fn bridge_distinguishes_unsupported_json_invalid_input_and_bad_peer() {
    use tokio::io::AsyncWriteExt;
    let bridge = Bridge::new(PathBuf::from("/unused"), true, false);
    let expected_unsupported = format!("unsupported request; bridge {}", env!("CARGO_PKG_VERSION"));
    for payload in [
        r#"{"workspace":"/tmp","dev":1,"ino":2,"request":{"op":"future_op"}}"#,
        r#"{"other":true}"#,
    ] {
        let (mut client, server) = UnixStream::pair().unwrap();
        let task = tokio::spawn(handle(server, bridge.clone(), false));
        client
            .write_all(format!("{payload}\n").as_bytes())
            .await
            .unwrap();
        let reply = wire::Reader::new(&mut client)
            .next()
            .await
            .unwrap()
            .unwrap();
        let object = reply.as_object().unwrap();
        assert_eq!(object.len(), 1);
        assert_eq!(
            object.get("error").and_then(Value::as_str),
            Some(expected_unsupported.as_str())
        );
        task.await.unwrap();
    }
    let (mut client, server) = UnixStream::pair().unwrap();
    let task = tokio::spawn(handle(server, bridge.clone(), false));
    client.shutdown().await.unwrap();
    let reply = wire::Reader::new(&mut client)
        .next()
        .await
        .unwrap()
        .unwrap();
    assert_eq!(reply, json!({"error":"invalid request"}));
    task.await.unwrap();

    let (mut client, server) = UnixStream::pair().unwrap();
    let task = tokio::spawn(handle(server, bridge.clone(), false));
    client.write_all(b"not-json\n").await.unwrap();
    let reply = wire::Reader::new(&mut client)
        .next()
        .await
        .unwrap()
        .unwrap();
    assert_eq!(reply, json!({"error":"invalid request"}));
    task.await.unwrap();

    let (mut client, server) = UnixStream::pair().unwrap();
    let task = tokio::spawn(handle_checked(server, bridge.clone(), false, |_| {
        bail!("local peer is not the current user")
    }));
    let _ = client.write_all(b"{\"other\":true}\n").await;
    let reply = wire::Reader::new(&mut client).next().await;
    assert!(!matches!(reply, Ok(Some(_))));
    assert!(
        matches!(reply, Ok(None))
            || matches!(reply, Err(ref err) if err.to_string() == "frame read failed")
    );
    task.await.unwrap();
}

async fn hold_paused_clock() -> (std::sync::mpsc::Sender<()>, tokio::task::JoinHandle<()>) {
    let (release, held) = std::sync::mpsc::channel::<()>();
    let (started, ready) = tokio::sync::oneshot::channel();
    let handle = tokio::task::spawn_blocking(move || {
        let _ = started.send(());
        let _ = held.recv();
    });
    ready.await.unwrap();
    (release, handle)
}

#[tokio::test(start_paused = true)]
async fn bridge_replies_invalid_request_on_read_timeout() {
    let (clock_release, clock_handle) = hold_paused_clock().await;
    let bridge = Bridge::new(PathBuf::from("/unused"), true, false);
    let (mut client, server) = UnixStream::pair().unwrap();
    let task = tokio::spawn(handle(server, bridge, false));
    tokio::task::yield_now().await;
    tokio::time::advance(IO_TIMEOUT).await;
    let reply = wire::Reader::new(&mut client)
        .next()
        .await
        .unwrap()
        .unwrap();
    assert_eq!(reply, json!({"error":"invalid request"}));
    task.await.unwrap();
    drop(clock_release);
    clock_handle.await.unwrap();
}

#[tokio::test]
async fn client_maps_version_errors_and_old_client_keeps_generic_fallback() {
    let dir = tempfile::Builder::new().prefix("agy-").tempdir().unwrap();
    let workspace = Workspace::resolve(dir.path()).unwrap();
    let socket = dir.path().join("bridge.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    let too_long = format!("unsupported request; bridge {}", "1".repeat(33));
    let cases: Vec<(&str, &str, &str)> = vec![
        (
            "unsupported request; bridge 0.9.0",
            "0.15.0",
            "the running bridge is version 0.9.0 and this client is 0.15.0; restart duolane agy serve",
        ),
        (
            "unsupported request; bridge 0.16.0",
            "0.15.0",
            "this client is version 0.15.0 and the running bridge is 0.16.0; restart this client, or run /mcp in Claude Code to reconnect",
        ),
        (
            "unsupported request; bridge 0.15.0",
            "0.15.0",
            "the running bridge and this client are different builds; restart duolane agy serve and this client",
        ),
        (
            "unsupported request; bridge 0.16.0-rc.1",
            "0.15.0",
            "the running bridge and this client are different builds; restart duolane agy serve and this client",
        ),
        (
            "unsupported request; bridge 0.15.0+build.1",
            "0.16.0",
            "the running bridge and this client are different builds; restart duolane agy serve and this client",
        ),
        (
            "unsupported request; bridge 0.15.0",
            "0.16.0-dev",
            "the running bridge and this client are different builds; restart duolane agy serve and this client",
        ),
        (
            "unsupported request; bridge ",
            "0.15.0",
            "agy request failed",
        ),
        (&too_long, "0.15.0", "agy request failed"),
        (
            "unsupported request; bridge 0.15.0; bad",
            "0.15.0",
            "agy request failed",
        ),
        (
            "unsupported request; bridge 0.15.0\n",
            "0.15.0",
            "agy request failed",
        ),
        (
            "unsupported request; bridge 0.15.0/1",
            "0.15.0",
            "agy request failed",
        ),
        (
            "invalid request",
            "0.15.0",
            "the running bridge does not understand this request; restart duolane agy serve",
        ),
        (
            "task not found in this workspace",
            "0.15.0",
            "task not found in this workspace",
        ),
    ];
    let replies: Vec<String> = cases
        .iter()
        .map(|(reply, _, _)| (*reply).to_owned())
        .collect();
    let server = tokio::spawn(async move {
        for reply in replies {
            let (mut stream, _) = listener.accept().await.unwrap();
            let _ = wire::Reader::new(&mut stream).next().await.unwrap();
            wire::write(&mut stream, &json!({"error": reply}))
                .await
                .unwrap();
        }
    });
    for (_, client_version, expected) in &cases {
        let error = request_at_version(
            &socket,
            &workspace,
            Request::List { cursor: None },
            client_version,
        )
        .await
        .unwrap_err();
        assert_eq!(error.to_string(), *expected);
    }
    server.await.unwrap();

    let bridge = Bridge::new(PathBuf::from("/unused"), true, false);
    let (mut client, server) = UnixStream::pair().unwrap();
    let task = tokio::spawn(handle(server, bridge, false));
    wire::write(&mut client, &json!({"other": true}))
        .await
        .unwrap();
    let reply = wire::Reader::new(&mut client)
        .next()
        .await
        .unwrap()
        .unwrap();
    task.await.unwrap();
    let object = reply.as_object().unwrap();
    assert_eq!(object.len(), 1);
    let old_client_message = match object.get("error").and_then(Value::as_str) {
        Some(
            "Antigravity bridge is stopping or must be restarted"
            | "bridge is busy"
            | "session is busy"
            | "session not found in this workspace"
            | "Antigravity is signed out; sign in with agy acp --login"
            | "requested model is unavailable"
            | "workspace mismatch"
            | "too many active projects"
            | "project directory was replaced while tasks are running"
            | "process limit reached"
            | "project directory is not responding",
        ) => "known",
        _ => "agy request failed",
    };
    assert_eq!(old_client_message, "agy request failed");
}

#[tokio::test]
async fn socket_reports_configured_timeout_ceiling() {
    let dir = tempfile::Builder::new().prefix("agy-").tempdir().unwrap();
    let workspace = Workspace::resolve(dir.path()).unwrap();
    let socket = dir.path().join("bridge.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    let bridge = Bridge::with_limits(
        super::super::program::Program::Fixed("/unused".into()),
        false,
        false,
        super::super::limits::Limits {
            default: 600,
            max: 1800,
        },
    );
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        handle(stream, bridge, false).await;
    });
    let error = request_at(
        &socket,
        &workspace,
        Request::Send {
            session_id: "missing".into(),
            message: "hello".into(),
            model: None,
            effort: None,
            timeout_secs: Some(1801),
        },
    )
    .await
    .unwrap_err();
    assert_eq!(
        error.to_string(),
        "turn timeout exceeds ceiling of 1800 seconds"
    );
    server.await.unwrap();
}

#[tokio::test]
async fn quota_wire_returns_fixed_failure_without_child_output() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let executable = dir.path().join("fake-agy");
    fs::write(
        &executable,
        "#!/bin/sh\nprintf secret-child-output\nexit 1\n",
    )
    .unwrap();
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();
    let workspace = Workspace::resolve(dir.path()).unwrap();
    let bridge = Bridge::new(executable, false, false);
    let (mut client, server) = UnixStream::pair().unwrap();
    let task = tokio::spawn(handle(server, bridge, false));
    wire::write(
        &mut client,
        &serde_json::to_value(Frame {
            workspace: workspace.path.clone(),
            dev: workspace.dev,
            ino: workspace.ino,
            request: Request::Quota {},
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
    assert_eq!(reply, json!({"error":"failed"}));
    assert_eq!(map_reply_error(reply["error"].as_str(), "0.26.0"), "failed");
    task.await.unwrap();
}

#[tokio::test]
async fn quota_failure_is_an_mcp_tool_error() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let executable = dir.path().join("fake-agy");
    fs::write(
        &executable,
        "#!/bin/sh\nprintf secret-child-output\nexit 1\n",
    )
    .unwrap();
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();
    let workspace = Workspace::resolve(dir.path()).unwrap();
    let socket_dir = state_dir().unwrap().join("agy");
    fs::create_dir_all(&socket_dir).unwrap();
    let guard = lock_socket_dir(&socket_dir).unwrap();
    let listener = UnixListener::bind(&guard.path).unwrap();
    let service = Service::start(Bridge::new(executable, false, false), listener, guard);
    let reply = super::super::mcp::dispatch(json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"agy_get_quota","arguments":{}}}), &workspace, false).await.unwrap();
    assert_eq!(
        reply["result"],
        json!({"isError":true,"content":[{"type":"text","text":"failed"}]})
    );
    service.stop().await;
}

#[tokio::test]
async fn new_adapter_reports_the_restart_message_to_an_old_bridge_without_falling_back() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = Workspace::resolve(dir.path()).unwrap();
    let socket_dir = state_dir().unwrap().join("agy");
    fs::create_dir_all(&socket_dir).unwrap();
    let guard = lock_socket_dir(&socket_dir).unwrap();
    let listener = UnixListener::bind(&guard.path).unwrap();
    let calls = [
        ("agy_create_review_session", json!({})),
        ("agy_get_review_session", json!({"session_id":"s1"})),
        (
            "agy_send_review",
            json!({"session_id":"s1","message":"look"}),
        ),
    ];
    let server = tokio::spawn(async move {
        let mut seen = Vec::new();
        for _ in 0..3 {
            let (mut stream, _) = listener.accept().await.unwrap();
            let frame = wire::Reader::new(&mut stream)
                .next()
                .await
                .unwrap()
                .unwrap();
            seen.push(frame["request"].clone());
            wire::write(
                &mut stream,
                &json!({"error": "unsupported request; bridge 0.26.0"}),
            )
            .await
            .unwrap();
        }
        (seen, listener)
    });
    for (index, (name, arguments)) in calls.into_iter().enumerate() {
        let reply = super::super::mcp::dispatch(
            json!({"jsonrpc":"2.0","id":index,"method":"tools/call","params":{"name":name,"arguments":arguments}}),
            &workspace,
            false,
        )
        .await
        .unwrap();
        assert_eq!(
            reply["result"],
            json!({"isError":true,"content":[{"type":"text","text":version_mismatch_message("0.26.0", env!("CARGO_PKG_VERSION"))}]})
        );
    }
    let (seen, _listener) = server.await.unwrap();
    assert_eq!(
        seen,
        [
            json!({"op":"create_review"}),
            json!({"op":"resume_review","session_id":"s1"}),
            json!({"op":"send_review","session_id":"s1","message":"look","model":null,"effort":null,"timeout_secs":null,"review_policy":"read_only"}),
        ]
    );
    drop(guard);
}
