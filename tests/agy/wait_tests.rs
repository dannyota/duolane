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
