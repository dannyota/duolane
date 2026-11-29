#[path = "support/hermetic.rs"]
mod hermetic;

#[cfg(unix)]
mod unix {
    use serde_json::{Value, json};
    use std::{
        fs,
        io::{BufRead, BufReader, Write},
        os::unix::fs::PermissionsExt,
        path::Path,
        process::{Child, ChildStdin, Command, Stdio},
        sync::mpsc::{self, Receiver},
        thread,
        time::{Duration, Instant},
    };

    struct FakeProcess(std::path::PathBuf);
    impl Drop for FakeProcess {
        fn drop(&mut self) {
            if let Ok(pid) = fs::read_to_string(&self.0)
                && let Ok(pid) = pid.trim().parse::<libc::pid_t>()
            {
                unsafe {
                    libc::kill(-pid, libc::SIGKILL);
                }
            }
        }
    }

    struct Process(Child);

    impl Drop for Process {
        fn drop(&mut self) {
            if matches!(self.0.try_wait(), Ok(None)) {
                unsafe { libc::kill(self.0.id() as libc::pid_t, libc::SIGTERM) };
                let deadline = Instant::now() + Duration::from_secs(8);
                while matches!(self.0.try_wait(), Ok(None)) && Instant::now() < deadline {
                    thread::sleep(Duration::from_millis(25));
                }
                let _ = self.0.kill();
            }
            let _ = self.0.wait();
        }
    }

    struct Mcp {
        process: Process,
        input: ChildStdin,
        output: Receiver<String>,
        id: u64,
    }

    impl Mcp {
        fn request(&mut self, method: &str, params: Value) -> Value {
            self.id += 1;
            let frame = json!({"jsonrpc":"2.0","id":self.id,"method":method,"params":params});
            writeln!(self.input, "{frame}").unwrap();
            self.input.flush().unwrap();
            let line = self
                .output
                .recv_timeout(Duration::from_secs(15))
                .expect("MCP response timed out");
            let response: Value = serde_json::from_str(&line).unwrap();
            assert_eq!(response["id"], self.id);
            response["result"].clone()
        }

        fn call(&mut self, name: &str, arguments: Value) -> Value {
            self.request("tools/call", json!({"name":name,"arguments":arguments}))
        }

        fn ok(&mut self, name: &str, arguments: Value) -> Value {
            let result = self.call(name, arguments);
            assert_ne!(result["isError"], true, "MCP tool failed");
            serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap()
        }

        fn status_until(&mut self, task: &str, predicate: impl Fn(&Value) -> bool) -> Value {
            let deadline = Instant::now() + Duration::from_secs(12);
            loop {
                let status = self.ok("agy_get_status", json!({"task_id":task}));
                if predicate(&status) {
                    return status;
                }
                assert!(Instant::now() < deadline, "task status timed out");
                thread::sleep(Duration::from_millis(50));
            }
        }
    }

