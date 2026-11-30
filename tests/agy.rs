#[path = "support/hermetic.rs"]
mod hermetic;

#[cfg(unix)]
mod unix {
    use serde_json::{Value, json};
    use std::{
        fs,
        io::{BufRead, BufReader, Read, Write},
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
        _process: Process,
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
            .env("DUOLANE_STATE_DIR", root.join("s"))
            .current_dir(root)
            .env("PATH", bin)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        command
    }

    fn fake_agy(bin: &Path) {
        let fake = bin.join("agy");
        fs::write(&fake, r##"#!/bin/sh
printf '%s\n' "$*" >> "$HOME/args"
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
            result='{"configOptions":[{"id":"model","category":"model","currentValue":"model-one","options":[{"value":"model-one"},{"value":"model-two"}]}]}' ;;
        *'"method":"session/close"'*) result='{}' ;;
        *'"method":"session/prompt"'*'"text":"interrupt the test"'*) exit 1 ;;
        *'"method":"session/prompt"'*)
            printf '%s\n' "$$" > fake-pid
            prompt_id=${line#*'"id":'}
            prompt_id=${prompt_id%%,*}
            case "$line" in
                *'"text":"request permission"'*)
                    printf '%s\n' '{"jsonrpc":"2.0","id":42,"method":"session/request_permission","params":{"sessionId":"'"$session"'","toolCall":{"toolCallId":"c","rawInput":{}},"options":[{"kind":"allow_once","optionId":"yes"},{"kind":"reject_once","optionId":"no"}]}}'
                    IFS= read -r answer
                    printf '%s\n' "$answer" > "$HOME/answer" ;;
            esac
            case "$line" in
                *'"text":"wait for update"'*)
                    (while [ ! -f release-update ]; do /bin/sleep 0.05; done
                    printf '%s\n' "{\"jsonrpc\":\"2.0\",\"method\":\"session/update\",\"params\":{\"sessionId\":\"$session\",\"update\":{\"sessionUpdate\":\"agent_message_chunk\",\"content\":{\"type\":\"text\",\"text\":\"later\"}}}}") & ;;
            esac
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
            .current_dir(project)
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
            _process: Process(child),
            input,
            output: rx,
            id: 0,
        }
    }

    fn start_bridge(root: &Path, bin: &Path, review: bool) -> Process {
        let mut cmd = command(root, bin);
        cmd.args(["agy", "serve"]);
        if review {
            cmd.arg("--review");
        }
        let mut bridge = Process(cmd.spawn().unwrap());
        let socket = root.join("s/agy/bridge.sock");
        let deadline = Instant::now() + Duration::from_secs(10);
        while !socket.exists() {
            assert!(
                bridge.0.try_wait().unwrap().is_none(),
                "bridge exited during startup"
            );
            assert!(Instant::now() < deadline, "bridge startup timed out");
            thread::sleep(Duration::from_millis(25));
        }
        bridge
    }

    fn wait_exit(process: &mut Process) -> std::process::ExitStatus {
        let deadline = Instant::now() + Duration::from_secs(12);
        loop {
            if let Some(status) = process.0.try_wait().unwrap() {
                return status;
            }
            assert!(Instant::now() < deadline, "process exit timed out");
            thread::sleep(Duration::from_millis(25));
        }
    }

    fn signal(process: &Process) {
        assert_eq!(
            unsafe { libc::kill(process.0.id() as libc::pid_t, libc::SIGTERM) },
            0
        );
    }

    fn wait_file(path: &Path) -> String {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Ok(value) = fs::read_to_string(path)
                && !value.is_empty()
            {
                return value;
            }
            assert!(Instant::now() < deadline, "file wait timed out");
            thread::sleep(Duration::from_millis(25));
        }
    }

    #[test]
    fn shared_bridge_isolates_projects_and_reaps_children() {
        let temp = tempfile::Builder::new().prefix("agy-").tempdir().unwrap();
        let root = temp.path();
        let bin = root.join("bin");
        let a = root.join("a");
        let b = root.join("b");
        for path in [&bin, &a, &b] {
            fs::create_dir_all(path).unwrap();
        }
        fake_agy(&bin);
        let mut relative = Process(
            command(root, &bin)
                .args(["agy", "serve"])
                .env("DUOLANE_STATE_DIR", "relative")
                .stderr(Stdio::piped())
                .spawn()
                .unwrap(),
        );
        assert!(!wait_exit(&mut relative).success());
        let mut error = String::new();
        relative
            .0
            .stderr
            .take()
            .unwrap()
            .read_to_string(&mut error)
            .unwrap();
        assert!(error.contains("must be an absolute path"));
        let _fake_a = FakeProcess(a.join("fake-pid"));
        let _fake_b = FakeProcess(b.join("fake-pid"));
        let mut bridge = start_bridge(root, &bin, false);
        let mut first = adapter(root, &bin, &a, None);
        let mut second = adapter(root, &bin, &b, None);
        for (mcp, project) in [(&mut first, &a), (&mut second, &b)] {
            let init = mcp.request("initialize", json!({"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"test","version":"1"}}));
            let expected = fs::canonicalize(project).unwrap();
            assert!(
                init["instructions"]
                    .as_str()
                    .unwrap()
                    .contains(expected.to_str().unwrap())
            );
            let session = mcp.ok("agy_get_session", json!({"session_id":"other"}));
            assert_eq!(session["session_id"], "other");
            assert_eq!(session["workspace"], expected.to_str().unwrap());
            assert!(session.get("title").is_some());
            assert_eq!(session["model"], "model-one");
            assert_eq!(session["model_options"], json!(["model-one", "model-two"]));
            assert_eq!(
                mcp.call("agy_get_session", json!({"session_id":"foreign"}))["isError"],
                true
            );
            let list = mcp.ok("agy_list_sessions", json!({}));
            let rows = list["sessions"].as_array().unwrap();
            assert!(!rows.is_empty());
            assert!(
                rows.iter()
                    .all(|row| row["workspace"] == expected.to_str().unwrap())
            );
        }
        let mut duplicate = Process(command(root, &bin).args(["agy", "serve"]).spawn().unwrap());
        assert!(!wait_exit(&mut duplicate).success());

        let task_a = first.ok(
            "agy_send_message",
            json!({"session_id":"other","message":"first"}),
        );
        let id_a = task_a["task_id"].as_str().unwrap();
        first.status_until(id_a, |s| {
            s["events"].as_array().is_some_and(|e| e.len() >= 2)
        });
        assert_eq!(
            second.call("agy_get_status", json!({"task_id":id_a}))["isError"],
            true
        );
        let busy = first.call(
            "agy_send_message",
            json!({"session_id":"other","message":"again"}),
        );
        assert_eq!(busy["isError"], true);
        assert_eq!(busy["content"][0]["text"], "session is busy");
        let task_b = second.ok(
            "agy_send_message",
            json!({"session_id":"other","message":"second"}),
        );
        let id_b = task_b["task_id"].as_str().unwrap();
        second.status_until(id_b, |s| {
            s["events"].as_array().is_some_and(|e| e.len() >= 2)
        });
        let first_pid: libc::pid_t = wait_file(&a.join("fake-pid")).trim().parse().unwrap();
        first.ok("agy_cancel", json!({"task_id":id_a}));
        first.status_until(id_a, |s| s["status"] == "cancelled");
        assert_ne!(unsafe { libc::kill(first_pid, 0) }, 0);
        fs::remove_file(a.join("fake-pid")).unwrap();
        assert_eq!(
            second.ok("agy_get_status", json!({"task_id":id_b}))["status"],
            "running"
        );

        let interrupted = first.ok(
            "agy_send_message",
            json!({"session_id":"other","message":"interrupt the test"}),
        );
        let interrupted_id = interrupted["task_id"].as_str().unwrap();
        assert!(
            first.status_until(interrupted_id, |s| s["status"] == "failed")["events"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        let resumed = first.ok(
            "agy_send_message",
            json!({"session_id":"other","message":"resume the test"}),
        );
        let resumed_id = resumed["task_id"].as_str().unwrap();
        assert_ne!(interrupted_id, resumed_id);
        first.status_until(resumed_id, |s| {
            s["events"].as_array().is_some_and(|e| e.len() >= 2)
        });
        assert_eq!(
            first.ok("agy_get_status", json!({"task_id":resumed_id}))["status"],
            "running"
        );
        assert_eq!(
            second.ok("agy_get_status", json!({"task_id":id_b}))["status"],
            "running"
        );
        assert!(
            wait_file(&root.join("args"))
                .lines()
                .all(|line| line == "acp --sandbox --dangerously-skip-permissions")
        );
        let pid_a: libc::pid_t = wait_file(&a.join("fake-pid")).trim().parse().unwrap();
        let pid_b: libc::pid_t = wait_file(&b.join("fake-pid")).trim().parse().unwrap();
        signal(&bridge);
        thread::sleep(Duration::from_millis(100));
        signal(&bridge);
        assert!(wait_exit(&mut bridge).success());
        assert!(!root.join("s/agy/bridge.sock").exists());
        assert_ne!(unsafe { libc::kill(pid_a, 0) }, 0);
        fs::remove_file(a.join("fake-pid")).unwrap();
        assert_ne!(unsafe { libc::kill(pid_b, 0) }, 0);
        fs::remove_file(b.join("fake-pid")).unwrap();
        let mut missing = adapter(root, &bin, &a, None);
        let result = missing.call("agy_list_sessions", json!({}));
        assert_eq!(result["isError"], true);
        assert!(
            result["content"][0]["text"]
                .as_str()
                .unwrap()
                .starts_with("no Antigravity bridge is running")
        );
    }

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
        let status_request =
            frame(json!({"op":"status","task_id":id,"cursor":cursor,"wait_secs":20}));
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
    fn headless_review_rejects_permission_requests() {
        let temp = tempfile::Builder::new().prefix("agy-").tempdir().unwrap();
        let root = temp.path();
        let bin = root.join("bin");
        let project = root.join("project");
        fs::create_dir_all(&bin).unwrap();
        fs::create_dir_all(&project).unwrap();
        fake_agy(&bin);
        let _fake = FakeProcess(project.join("fake-pid"));
        let mut bridge = start_bridge(root, &bin, true);
        let mut mcp = adapter(root, &bin, &project, None);
        let task = mcp.ok(
            "agy_send_message",
            json!({"session_id":"other","message":"request permission"}),
        );
        let answer: Value = serde_json::from_str(&wait_file(&root.join("answer"))).unwrap();
        let outcome = &answer["result"]["outcome"];
        assert!(
            outcome["outcome"] == "cancelled"
                || (outcome["outcome"] == "selected" && outcome["optionId"] == "no")
        );
        assert!(
            wait_file(&root.join("args"))
                .lines()
                .all(|line| line == "acp --sandbox")
        );
        let id = task["task_id"].as_str().unwrap();
        mcp.status_until(id, |s| s["events"].as_array().is_some_and(|e| e.len() >= 2));
        let pid: libc::pid_t = wait_file(&project.join("fake-pid")).trim().parse().unwrap();
        signal(&bridge);
        assert!(wait_exit(&mut bridge).success());
        assert_ne!(unsafe { libc::kill(pid, 0) }, 0);
        fs::remove_file(project.join("fake-pid")).unwrap();
    }
}
