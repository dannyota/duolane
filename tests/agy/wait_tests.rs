use super::*;

#[test]
fn mcp_long_polls_leave_capacity_for_cancel() {
    let temp = tempfile::Builder::new().prefix("agy-").tempdir().unwrap();
    let root = temp.path();
    let bin = root.join("bin");
    let project = root.join("project");
    fs::create_dir_all(&bin).unwrap();
    fs::create_dir_all(&project).unwrap();
    fake_agy(&bin);
    let _fake = FakeProcess(project.join("fake-pid"));
    let mut bridge = start_bridge(root, &bin, false);
    let mut mcp = adapter(root, &bin, &project, None);
    let task = mcp.ok(
        "agy_send_message",
        json!({"session_id":"other","message":"first"}),
    );
    let id = task["task_id"].as_str().unwrap();
    let status = mcp.status_until(id, |s| s["events"].as_array().is_some_and(|e| e.len() >= 2));
    let cursor = status["next_cursor"].as_u64().unwrap();
    for n in 0..9 {
        let frame = json!({"jsonrpc":"2.0","id":100+n,"method":"tools/call","params":{"name":"agy_get_status","arguments":{"task_id":id,"cursor":cursor,"wait_secs":10}}});
        writeln!(mcp.input, "{frame}").unwrap();
    }
    mcp.input.flush().unwrap();
    let line = mcp
        .output
        .recv_timeout(Duration::from_secs(4))
        .expect("ninth long poll did not return");
    let reply: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(reply["id"], 108);
    assert!(reply.get("error").is_none());
    for n in 9..16 {
        let frame = json!({"jsonrpc":"2.0","id":100+n,"method":"tools/call","params":{"name":"agy_get_status","arguments":{"task_id":id,"cursor":cursor,"wait_secs":10}}});
        writeln!(mcp.input, "{frame}").unwrap();
    }
    let cancel = json!({"jsonrpc":"2.0","id":200,"method":"tools/call","params":{"name":"agy_cancel","arguments":{"task_id":id}}});
    writeln!(mcp.input, "{cancel}").unwrap();
    mcp.input.flush().unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let line = mcp
            .output
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .expect("cancel timed out");
        let reply: Value = serde_json::from_str(&line).unwrap();
        if reply["id"] == 200 {
            assert_ne!(reply["result"]["isError"], true);
            break;
        }
    }
    signal(&bridge);
    assert!(wait_exit(&mut bridge).success());
    fs::remove_file(project.join("fake-pid")).unwrap();
}

#[test]
fn reserved_status_is_immediate_and_disconnected_waiter_frees_slot() {
    use std::os::unix::{fs::MetadataExt, net::UnixStream};
    let temp = tempfile::Builder::new().prefix("agy-").tempdir().unwrap();
    let root = temp.path();
    let bin = root.join("bin");
    let project = root.join("project");
    fs::create_dir_all(&bin).unwrap();
    fs::create_dir_all(&project).unwrap();
    fake_agy(&bin);
    let _fake = FakeProcess(project.join("fake-pid"));
    let mut bridge = start_bridge(root, &bin, false);
    let mut mcp = adapter(root, &bin, &project, None);
    let task = mcp.ok(
        "agy_send_message",
        json!({"session_id":"other","message":"first"}),
    );
    let id = task["task_id"].as_str().unwrap();
    let status = mcp.status_until(id, |s| s["events"].as_array().is_some_and(|e| e.len() >= 2));
    let cursor = status["next_cursor"].as_u64().unwrap();
    let workspace = fs::canonicalize(&project).unwrap();
    let metadata = fs::metadata(&workspace).unwrap();
    let socket = root.join("s/agy/bridge.sock");
    let frame = |request: Value| json!({"workspace":workspace,"dev":metadata.dev(),"ino":metadata.ino(),"request":request});
    let status_request = frame(json!({"op":"status","task_id":id,"cursor":cursor,"wait_secs":20}));
    let mut waiters = Vec::new();
    for _ in 0..256 {
        let mut stream = UnixStream::connect(&socket).unwrap();
        writeln!(stream, "{status_request}").unwrap();
        waiters.push(stream);
    }
    thread::sleep(Duration::from_millis(500));
    let mut reserved = UnixStream::connect(&socket).unwrap();
    reserved
        .set_read_timeout(Some(Duration::from_secs(4)))
        .unwrap();
    writeln!(reserved, "{status_request}").unwrap();
    let mut line = String::new();
    BufReader::new(&mut reserved)
        .read_line(&mut line)
        .expect("reserved status must not wait");
    let response: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(response["result"]["status"], "running");
    drop(reserved);
    drop(waiters.pop());
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let mut stream = UnixStream::connect(&socket).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(4)))
            .unwrap();
        writeln!(stream, "{}", frame(json!({"op":"list","cursor":null}))).unwrap();
        let mut line = String::new();
        BufReader::new(&mut stream).read_line(&mut line).unwrap();
        let response: Value = serde_json::from_str(&line).unwrap();
        if response.get("result").is_some() {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "disconnected waiter retained its slot"
        );
        thread::sleep(Duration::from_millis(50));
    }
    drop(waiters);
    signal(&bridge);
    assert!(wait_exit(&mut bridge).success());
    fs::remove_file(project.join("fake-pid")).unwrap();
}