    fn command(root: &Path, bin: &Path) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_duolane"));
        command
            .env_clear()
            .env("HOME", root)
            .env("XDG_CONFIG_HOME", root.join("config"))
            .env("XDG_STATE_HOME", root.join("state"))
            .env("XDG_DATA_HOME", root.join("data"))
            .env("DUOLANE_CONFIG_DIR", root.join("config"))
            .env("DUOLANE_STATE_DIR", "state")
            .current_dir(root)
            .env("PATH", bin)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        command
    }

    fn sockets(dir: &Path) -> Vec<std::path::PathBuf> {
        fs::read_dir(dir)
            .ok()
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "sock"))
            .collect()
    }

    fn fake_agy(bin: &Path) {
        let fake = bin.join("agy");
        fs::write(&fake, r##"#!/bin/sh
prompt_id=
session=
while IFS= read -r line; do
    case "$line" in
        *'"method":"initialize"'*) result='{"protocolVersion":1,"agentCapabilities":{"sessionCapabilities":{"list":{},"resume":{},"close":{}}}}' ;;
        *'"method":"session/list"'*)
            case "$line" in
                *'"cursor":"second-page"'*) result='{"sessions":[{"sessionId":"created","cwd":"/"}]}' ;;
                *)
                    if [ -f second-page ]; then
                        result="{\"sessions\":[{\"sessionId\":\"other\",\"cwd\":\"$PWD\"}],\"nextCursor\":\"second-page\"}"
                    else
                        result="{\"sessions\":[{\"sessionId\":\"other\",\"cwd\":\"$PWD\"},{\"sessionId\":\"foreign\",\"cwd\":\"/\"}]}"
                    fi ;;
            esac ;;
        *'"method":"session/new"'*) result='{"sessionId":"created"}' ;;
        *'"method":"session/resume"'*)
            session=${line#*'"sessionId":"'}
            session=${session%%'"'*}
            result='{}' ;;
        *'"method":"session/close"'*) result='{}' ;;
        *'"method":"session/prompt"'*'"text":"interrupt the test"'*) exit 1 ;;
        *'"method":"session/prompt"'*)
            printf '%s\n' "$$" > fake-pid
            prompt_id=${line#*'"id":'}
            prompt_id=${prompt_id%%,*}
            printf '%s\n' "{\"jsonrpc\":\"2.0\",\"method\":\"session/update\",\"params\":{\"sessionId\":\"$session\",\"update\":{\"sessionUpdate\":\"agent_message_chunk\",\"content\":{\"type\":\"text\",\"text\":\"hello\"}}}}"
            printf '%s\n' "{\"jsonrpc\":\"2.0\",\"method\":\"session/update\",\"params\":{\"sessionId\":\"$session\",\"update\":{\"sessionUpdate\":\"tool_call\",\"toolCallId\":\"tool-1\",\"title\":\"Read\",\"status\":\"in_progress\"}}}"
            continue ;;
        *'"method":"session/cancel"'*)
            printf '%s\n' "{\"jsonrpc\":\"2.0\",\"id\":$prompt_id,\"result\":{\"stopReason\":\"cancelled\"}}"
            continue ;;
        *) exit 1 ;;
    esac
    id=${line#*'"id":'}
    id=${id%%,*}
    printf '%s\n' "{\"jsonrpc\":\"2.0\",\"id\":$id,\"result\":$result}"
done
"##).unwrap();
        fs::set_permissions(&fake, fs::Permissions::from_mode(0o700)).unwrap();
    }

    fn adapter(root: &Path, bin: &Path, project: &Path, explicit: Option<&Path>) -> Mcp {
        let mut cmd = command(root, bin);
        cmd.args(["agy", "mcp"])
            .env("CLAUDE_PROJECT_DIR", project)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped());
        if let Some(path) = explicit {
            cmd.arg("--workspace").arg(path);
        }
        let mut child = cmd.spawn().unwrap();
        let input = child.stdin.take().unwrap();
        let output = child.stdout.take().unwrap();
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(output).lines() {
                if tx.send(line.unwrap()).is_err() {
                    break;
                }
            }
        });
        Mcp {
            process: Process(child),
            input,
            output: rx,
            id: 0,
        }
    }

    #[test]
    fn standalone_bridges_route_by_workspace_and_stop_cleanly() {
        let temp = tempfile::Builder::new().prefix("agy-").tempdir().unwrap();
        let root = temp.path();
        let bin = root.join("bin");
        let a = root.join("a");
        let b = root.join("b");
        let c = root.join("c");
        for path in [&bin, &a, &b, &c] {
            fs::create_dir_all(path).unwrap();
        }
        fake_agy(&bin);
        let mut bridges: Vec<Process> = [&a, &b]
            .into_iter()
            .map(|path| {
                Process(
                    command(root, &bin)
                        .args(["agy", "serve", "--workspace"])
                        .arg(path)
                        .spawn()
                        .unwrap(),
                )
            })
            .collect();
        let dir = root.join("state/agy");
        let deadline = Instant::now() + Duration::from_secs(10);
        while sockets(&dir).len() != 2 {
            for bridge in &mut bridges {
                assert!(bridge.0.try_wait().unwrap().is_none());
            }
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(25));
        }
        for (project, explicit, expected) in
            [(&a, None, &a), (&b, None, &b), (&a, Some(b.as_path()), &b)]
        {
            let mut mcp = adapter(root, &bin, project, explicit);
            let list = mcp.ok("agy_list_sessions", json!({}));
            let rows = list["sessions"].as_array().unwrap();
            assert!(!rows.is_empty());
            assert!(rows.iter().all(
                |row| row["workspace"] == fs::canonicalize(expected).unwrap().to_str().unwrap()
            ));
        }
        let mut missing = adapter(root, &bin, &c, None);
        let result = missing.call("agy_list_sessions", json!({}));
        assert_eq!(result["isError"], true);
        assert!(
            result["content"][0]["text"]
                .as_str()
                .unwrap()
                .starts_with("no Antigravity bridge for")
        );
        let mut duplicate = Process(
            command(root, &bin)
                .args(["agy", "serve", "--workspace"])
                .arg(&a)
                .spawn()
                .unwrap(),
        );
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(status) = duplicate.0.try_wait().unwrap() {
                assert!(!status.success());
                break;
            }
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(25));
        }
        let mut active = adapter(root, &bin, &a, None);
        let pid_file = a.join("fake-pid");
        let guard = FakeProcess(pid_file.clone());
        let turn = active.ok(
            "agy_send_message",
            json!({"session_id":"other","message":"keep running"}),
        );
        assert_eq!(turn["status"], "running");
        let deadline = Instant::now() + Duration::from_secs(10);
        let pid: libc::pid_t = loop {
            if let Some(pid) = fs::read_to_string(&pid_file)
                .ok()
                .and_then(|value| value.trim().parse().ok())
            {
                break pid;
            }
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(25));
        };
        for bridge in &mut bridges {
            assert_eq!(
                unsafe { libc::kill(bridge.0.id() as libc::pid_t, libc::SIGTERM) },
                0
            );
        }
        thread::sleep(Duration::from_millis(100));
        assert_eq!(
            unsafe { libc::kill(bridges[0].0.id() as libc::pid_t, libc::SIGTERM) },
            0
        );
        for bridge in &mut bridges {
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                if let Some(status) = bridge.0.try_wait().unwrap() {
                    assert!(status.success());
                    break;
                }
                assert!(Instant::now() < deadline);
                thread::sleep(Duration::from_millis(25));
            }
        }
        assert!(sockets(&dir).is_empty());
        assert_ne!(unsafe { libc::kill(pid, 0) }, 0);
        fs::remove_file(&pid_file).unwrap();
        drop(guard);
    }

    #[test]
    fn mcp_scopes_sessions_and_isolates_concurrent_tasks() {
        let temp = tempfile::Builder::new().prefix("agy-").tempdir().unwrap();
        let root = temp.path();
        let workspace = root.join("workspace");
        let bin = root.join("bin");
        fs::create_dir_all(&workspace).unwrap();
        fs::create_dir_all(&bin).unwrap();
        fake_agy(&bin);
        let mut server = Process(
            command(root, &bin)
                .args(["agy", "serve", "--workspace"])
                .arg(&workspace)
                .spawn()
                .unwrap(),
        );
        let socket_dir = root.join("state/agy");
        let deadline = Instant::now() + Duration::from_secs(10);
        while sockets(&socket_dir).is_empty() {
            assert!(
                server.0.try_wait().unwrap().is_none(),
                "service exited during startup"
            );
            assert!(Instant::now() < deadline, "service startup timed out");
            thread::sleep(Duration::from_millis(25));
        }
        let mut child = command(root, &bin)
            .args(["agy", "mcp"])
            .env("CLAUDE_PROJECT_DIR", &workspace)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let input = child.stdin.take().unwrap();
        let output = child.stdout.take().unwrap();
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(output).lines() {
                if tx.send(line.unwrap()).is_err() {
                    break;
                }
            }
        });
        let mut mcp = Mcp {
            process: Process(child),
            input,
            output: rx,
            id: 0,
        };
        let initialized = mcp.request(
            "initialize",
            json!({"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"test","version":"1"}}),
        );
        assert_eq!(initialized["protocolVersion"], "2025-06-18");
        writeln!(
            mcp.input,
            r#"{{"jsonrpc":"2.0","method":"notifications/initialized"}}"#
        )
        .unwrap();
        let list = mcp.ok("agy_list_sessions", json!({}));
        let sessions = list["sessions"].as_array().unwrap();
        assert!(sessions.iter().any(|s| s["session_id"] == "other"));
        assert!(!sessions.iter().any(|s| s["session_id"] == "foreign"));
        let created = mcp.ok("agy_create_session", json!({}));
        let session = created["session_id"].as_str().unwrap();
        assert_eq!(session, "created");
        fs::write(workspace.join("second-page"), b"").unwrap();
        let list = mcp.ok("agy_list_sessions", json!({}));
        assert_eq!(list["next_cursor"], "second-page");
        assert!(
            list["sessions"]
                .as_array()
                .unwrap()
                .iter()
                .all(|row| row["session_id"] != session)
        );
        fs::remove_file(workspace.join("second-page")).unwrap();
        let first = mcp.ok(
            "agy_send_message",
            json!({"session_id":session,"message":"first"}),
        );
        assert_eq!(first["status"], "running");
        let first_id = first["task_id"].as_str().unwrap();
        let status = mcp.status_until(first_id, |s| {
            s["events"].as_array().is_some_and(|e| e.len() >= 2)
        });
        assert_eq!(status["status"], "running");
        let events = status["events"].as_array().unwrap();
        assert!(
            events
                .iter()
                .any(|e| e["kind"] == "agent_message_chunk" && e["text"] == "hello")
        );
        assert!(
            events
                .iter()
                .any(|e| e["kind"] == "tool_call" && e["status"] == "in_progress")
        );
        let busy = mcp.call(
            "agy_send_message",
            json!({"session_id":session,"message":"again"}),
        );
        assert_eq!(busy["isError"], true);
        assert_eq!(busy["content"][0]["text"], "session is busy");
        let second = mcp.ok(
            "agy_send_message",
            json!({"session_id":"other","message":"second"}),
        );
        let second_id = second["task_id"].as_str().unwrap();
        assert_ne!(first_id, second_id);
        mcp.status_until(second_id, |s| {
            s["events"].as_array().is_some_and(|e| e.len() >= 2)
        });
        mcp.ok("agy_cancel", json!({"task_id":first_id}));
        mcp.status_until(first_id, |s| s["status"] == "cancelled");
        assert_eq!(
            mcp.ok("agy_get_status", json!({"task_id":second_id}))["status"],
            "running"
        );
        mcp.ok("agy_cancel", json!({"task_id":second_id}));
        mcp.status_until(second_id, |s| s["status"] == "cancelled");
        let interrupted = mcp.ok(
            "agy_send_message",
            json!({"session_id":session,"message":"interrupt the test"}),
        );
        let interrupted_id = interrupted["task_id"].as_str().unwrap();
        assert!(
            mcp.status_until(interrupted_id, |s| s["status"] == "failed")["events"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        let resumed = mcp.ok(
            "agy_send_message",
            json!({"session_id":session,"message":"resume the test"}),
        );
        let resumed_id = resumed["task_id"].as_str().unwrap();
        assert_ne!(interrupted_id, resumed_id);
        mcp.status_until(resumed_id, |s| s["events"].as_array().unwrap().len() >= 2);
        mcp.ok("agy_cancel", json!({"task_id":resumed_id}));
        mcp.status_until(resumed_id, |s| s["status"] == "cancelled");
        drop(mcp.input);
        let deadline = Instant::now() + Duration::from_secs(10);
        while mcp.process.0.try_wait().unwrap().is_none() {
            assert!(Instant::now() < deadline, "MCP shutdown timed out");
            thread::sleep(Duration::from_millis(25));
        }
        assert_eq!(
            unsafe { libc::kill(server.0.id() as libc::pid_t, libc::SIGTERM) },
            0
        );
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(status) = server.0.try_wait().unwrap() {
                assert!(status.success(), "service shutdown failed");
                break;
            }
            assert!(Instant::now() < deadline, "service shutdown timed out");
            thread::sleep(Duration::from_millis(25));
        }
    }
}
