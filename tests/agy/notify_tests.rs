use super::*;

const SEND_TOOL: &str = "mcp__plugin_duolane_agy__agy_send_message";

fn hook_input(task_id: &str) -> String {
    json!({
        "hook_event_name": "PostToolUse",
        "tool_name": SEND_TOOL,
        "tool_input": {"session_id": "other", "message": "complete on trigger"},
        "tool_response": [{"type": "text", "text": json!({"task_id": task_id}).to_string()}],
        "cwd": "/elsewhere",
    })
    .to_string()
}

#[test]
fn cli_notify_reports_a_completed_task_against_real_local_service() {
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
    let status = mcp.status_until(id, |s| s["events"].as_array().is_some_and(|e| e.len() >= 2));
    let session = status["session_id"].as_str().unwrap().to_owned();

    let mut notify = command(root, &bin)
        .args(["agy", "notify"])
        .env("CLAUDE_PROJECT_DIR", &project)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = notify.stdin.take().unwrap();
    input.write_all(hook_input(id).as_bytes()).unwrap();
    drop(input);
    fs::write(project.join("release-complete"), "go").unwrap();
    let output = notify.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert_eq!(
        String::from_utf8(output.stderr).unwrap(),
        format!(
            "Antigravity task {id} ended: status completed, session_id {session}, stop_reason end_turn, result 9 bytes, result_truncated false. Read the result with agy_get_status and task_id {id}.\n"
        )
    );

    signal(&bridge);
    assert!(wait_exit(&mut bridge).success());
    let _ = fs::remove_file(project.join("fake-pid"));
}

#[test]
fn cli_notify_rejects_unknown_subcommands_and_bad_timeouts_with_a_usage_error() {
    let temp = tempfile::Builder::new().prefix("agy-").tempdir().unwrap();
    let root = temp.path();
    let bin = root.join("bin");
    fs::create_dir_all(&bin).unwrap();
    for (args, expected) in [
        (vec!["agy", "notify-x"], "unrecognized subcommand 'notify-x'"),
        (
            vec!["agy", "notify", "--timeout-secs", "0"],
            "0 is not in 1..=86400",
        ),
        (
            vec!["agy", "notify", "--timeout-secs", "86401"],
            "86401 is not in 1..=86400",
        ),
    ] {
        let output = command(root, &bin)
            .args(&args)
            .stderr(Stdio::piped())
            .stdout(Stdio::piped())
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(stderr.contains(expected));
    }
}
