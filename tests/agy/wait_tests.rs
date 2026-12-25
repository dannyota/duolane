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
        let frame = json!({"jsonrpc":"2.0","id":100+n,"method":"tools/call","params":{"name":"agy_get_status","arguments":{"task_id":id,"cursor":cursor,"wait_secs":20}}});
        writeln!(mcp.input, "{frame}").unwrap();
    }
    mcp.input.flush().unwrap();
    let line = mcp
        .output
        .recv_timeout(crate::wall_time::TEST_WATCHDOG)
        .expect("ninth long poll did not return");
    let reply: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(reply["id"], 108);
    assert!(reply.get("error").is_none());
    for n in 9..16 {
        let frame = json!({"jsonrpc":"2.0","id":100+n,"method":"tools/call","params":{"name":"agy_get_status","arguments":{"task_id":id,"cursor":cursor,"wait_secs":20}}});
        writeln!(mcp.input, "{frame}").unwrap();
    }
    let started = Instant::now();
    let cancel = json!({"jsonrpc":"2.0","id":200,"method":"tools/call","params":{"name":"agy_cancel","arguments":{"task_id":id}}});
    writeln!(mcp.input, "{cancel}").unwrap();
    mcp.input.flush().unwrap();
    let deadline = Instant::now() + crate::wall_time::TEST_WATCHDOG;
    loop {
        let line = mcp
            .output
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .expect("cancel timed out");
        let reply: Value = serde_json::from_str(&line).unwrap();
        if reply["id"] == 200 {
            assert_ne!(reply["result"]["isError"], true);
            assert!(started.elapsed() < Duration::from_secs(20));
            break;
        }
    }
    signal(&bridge);
    assert!(wait_exit(&mut bridge).success());
    fs::remove_file(project.join("fake-pid")).unwrap();
}

#[test]
fn reserved_status_is_immediate_and_disconnected_waiter_frees_slot() {
    use std::os::unix::fs::MetadataExt;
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
    let status_request = frame(json!({"op":"status","task_id":id,"cursor":cursor,"wait_secs":60}));
    let load_probe = frame(json!({"op":"load","session_id":""}));
    let waiters_started = Instant::now();
    let mut waiters = Vec::new();
    for _ in 0..256 {
        let mut stream = connect_socket(&socket);
        writeln!(stream, "{status_request}").unwrap();
        waiters.push(stream);
    }
    let fill_deadline = Instant::now() + crate::wall_time::TEST_WATCHDOG;
    loop {
        let mut probe = connect_socket(&socket);
        probe
            .set_read_timeout(Some(crate::wall_time::TEST_WATCHDOG))
            .unwrap();
        writeln!(probe, "{load_probe}").unwrap();
        let mut line = String::new();
        BufReader::new(&mut probe).read_line(&mut line).unwrap();
        let response: Value = serde_json::from_str(&line).unwrap();
        if response.get("error").and_then(Value::as_str) == Some("bridge is busy") {
            break;
        }
        assert!(
            Instant::now() < fill_deadline,
            "waiters did not fill bridge slots"
        );
        thread::sleep(Duration::from_millis(20));
    }
    let mut reserved = connect_socket(&socket);
    reserved
        .set_read_timeout(Some(crate::wall_time::TEST_WATCHDOG))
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
    let deadline =
        (Instant::now() + Duration::from_secs(30)).min(waiters_started + Duration::from_secs(50));
    loop {
        let mut stream = connect_socket(&socket);
        stream
            .set_read_timeout(Some(crate::wall_time::TEST_WATCHDOG))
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
    assert!(waiters_started.elapsed() < Duration::from_secs(50));
    let mut refill = connect_socket(&socket);
    let refill_deadline =
        (Instant::now() + Duration::from_secs(10)).min(waiters_started + Duration::from_secs(55));
    loop {
        let mut probe = connect_socket(&socket);
        probe
            .set_read_timeout(Some(crate::wall_time::TEST_WATCHDOG))
            .unwrap();
        writeln!(probe, "{load_probe}").unwrap();
        let mut line = String::new();
        BufReader::new(&mut probe).read_line(&mut line).unwrap();
        let response: Value = serde_json::from_str(&line).unwrap();
        if response.get("error").and_then(Value::as_str) == Some("bridge is busy") {
            break;
        }
        assert!(
            Instant::now() < refill_deadline,
            "remaining waiters did not keep their bridge slots"
        );
        drop(refill);
        thread::sleep(Duration::from_millis(20));
        refill = connect_socket(&socket);
    }
    drop(refill);
    drop(waiters);
    signal(&bridge);
    assert!(wait_exit(&mut bridge).success());
    fs::remove_file(project.join("fake-pid")).unwrap();
}

fn connect_socket(socket: &Path) -> std::os::unix::net::UnixStream {
    let deadline = Instant::now() + crate::wall_time::TEST_WATCHDOG;
    loop {
        match std::os::unix::net::UnixStream::connect(socket) {
            Ok(stream) => return stream,
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::ConnectionRefused | std::io::ErrorKind::WouldBlock
                ) && Instant::now() < deadline =>
            {
                thread::sleep(Duration::from_millis(5));
            }
            Err(error) => panic!("failed to connect to bridge socket: {error}"),
        }
    }
}

