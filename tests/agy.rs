#[path = "support/hermetic.rs"]
mod hermetic;

#[path = "support/watchdog.rs"]
mod wall_time;

#[path = "support/hold.rs"]
mod hold;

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
                .recv_timeout(crate::wall_time::TEST_WATCHDOG)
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
            let deadline = Instant::now() + crate::wall_time::TEST_WATCHDOG;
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
        fs::create_dir_all(root.join(".gemini/antigravity-cli")).unwrap();
        let mut command = Command::new(env!("CARGO_BIN_EXE_duolane"));
        command
            .env_clear()
            .env("HOME", root.canonicalize().unwrap())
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
        let script = r##"#!/bin/sh
printf '%s\n' "$*" > "$HOME/args-$$.tmp" && /bin/mv "$HOME/args-$$.tmp" "$HOME/args-$$"
prompt_id=
session=
while IFS= read -r line; do
    case "$line" in
        *'"method":"initialize"'*) result='{"protocolVersion":1,"agentCapabilities":{"loadSession":true,"sessionCapabilities":{"list":{},"resume":{},"close":{}}}}' ;;
        *'"method":"session/list"'*)
            case "$line" in
                *'"cursor":"second-page"'*) result='{"sessions":[{"sessionId":"created","cwd":"/"}]}' ;;
                *)
                    if [ -f second-page ]; then
                        result="{\"sessions\":[{\"sessionId\":\"other\",\"cwd\":\"$PWD\"}],\"nextCursor\":\"second-page\"}"
                    else
                        result="{\"sessions\":[{\"sessionId\":\"other\",\"cwd\":\"$PWD\",\"title\":\"Session\\u0001\\u0085Title\"},{\"sessionId\":\"foreign\",\"cwd\":\"/\"}]}"
                    fi ;;
            esac ;;
        *'"method":"session/new"'*) result='{"sessionId":"created","configOptions":[{"id":"model","category":"model","currentValue":"model-one","options":[{"value":"model-one"},{"value":"model-two"}]},{"id":"thought_level","category":"thought_level","type":"select","currentValue":"high","options":[{"value":"low"},{"value":"medium"},{"value":"high"},{"value":"xhigh"}]}]}' ;;
        *'"method":"session/resume"'*)
            session=${line#*'"sessionId":"'}
            session=${session%%'"'*}
            if [ -f deleted ] && [ "$session" = created ]; then
                id=${line#*'"id":'}; id=${id%%,*}
                printf '%s\n' "{\"jsonrpc\":\"2.0\",\"id\":$id,\"error\":{\"code\":-32603,\"message\":\"failed\"}}"
                continue
            fi
            if [ -f mode-and-effort ]; then
                result='{"configOptions":[{"id":"model","category":"model","currentValue":"model-one","options":[{"value":"model-one"},{"value":"model-two"}]},{"id":"thought_level","category":"thought_level","type":"select","currentValue":"high","options":[{"value":"low"},{"value":"medium"},{"value":"high"},{"value":"xhigh"}]},{"id":"permission-mode","category":"mode","options":[{"value":"default"},{"value":"other"}]}]}'
            elif [ -f mode ]; then
                result='{"configOptions":[{"id":"permission-mode","category":"mode","options":[{"value":"default"},{"value":"other"}]}]}'
            elif [ -f no-effort ]; then
                result='{"configOptions":[{"id":"model","category":"model","currentValue":"model-one","options":[{"value":"model-one"},{"value":"model-two"}]}]}'
            else
                result='{"configOptions":[{"id":"model","category":"model","currentValue":"model-one","options":[{"value":"model-one"},{"value":"model-two"}]},{"id":"thought_level","category":"thought_level","type":"select","currentValue":"high","options":[{"value":"low"},{"value":"medium"},{"value":"high"},{"value":"xhigh"}]}]}'
            fi ;;
        *'"method":"session/set_config_option"'*)
            case "$line" in
                *'"configId":"model"'*)
                    printf 'model\n' >> "$HOME/config-order"
                    if [ -f model-mismatch ]; then
                        result='{"configOptions":[{"id":"model","category":"model","currentValue":"model-one","options":[{"value":"model-one"},{"value":"model-two"}]}]}'
                    elif [ -f model-no-options ]; then
                        result='{}'
                    elif [ -f no-effort ]; then
                        case "$line" in
                            *'"value":"model-two"'*) result='{"configOptions":[{"id":"model","category":"model","currentValue":"model-two","options":[{"value":"model-one"},{"value":"model-two"}]}]}' ;;
                            *) result='{"configOptions":[{"id":"model","category":"model","currentValue":"model-one","options":[{"value":"model-one"},{"value":"model-two"}]}]}' ;;
                        esac
                    else
                        case "$line" in
                            *'"value":"model-two"'*)
                                result='{"configOptions":[{"id":"model","category":"model","currentValue":"model-two","options":[{"value":"model-one"},{"value":"model-two"}]},{"id":"thought_level","category":"thought_level","type":"select","currentValue":"high","options":[{"value":"low"},{"value":"medium"},{"value":"high"}]}]}' ;;
                            *)
                                result='{"configOptions":[{"id":"model","category":"model","currentValue":"model-one","options":[{"value":"model-one"},{"value":"model-two"}]},{"id":"thought_level","category":"thought_level","type":"select","currentValue":"high","options":[{"value":"low"},{"value":"medium"},{"value":"high"},{"value":"xhigh"}]}]}' ;;
                        esac
                    fi ;;
                *'"configId":"thought_level"'*)
                    printf 'effort\n' >> "$HOME/config-order"
                    printf '%s\n' "$line" > "$HOME/effort-set.tmp" && /bin/mv "$HOME/effort-set.tmp" "$HOME/effort-set"
                    val=${line#*'"value":"'}; val=${val%%'"'*}
                    if [ -f effort-mismatch ]; then val=high; fi
                    if [ -f effort-changes-model ]; then
                        result="{\"configOptions\":[{\"id\":\"model\",\"category\":\"model\",\"currentValue\":\"model-one\",\"options\":[{\"value\":\"model-one\"},{\"value\":\"model-two\"}]},{\"id\":\"thought_level\",\"category\":\"thought_level\",\"type\":\"select\",\"currentValue\":\"$val\",\"options\":[{\"value\":\"low\"},{\"value\":\"medium\"},{\"value\":\"high\"}]}]}"
                    else
                        result="{\"configOptions\":[{\"id\":\"thought_level\",\"category\":\"thought_level\",\"type\":\"select\",\"currentValue\":\"$val\",\"options\":[{\"value\":\"low\"},{\"value\":\"medium\"},{\"value\":\"high\"}]}]}"
                    fi ;;
                *)
                    printf 'mode\n' >> "$HOME/config-order"
                    printf '%s\n' "$line" > "$HOME/mode-set.tmp" && /bin/mv "$HOME/mode-set.tmp" "$HOME/mode-set"
                    if [ -f mode-fail ]; then
                        id=${line#*'"id":'}; id=${id%%,*}
                        printf '%s\n' "{\"jsonrpc\":\"2.0\",\"id\":$id,\"error\":{\"code\":-32603,\"message\":\"failed\"}}"
                        continue
                    fi
                    if [ -f mode-auto ]; then
                        result='{"configOptions":[{"id":"permission-mode","currentValue":"auto"}]}'
                    elif [ -f mode-changes-model ]; then
                        result='{"configOptions":[{"id":"permission-mode","currentValue":"default"},{"id":"model","category":"model","currentValue":"model-one"}]}'
                    else
                        result='{"configOptions":[{"id":"permission-mode","currentValue":"default"}]}'
                    fi ;;
            esac ;;
        *'"method":"session/load"'*)
            id=${line#*'"id":'}; id=${id%%,*}
            printf '%s\n' "{\"jsonrpc\":\"2.0\",\"id\":$id,\"error\":{\"code\":-32002,\"message\":\"missing\"}}"
            continue ;;
        *'"method":"session/close"'*) result='{}' ;;
        *'"method":"session/prompt"'*'"text":"interrupt the test"'*) exit 1 ;;
        *'"method":"session/prompt"'*)
            if [ -f mode ] && [ ! -f "$HOME/mode-set" ]; then exit 1; fi
            printf 'prompt\n' >> "$HOME/config-order"
            /bin/cp "$HOME/config-order" "$HOME/config-order-done.tmp" && /bin/mv "$HOME/config-order-done.tmp" "$HOME/config-order-done"
            printf '%s\n' "$$" > fake-pid.tmp && /bin/mv fake-pid.tmp fake-pid
            prompt_id=${line#*'"id":'}
            prompt_id=${prompt_id%%,*}
            case "$line" in
                *'"text":"'*'request permission"'*)
                    printf '%s\n' '{"jsonrpc":"2.0","id":42,"method":"session/request_permission","params":{"sessionId":"'"$session"'","toolCall":{"toolCallId":"c","rawInput":{}},"options":[{"kind":"allow_once","optionId":"yes"},{"kind":"reject_once","optionId":"no"}]}}'
                    IFS= read -r answer
                    printf '%s\n' "$answer" > "$HOME/answer.tmp" && /bin/mv "$HOME/answer.tmp" "$HOME/answer" ;;
            esac
            case "$line" in
                *'"text":"wait for update"'*)
                    (@WAIT_UPDATE@ &&
                    printf '%s\n' "{\"jsonrpc\":\"2.0\",\"method\":\"session/update\",\"params\":{\"sessionId\":\"$session\",\"update\":{\"sessionUpdate\":\"agent_message_chunk\",\"content\":{\"type\":\"text\",\"text\":\"later\"}}}}") & ;;
                *'"text":"complete on trigger"'*)
                    (@WAIT_COMPLETE@ &&
                    printf '%s\n' "{\"jsonrpc\":\"2.0\",\"method\":\"session/update\",\"params\":{\"sessionId\":\"$session\",\"update\":{\"sessionUpdate\":\"agent_message_chunk\",\"content\":{\"type\":\"text\",\"text\":\"done\"}}}}"
                    printf '%s\n' "{\"jsonrpc\":\"2.0\",\"id\":$prompt_id,\"result\":{\"stopReason\":\"end_turn\"}}") & ;;
            esac
            if [ -f c1-text ]; then
                printf '%s\n' "{\"jsonrpc\":\"2.0\",\"method\":\"session/update\",\"params\":{\"sessionId\":\"$session\",\"update\":{\"sessionUpdate\":\"agent_message_chunk\",\"content\":{\"type\":\"text\",\"text\":\"hello\\u200d\\u0001\\u0085world\"}}}}"
            else
                printf '%s\n' "{\"jsonrpc\":\"2.0\",\"method\":\"session/update\",\"params\":{\"sessionId\":\"$session\",\"update\":{\"sessionUpdate\":\"agent_message_chunk\",\"content\":{\"type\":\"text\",\"text\":\"hello\"}}}}"
            fi
            printf '%s\n' "{\"jsonrpc\":\"2.0\",\"method\":\"session/update\",\"params\":{\"sessionId\":\"$session\",\"update\":{\"sessionUpdate\":\"tool_call\",\"toolCallId\":\"tool-1\",\"title\":\"Tool\\u0001\\u0085Title\",\"status\":\"in_progress\"}}}"
            continue ;;
        *'"method":"session/cancel"'*)
            if [ -f cancel-permission ] && [ ! -f "$HOME/cancel-answer" ]; then
                printf '%s\n' '{"jsonrpc":"2.0","id":43,"method":"session/request_permission","params":{"sessionId":"'"$session"'","toolCall":{"toolCallId":"c","rawInput":{}},"options":[{"kind":"allow_once","optionId":"yes"},{"kind":"reject_once","optionId":"no"}]}}'
                while IFS= read -r answer; do
                    case "$answer" in
                        *'"method":"session/cancel"'*) continue ;;
                        *'"id":43,'*)
                            printf '%s\n' "$answer" > "$HOME/cancel-answer.tmp" && /bin/mv "$HOME/cancel-answer.tmp" "$HOME/cancel-answer"
                            break ;;
                        *) exit 1 ;;
                    esac
                done
                continue
            fi
            printf '%s\n' "{\"jsonrpc\":\"2.0\",\"id\":$prompt_id,\"result\":{\"stopReason\":\"cancelled\"}}"
            continue ;;
        *) exit 1 ;;
    esac
    id=${line#*'"id":'}
    id=${id%%,*}
    printf '%s\n' "{\"jsonrpc\":\"2.0\",\"id\":$id,\"result\":$result}"
done
"##
        .replace("@WAIT_UPDATE@", &crate::hold::wait_for("release-update"))
        .replace("@WAIT_COMPLETE@", &crate::hold::wait_for("release-complete"));
        fs::write(&fake, script).unwrap();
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
        let deadline = Instant::now() + crate::wall_time::TEST_WATCHDOG;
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
        let started = Instant::now();
        let deadline = started + crate::wall_time::TEST_WATCHDOG;
        loop {
            if let Some(status) = process.0.try_wait().unwrap() {
                assert!(started.elapsed() < Duration::from_secs(30));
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
        let deadline = Instant::now() + crate::wall_time::TEST_WATCHDOG;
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

    fn turn_args(root: &Path, project: &Path) -> String {
        let pid = wait_file(&project.join("fake-pid"));
        let pid: u32 = pid.trim().parse().unwrap();
        wait_file(&root.join(format!("args-{pid}")))
    }

    fn is_review_args(value: &str) -> bool {
        value
            .strip_prefix("acp --sandbox --cli_dir_name duolane-review-")
            .is_some_and(|id| {
                id.len() == 32
                    && id
                        .bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            })
    }

    fn assert_args(root: &Path, expected: &str) {
        let values: Vec<_> = fs::read_dir(root)
            .unwrap()
            .map(Result::unwrap)
            .filter(|entry| {
                let name = entry.file_name();
                let name = name.to_string_lossy();
                name.strip_prefix("args-")
                    .is_some_and(|suffix| suffix.parse::<u32>().is_ok())
            })
            .map(|entry| fs::read_to_string(entry.path()).unwrap())
            .collect();
        assert!(!values.is_empty());
        assert!(
            values
                .iter()
                .all(|value| value.strip_suffix('\n') == Some(expected))
        );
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
            assert_eq!(session["effort"], "high");
            assert_eq!(
                session["effort_options"],
                json!(["low", "medium", "high", "xhigh"])
            );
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
        assert_args(root, "acp --sandbox --dangerously-skip-permissions");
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

    mod cancel_review {
        include!("agy/cancel_review.rs");
    }

    mod effort_tests {
        include!("agy/effort_tests.rs");
    }

    mod review_continue_tests {
        include!("agy/review_continue_tests.rs");
    }

    mod title_tests {
        include!("agy/title_tests.rs");
    }

    mod notify_tests {
        include!("agy/notify_tests.rs");
    }

    mod wait_tests {
        include!("agy/wait_tests.rs");
    }

    #[test]
    fn deleted_session_error_reaches_cli() {
        let temp = tempfile::Builder::new().prefix("agy-").tempdir().unwrap();
        let root = temp.path();
        let bin = root.join("bin");
        let project = root.join("project");
        fs::create_dir_all(&bin).unwrap();
        fs::create_dir_all(&project).unwrap();
        fake_agy(&bin);
        let mut bridge = start_bridge(root, &bin, false);
        let mut mcp = adapter(root, &bin, &project, None);
        mcp.ok("agy_create_session", json!({}));
        fs::write(project.join("deleted"), "").unwrap();
        let output = command(root, &bin)
            .args(["agy", "resume", "created"])
            .current_dir(&project)
            .stderr(Stdio::piped())
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert_eq!(
            String::from_utf8(output.stderr).unwrap().trim(),
            "Error: session no longer exists in Antigravity; it may have been deleted. List sessions or create a new one."
        );
        mcp.ok("agy_create_session", json!({}));
        let task = mcp.ok(
            "agy_send_message",
            json!({"session_id":"created", "message":"hello"}),
        );
        let status = mcp.status_until(task["task_id"].as_str().unwrap(), |s| {
            s["status"] == "failed"
        });
        assert_eq!(
            status["error"],
            "session no longer exists in Antigravity; it may have been deleted. List sessions or create a new one."
        );
        assert!(!project.join("fake-pid").exists());
        signal(&bridge);
        assert!(wait_exit(&mut bridge).success());
    }

    #[test]
    fn review_turn_does_not_skip_permissions_in_bypass_mode() {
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
        for (tool, expected) in [
            (
                "agy_send_message",
                "acp --sandbox --dangerously-skip-permissions",
            ),
            ("agy_send_review", "review"),
        ] {
            if expected == "review" {
                fs::write(project.join("mode"), "").unwrap();
            }
            let task = mcp.ok(tool, json!({"session_id":"other","message":"hello"}));
            let id = task["task_id"].as_str().unwrap();
            mcp.status_until(id, |s| {
                s["events"].as_array().is_some_and(|e| !e.is_empty())
            });
            let args = turn_args(root, &project);
            if expected == "review" {
                assert!(is_review_args(args.trim()));
            } else {
                assert_eq!(args.trim(), expected);
            }
            mcp.ok("agy_cancel", json!({"task_id":id}));
            mcp.status_until(id, |s| s["status"] == "cancelled");
            fs::remove_file(project.join("fake-pid")).unwrap();
        }
        signal(&bridge);
        assert!(wait_exit(&mut bridge).success());
        let _ = fs::remove_file(project.join("fake-pid"));
    }

    #[test]
    fn review_turn_sets_default_mode_before_prompt_and_stops_on_failure() {
        let temp = tempfile::Builder::new().prefix("agy-").tempdir().unwrap();
        let root = temp.path();
        let bin = root.join("bin");
        let project = root.join("project");
        fs::create_dir_all(&bin).unwrap();
        fs::create_dir_all(&project).unwrap();
        fake_agy(&bin);
        fs::write(project.join("mode"), "").unwrap();
        let mut bridge = start_bridge(root, &bin, false);
        let mut mcp = adapter(root, &bin, &project, None);
        let task = mcp.ok(
            "agy_send_review",
            json!({"session_id":"other","message":"hello"}),
        );
        let id = task["task_id"].as_str().unwrap();
        mcp.status_until(id, |s| {
            s["events"].as_array().is_some_and(|e| !e.is_empty())
        });
        let mode: Value = serde_json::from_str(&wait_file(&root.join("mode-set"))).unwrap();
        assert_eq!(mode["params"]["configId"], "permission-mode");
        assert_eq!(mode["params"]["value"], "default");
        mcp.ok("agy_cancel", json!({"task_id":id}));
        mcp.status_until(id, |s| s["status"] == "cancelled");
        fs::remove_file(root.join("mode-set")).unwrap();
        fs::remove_file(project.join("fake-pid")).unwrap();
        fs::write(project.join("mode-fail"), "").unwrap();
        let task = mcp.ok(
            "agy_send_review",
            json!({"session_id":"other","message":"hello"}),
        );
        let status = mcp.status_until(task["task_id"].as_str().unwrap(), |s| {
            s["status"] == "failed"
        });
        assert_eq!(status["error"], "review policy unavailable");
        assert!(!project.join("fake-pid").exists());
        fs::remove_file(project.join("mode-fail")).unwrap();
        fs::write(project.join("mode-auto"), "").unwrap();
        let task = mcp.ok(
            "agy_send_review",
            json!({"session_id":"other","message":"hello"}),
        );
        mcp.status_until(task["task_id"].as_str().unwrap(), |s| {
            s["status"] == "failed" || project.join("fake-pid").exists()
        });
        assert!(!project.join("fake-pid").exists());
        signal(&bridge);
        assert!(wait_exit(&mut bridge).success());
    }

    #[test]
    fn review_turn_rejects_permission_in_both_bridge_modes() {
        for review in [false, true] {
            let temp = tempfile::Builder::new().prefix("agy-").tempdir().unwrap();
            let root = temp.path();
            let bin = root.join("bin");
            let project = root.join("project");
            fs::create_dir_all(&bin).unwrap();
            fs::create_dir_all(&project).unwrap();
            fake_agy(&bin);
            fs::write(project.join("mode"), "").unwrap();
            let _fake = FakeProcess(project.join("fake-pid"));
            let mut bridge = start_bridge(root, &bin, review);
            let mut mcp = adapter(root, &bin, &project, None);
            let task = mcp.ok(
                "agy_send_review",
                json!({"session_id":"other","message":"request permission"}),
            );
            let answer: Value = serde_json::from_str(&wait_file(&root.join("answer"))).unwrap();
            assert_eq!(answer["result"]["outcome"]["optionId"], "no");
            let id = task["task_id"].as_str().unwrap();
            let status =
                mcp.status_until(id, |s| s["events"].as_array().is_some_and(|e| e.len() >= 2));
            assert!(
                !status["events"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|e| e["kind"] == "permission_waiting")
            );
            signal(&bridge);
            assert!(wait_exit(&mut bridge).success());
            let _ = fs::remove_file(project.join("fake-pid"));
        }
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
        assert_args(root, "acp --sandbox");
        let id = task["task_id"].as_str().unwrap();
        mcp.status_until(id, |s| s["events"].as_array().is_some_and(|e| e.len() >= 2));
        let pid: libc::pid_t = wait_file(&project.join("fake-pid")).trim().parse().unwrap();
        signal(&bridge);
        assert!(wait_exit(&mut bridge).success());
        assert_ne!(unsafe { libc::kill(pid, 0) }, 0);
        fs::remove_file(project.join("fake-pid")).unwrap();
    }
}