#[test]
fn status_waits_for_event_or_deadline() {
    let temp = tempfile::Builder::new().prefix("agy-").tempdir().unwrap();
    let root = temp.path();
    let bin = root.join("bin");
    let project = root.join("project");
    fs::create_dir_all(&bin).unwrap();
    fs::create_dir_all(&project).unwrap();
    fake_agy(&bin);
    let _fake = FakeProcess(project.join("fake-pid"));
    let mut bridge = start_bridge(root, &bin, false);
    let mut mcp = adapter(root, &bin, &project, None);
    let task = mcp.ok(
        "agy_send_message",
        json!({"session_id":"other","message":"wait for update"}),
    );
    let id = task["task_id"].as_str().unwrap();
    let status = mcp.status_until(id, |s| s["events"].as_array().is_some_and(|e| e.len() >= 2));
    let cursor = status["next_cursor"].as_u64().unwrap();
    let start = Instant::now();
    let empty = mcp.ok(
        "agy_get_status",
        json!({"task_id":id,"cursor":cursor,"wait_secs":1}),
    );
    assert!(empty["events"].as_array().unwrap().is_empty());
    assert!(start.elapsed() >= Duration::from_millis(800));
    assert!(start.elapsed() < Duration::from_secs(3));
    let release = project.join("release-update");
    let writer = thread::spawn(move || {
        thread::sleep(Duration::from_millis(200));
        fs::write(release, "go").unwrap();
    });
    let start = Instant::now();
    let update = mcp.ok(
        "agy_get_status",
        json!({"task_id":id,"cursor":cursor,"wait_secs":5}),
    );
    writer.join().unwrap();
    assert!(start.elapsed() < Duration::from_secs(3));
    assert_eq!(update["events"][0]["text"], "later");
    fs::remove_file(project.join("fake-pid")).unwrap();
    fs::remove_file(project.join("release-update")).unwrap();
    let next = update["next_cursor"].as_u64().unwrap();
    let waiting_id = id.to_owned();
    let mut waiting = adapter(root, &bin, &project, None);
    let (ready, received) = mpsc::channel();
    let waiter = thread::spawn(move || {
        ready.send(()).unwrap();
        waiting.ok(
            "agy_get_status",
            json!({"task_id":waiting_id,"cursor":next,"wait_secs":10}),
        )
    });
    received.recv().unwrap();
    thread::sleep(Duration::from_millis(200));
    mcp.ok("agy_cancel", json!({"task_id":id}));
    let finished = waiter.join().unwrap();
    let second = mcp.ok(
        "agy_send_message",
        json!({"session_id":"other","message":"wait for update"}),
    );
    assert_eq!(finished["status"], "cancelled");
    assert_eq!(finished["result"], "hellolater");
    assert_eq!(finished["result_truncated"], false);
    let second_id = second["task_id"].as_str().unwrap().to_owned();
    let status = mcp.status_until(&second_id, |s| {
        s["events"].as_array().is_some_and(|e| e.len() >= 2)
    });
    let cursor = status["next_cursor"].as_u64().unwrap();
    let mut waiting = adapter(root, &bin, &project, None);
    let (ready, received) = mpsc::channel();
    let waiter = thread::spawn(move || {
        ready.send(()).unwrap();
        waiting.ok(
            "agy_get_status",
            json!({"task_id":second_id,"cursor":cursor,"wait_secs":60}),
        )
    });
    received.recv().unwrap();
    thread::sleep(Duration::from_millis(200));
    signal(&bridge);
    assert!(waiter.join().unwrap().get("status").is_some());
    assert!(wait_exit(&mut bridge).success());
    fs::remove_file(project.join("fake-pid")).unwrap();
}