fn wait_for_bridge_idle(socket: &Path, probe_frame: &Value) {
    let deadline = Instant::now() + crate::wall_time::TEST_WATCHDOG;
    loop {
        let mut probe = connect_socket(socket);
        probe
            .set_read_timeout(Some(crate::wall_time::TEST_WATCHDOG))
            .unwrap();
        writeln!(probe, "{probe_frame}").unwrap();
        let mut line = String::new();
        BufReader::new(&mut probe).read_line(&mut line).unwrap();
        let response: Value = serde_json::from_str(&line).unwrap();
        if response.get("error").and_then(Value::as_str) != Some("bridge is busy") {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "filler connections did not release bridge slots"
        );
        thread::sleep(Duration::from_millis(10));
    }
}

fn wait_for_mcp_status_waiter(
    waiting: &mut Mcp,
    socket: &Path,
    probe_frame: &Value,
    mut next_id: u64,
    args: Value,
) -> u64 {
    let deadline = Instant::now() + crate::wall_time::TEST_WATCHDOG;
    loop {
        let wait_id = next_id;
        next_id += 1;
        writeln!(
            waiting.input,
            "{}",
            json!({"jsonrpc":"2.0","id":wait_id,"method":"tools/call","params":{"name":"agy_get_status","arguments":args}})
        )
        .unwrap();
        waiting.input.flush().unwrap();
        let ping_id = next_id;
        next_id += 1;
        writeln!(
            waiting.input,
            "{}",
            json!({"jsonrpc":"2.0","id":ping_id,"method":"ping"})
        )
        .unwrap();
        waiting.input.flush().unwrap();
        let line = waiting
            .output
            .recv_timeout(crate::wall_time::TEST_WATCHDOG)
            .expect("ping timed out");
        let reply: Value = serde_json::from_str(&line).unwrap();
        assert_ne!(reply["id"], wait_id, "status wait returned before trigger");
        assert_eq!(
            reply["id"], ping_id,
            "unexpected MCP reply id while syncing waiter"
        );
        let mut fillers = Vec::with_capacity(255);
        for _ in 0..255 {
            fillers.push(connect_socket(socket));
        }
        let mut occupied = false;
        let mut collided = false;
        while Instant::now() < deadline {
            if let Ok(line) = waiting.output.try_recv() {
                let reply: Value = serde_json::from_str(&line).unwrap();
                assert_eq!(
                    reply["id"], wait_id,
                    "unexpected MCP reply id while waiting for bridge slot"
                );
                assert_ne!(reply["result"]["isError"], true, "status wait failed");
                let body: Value =
                    serde_json::from_str(reply["result"]["content"][0]["text"].as_str().unwrap())
                        .unwrap();
                assert_eq!(body["status"], "running");
                assert!(body["events"].as_array().unwrap().is_empty());
                collided = true;
                break;
            }
            let mut probe = connect_socket(socket);
            probe
                .set_read_timeout(Some(crate::wall_time::TEST_WATCHDOG))
                .unwrap();
            writeln!(probe, "{probe_frame}").unwrap();
            let mut line = String::new();
            BufReader::new(&mut probe).read_line(&mut line).unwrap();
            let response: Value = serde_json::from_str(&line).unwrap();
            if response.get("error").and_then(Value::as_str) == Some("bridge is busy") {
                occupied = true;
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }
        drop(fillers);
        wait_for_bridge_idle(socket, probe_frame);
        if occupied {
            return wait_id;
        }
        assert!(collided, "status waiter did not occupy bridge slot");
        assert!(
            Instant::now() < deadline,
            "status waiter did not occupy bridge slot before deadline"
        );
    }
}

#[test]
fn status_waits_for_event_or_deadline() {
    use std::os::unix::fs::MetadataExt;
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
    let workspace = fs::canonicalize(&project).unwrap();
    let metadata = fs::metadata(&workspace).unwrap();
    let socket = root.join("s/agy/bridge.sock");
    let probe_frame = json!({
        "workspace": workspace,
        "dev": metadata.dev(),
        "ino": metadata.ino(),
        "request": {"op":"load","session_id":""},
    });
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
    assert!(start.elapsed() < Duration::from_secs(10));
    let mut waiting = adapter(root, &bin, &project, None);
    let _ = waiting.ok("agy_get_status", json!({"task_id":id,"cursor":cursor}));
    let event_start = Instant::now();
    let event_wait_id = wait_for_mcp_status_waiter(
        &mut waiting,
        &socket,
        &probe_frame,
        400,
        json!({"task_id":id,"cursor":cursor,"wait_secs":30}),
    );
    let released_at = Instant::now();
    fs::write(project.join("release-update"), "go").unwrap();
    let update_line = waiting
        .output
        .recv_timeout(Duration::from_secs(30))
        .expect("event wait timed out");
    let woke_at = Instant::now();
    assert!(event_start.elapsed() < Duration::from_secs(20));
    assert!(woke_at.saturating_duration_since(released_at) < Duration::from_secs(10));
    let update_reply: Value = serde_json::from_str(&update_line).unwrap();
    assert_eq!(update_reply["id"], event_wait_id);
    assert_ne!(update_reply["result"]["isError"], true);
    let update: Value = serde_json::from_str(
        update_reply["result"]["content"][0]["text"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(update["events"][0]["text"], "later");
    fs::remove_file(project.join("fake-pid")).unwrap();
    fs::remove_file(project.join("release-update")).unwrap();
    let next = update["next_cursor"].as_u64().unwrap();
    let cancel_wait_id = wait_for_mcp_status_waiter(
        &mut waiting,
        &socket,
        &probe_frame,
        500,
        json!({"task_id":id,"cursor":next,"wait_secs":60}),
    );
    let cancel_start = Instant::now();
    mcp.ok("agy_cancel", json!({"task_id":id}));
    let wait_line = waiting
        .output
        .recv_timeout(Duration::from_secs(30))
        .expect("cancel wait timed out");
    assert!(cancel_start.elapsed() < Duration::from_secs(15));
    let wait_reply: Value = serde_json::from_str(&wait_line).unwrap();
    assert_eq!(wait_reply["id"], cancel_wait_id);
    assert_ne!(wait_reply["result"]["isError"], true);
    let finished: Value =
        serde_json::from_str(wait_reply["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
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
    let stop_wait_id = wait_for_mcp_status_waiter(
        &mut waiting,
        &socket,
        &probe_frame,
        600,
        json!({"task_id":second_id,"cursor":cursor,"wait_secs":60}),
    );
    let stop_start = Instant::now();
    signal(&bridge);
    let stop_line = waiting
        .output
        .recv_timeout(Duration::from_secs(30))
        .expect("shutdown wait timed out");
    assert!(stop_start.elapsed() < Duration::from_secs(15));
    let stop_reply: Value = serde_json::from_str(&stop_line).unwrap();
    assert_eq!(stop_reply["id"], stop_wait_id);
    assert_ne!(stop_reply["result"]["isError"], true);
    let body: Value =
        serde_json::from_str(stop_reply["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert!(body.get("status").is_some());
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
            .args([
                "agy",
                "wait",
                "11111111-1111-4111-8111-111111111111",
                "--timeout-secs",
                bad_timeout,
            ])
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
            "11111111-1111-4111-8111-111111111111",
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
            json!({"result":{"task_id":"11111111-1111-4111-8111-111111111111","status":"cancelled","events":[{"text":"x"}],"next_cursor":2,"truncated":true,"stop_reason":"cancelled","result":"partial","result_truncated":false}})
        )
        .unwrap();
        drop(stream);

        let (mut first, _) = listener.accept().unwrap();
        let mut line = String::new();
        BufReader::new(&mut first).read_line(&mut line).unwrap();
        writeln!(
            first,
            "{}",
            json!({"result":{"task_id":"22222222-2222-4222-8222-222222222222","status":"running","events":[],"next_cursor":5,"truncated":false}})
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
        .args([
            "agy",
            "wait",
            "--workspace",
            project.to_str().unwrap(),
            "11111111-1111-4111-8111-111111111111",
        ])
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
        .args([
            "agy",
            "wait",
            "--workspace",
            project.to_str().unwrap(),
            "22222222-2222-4222-8222-222222222222",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    waiting_rx
        .recv_timeout(crate::wall_time::TEST_WATCHDOG)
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