#[test]
fn cli_wait_validates_args_workspace_exit_codes_and_sigint() {
    use std::os::unix::net::UnixListener;
    use std::os::unix::process::ExitStatusExt;
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    let temp = tempfile::Builder::new().prefix("agy-").tempdir().unwrap();
    let root = temp.path();
    let bin = root.join("bin");
    let project = root.join("project");
    let agy_state = root.join("s/agy");
    fs::create_dir_all(&bin).unwrap();
    fs::create_dir_all(&project).unwrap();
    fs::create_dir_all(&agy_state).unwrap();
    fs::set_permissions(&agy_state, fs::Permissions::from_mode(0o700)).unwrap();

    for bad_timeout in ["0", "86401"] {
        let output = command(root, &bin)
            .args(["agy", "wait", "t1", "--timeout-secs", bad_timeout])
            .current_dir(&project)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
        assert!(!output.stderr.is_empty());
    }

    let missing_workspace = root.join("does-not-exist");
    let output = command(root, &bin)
        .args([
            "agy",
            "wait",
            "--workspace",
            missing_workspace.to_str().unwrap(),
            "t1",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert!(!output.stderr.is_empty());

    let socket = agy_state.join("bridge.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    let cancel_seen = Arc::new(AtomicBool::new(false));
    let eof_seen = Arc::new(AtomicBool::new(false));
    let server_cancel = cancel_seen.clone();
    let server_eof = eof_seen.clone();
    let (waiting_tx, waiting_rx) = mpsc::channel();
    let (stop_tx, stop_rx) = mpsc::channel();
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut line = String::new();
        BufReader::new(&mut stream).read_line(&mut line).unwrap();
        writeln!(
            stream,
            "{}",
            json!({"result":{"task_id":"t1","status":"cancelled","events":[{"text":"x"}],"next_cursor":2,"truncated":true,"stop_reason":"cancelled","result":"partial","result_truncated":false}})
        )
        .unwrap();
        drop(stream);

        let (mut first, _) = listener.accept().unwrap();
        let mut line = String::new();
        BufReader::new(&mut first).read_line(&mut line).unwrap();
        writeln!(
            first,
            "{}",
            json!({"result":{"task_id":"t2","status":"running","events":[],"next_cursor":5,"truncated":false}})
        )
        .unwrap();
        drop(first);

        let (mut second, _) = listener.accept().unwrap();
        let mut line = String::new();
        BufReader::new(&mut second).read_line(&mut line).unwrap();
        let req: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(req["request"]["op"], "status");
        assert_eq!(req["request"]["cursor"], 5);
        waiting_tx.send(()).unwrap();
        let mut buf = [0u8; 1];
        if matches!(second.read(&mut buf), Ok(0) | Err(_)) {
            server_eof.store(true, Ordering::Release);
        }
        listener.set_nonblocking(true).unwrap();
        while stop_rx.try_recv().is_err() {
            match listener.accept() {
                Ok((mut extra, _)) => {
                    let _ = extra.set_read_timeout(Some(Duration::from_millis(200)));
                    let mut line = String::new();
                    if BufReader::new(&mut extra).read_line(&mut line).is_ok()
                        && let Ok(frame) = serde_json::from_str::<Value>(&line)
                        && frame["request"]["op"] == "cancel"
                    {
                        server_cancel.store(true, Ordering::Release);
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(10));
                }
                Err(_) => break,
            }
        }
    });

    let output = command(root, &bin)
        .args(["agy", "wait", "--workspace", project.to_str().unwrap(), "t1"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stderr.is_empty());
    let parsed: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(parsed["status"], "cancelled");
    assert_eq!(parsed["result"], "partial");
    assert!(parsed.get("events").is_none());
    assert!(parsed.get("next_cursor").is_none());
    assert!(parsed.get("truncated").is_none());

    let child = command(root, &bin)
        .args(["agy", "wait", "--workspace", project.to_str().unwrap(), "t2"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    waiting_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("wait did not issue long poll");
    assert_eq!(
        unsafe { libc::kill(child.id() as libc::pid_t, libc::SIGINT) },
        0
    );
    let output = child.wait_with_output().unwrap();
    let _ = stop_tx.send(());
    server.join().unwrap();
    assert_eq!(output.status.signal(), Some(libc::SIGINT));
    assert!(output.stdout.is_empty());
    assert!(output.stderr.is_empty());
    assert!(eof_seen.load(Ordering::Acquire));
    assert!(!cancel_seen.load(Ordering::Acquire));
}

#[test]
fn cli_wait_completes_against_real_local_service() {
    let temp = tempfile::Builder::new().prefix("agy-").tempdir().unwrap();
    let root = temp.path();
    let bin = root.join("bin");
    let project = root.join("project");
    fs::create_dir_all(&bin).unwrap();
    fs::create_dir_all(&project).unwrap();
    fake_agy(&bin);
    let _fake = FakeProcess(project.join("fake-pid"));
    let mut bridge = start_bridge(root, &bin, false);
    let mut mcp = adapter(root, &bin, &project, None);
    let task = mcp.ok(
        "agy_send_message",
        json!({"session_id":"other","message":"complete on trigger"}),
    );
    let id = task["task_id"].as_str().unwrap();
    mcp.status_until(id, |s| s["events"].as_array().is_some_and(|e| e.len() >= 2));

    let waiter = command(root, &bin)
        .args(["agy", "wait", "--workspace", project.to_str().unwrap(), id])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    fs::write(project.join("release-complete"), "go").unwrap();
    let output = waiter.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(0));
    assert!(output.stderr.is_empty());
    let parsed: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(parsed["status"], "completed");
    assert_eq!(parsed["stop_reason"], "end_turn");
    assert_eq!(parsed["result"], "hellodone");
    assert_eq!(parsed["result_truncated"], false);
    assert!(parsed.get("events").is_none());
    assert!(parsed.get("next_cursor").is_none());
    assert!(parsed.get("truncated").is_none());

    signal(&bridge);
    assert!(wait_exit(&mut bridge).success());
    let _ = fs::remove_file(project.join("fake-pid"));
}
