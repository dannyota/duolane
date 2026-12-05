use super::*;

#[test]
fn effort_selection_narrows_with_model_and_cli_passes_effort() {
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
    let created = mcp.ok("agy_create_session", json!({}));
    assert_eq!(created["effort"], "high");
    assert_eq!(
        created["effort_options"],
        json!(["low", "medium", "high", "xhigh"])
    );
    let rejected = mcp.ok(
        "agy_send_message",
        json!({"session_id":"other","message":"hello","model":"model-two","effort":"unknown"}),
    );
    let status = mcp.status_until(rejected["task_id"].as_str().unwrap(), |s| {
        s["status"] == "failed"
    });
    assert_eq!(status["error"], "effort not offered");
    assert!(!project.join("fake-pid").exists());
    assert!(!root.join("effort-set").exists());
    fs::write(project.join("effort-mismatch"), "").unwrap();
    let mismatch = mcp.ok(
        "agy_send_message",
        json!({"session_id":"other","message":"hello","model":"model-two","effort":"medium"}),
    );
    let status = mcp.status_until(mismatch["task_id"].as_str().unwrap(), |s| {
        s["status"] == "failed"
    });
    assert_eq!(status["error"], "effort confirmation failed");
    assert!(!project.join("fake-pid").exists());
    fs::remove_file(project.join("effort-mismatch")).unwrap();
    fs::remove_file(root.join("effort-set")).unwrap();
    let mut child = command(root, &bin)
        .args(["agy", "send", "other", "--model", "model-two", "--effort", "medium"])
        .current_dir(&project)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(b"hello").unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    let task: Value = serde_json::from_slice(&output.stdout).unwrap();
    let id = task["task_id"].as_str().unwrap();
    mcp.status_until(id, |s| s["events"].as_array().is_some_and(|e| e.len() >= 2));
    let recorded: Value = serde_json::from_str(&wait_file(&root.join("effort-set"))).unwrap();
    assert_eq!(recorded["params"]["configId"], "thought_level");
    assert_eq!(recorded["params"]["value"], "medium");
    let list = mcp.ok("agy_list_sessions", json!({}));
    let row = list["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["session_id"] == "other")
        .unwrap();
    assert_eq!(row["model"], "model-two");
    assert_eq!(row["effort"], "medium");
    mcp.ok("agy_cancel", json!({"task_id":id}));
    mcp.status_until(id, |s| s["status"] == "cancelled");
    signal(&bridge);
    assert!(wait_exit(&mut bridge).success());
    let _ = fs::remove_file(project.join("fake-pid"));
}

#[test]
fn session_without_thought_level_allows_omitted_effort_and_rejects_explicit() {
    let temp = tempfile::Builder::new().prefix("agy-").tempdir().unwrap();
    let root = temp.path();
    let bin = root.join("bin");
    let project = root.join("project");
    fs::create_dir_all(&bin).unwrap();
    fs::create_dir_all(&project).unwrap();
    fake_agy(&bin);
    fs::write(project.join("no-effort"), "").unwrap();
    let _fake = FakeProcess(project.join("fake-pid"));
    let mut bridge = start_bridge(root, &bin, false);
    let mut mcp = adapter(root, &bin, &project, None);
    let rejected = mcp.ok(
        "agy_send_message",
        json!({"session_id":"other","message":"hello","effort":"high"}),
    );
    let status = mcp.status_until(rejected["task_id"].as_str().unwrap(), |s| {
        s["status"] == "failed"
    });
    assert_eq!(status["error"], "effort not offered");
    assert!(!project.join("fake-pid").exists());
    let ok = mcp.ok(
        "agy_send_message",
        json!({"session_id":"other","message":"hello"}),
    );
    let id = ok["task_id"].as_str().unwrap();
    mcp.status_until(id, |s| {
        s["events"].as_array().is_some_and(|e| e.len() >= 2)
    });
    assert!(project.join("fake-pid").exists());
    mcp.ok("agy_cancel", json!({"task_id":id}));
    mcp.status_until(id, |s| s["status"] == "cancelled");
    signal(&bridge);
    assert!(wait_exit(&mut bridge).success());
    let _ = fs::remove_file(project.join("fake-pid"));
}

#[test]
fn review_turn_applies_model_effort_then_mode_before_prompt() {
    let temp = tempfile::Builder::new().prefix("agy-").tempdir().unwrap();
    let root = temp.path();
    let bin = root.join("bin");
    let project = root.join("project");
    fs::create_dir_all(&bin).unwrap();
    fs::create_dir_all(&project).unwrap();
    fake_agy(&bin);
    fs::write(project.join("mode-and-effort"), "").unwrap();
    let _fake = FakeProcess(project.join("fake-pid"));
    let mut bridge = start_bridge(root, &bin, false);
    let mut mcp = adapter(root, &bin, &project, None);
    let task = mcp.ok(
        "agy_send_review",
        json!({"session_id":"other","message":"hello","model":"model-two","effort":"xhigh"}),
    );
    let id = task["task_id"].as_str().unwrap();
    let running = mcp.status_until(id, |s| {
        s["events"].as_array().is_some_and(|e| e.len() >= 2)
    });
    assert_eq!(running["model"], "model-two");
    assert_eq!(running["effort"], "high");
    assert_eq!(running["requested_effort"], "xhigh");
    let order = wait_file(&root.join("config-order-done"));
    assert_eq!(order, "model\neffort\nmode\nprompt\n");
    let effort: Value = serde_json::from_str(&wait_file(&root.join("effort-set"))).unwrap();
    assert_eq!(effort["params"]["configId"], "thought_level");
    assert_eq!(effort["params"]["value"], "high");
    let mode: Value = serde_json::from_str(&wait_file(&root.join("mode-set"))).unwrap();
    assert_eq!(mode["params"]["configId"], "permission-mode");
    assert_eq!(mode["params"]["value"], "default");
    mcp.ok("agy_cancel", json!({"task_id":id}));
    let finished = mcp.status_until(id, |s| s["status"] == "cancelled");
    assert_eq!(finished["effort"], "high");
    assert_eq!(finished["requested_effort"], "xhigh");
    signal(&bridge);
    assert!(wait_exit(&mut bridge).success());
    let _ = fs::remove_file(project.join("fake-pid"));
}

#[test]
fn model_confirmation_failure_stops_before_prompt_and_status_reports_model_and_effort() {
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

    for flag in ["model-mismatch", "model-no-options"] {
        fs::write(project.join(flag), "").unwrap();
        let failed = mcp.ok(
            "agy_send_message",
            json!({"session_id":"other","message":"hello","model":"model-two"}),
        );
        let status = mcp.status_until(failed["task_id"].as_str().unwrap(), |s| {
            s["status"] == "failed"
        });
        assert_eq!(status["error"], "requested model is unavailable");
        assert!(status.get("model").is_none());
        assert!(status.get("effort").is_none());
        assert!(!project.join("fake-pid").exists());
        fs::remove_file(project.join(flag)).unwrap();
    }

    fs::write(project.join("effort-changes-model"), "").unwrap();
    let failed = mcp.ok(
        "agy_send_message",
        json!({"session_id":"other","message":"hello","model":"model-two","effort":"medium"}),
    );
    let status = mcp.status_until(failed["task_id"].as_str().unwrap(), |s| {
        s["status"] == "failed"
    });
    assert_eq!(status["error"], "requested model is unavailable");
    assert!(status.get("model").is_none());
    assert!(status.get("effort").is_none());
    assert!(!project.join("fake-pid").exists());
    fs::remove_file(project.join("effort-changes-model")).unwrap();

    fs::write(project.join("mode-and-effort"), "").unwrap();
    fs::write(project.join("mode-changes-model"), "").unwrap();
    let failed = mcp.ok(
        "agy_send_review",
        json!({"session_id":"other","message":"hello","model":"model-two","effort":"medium"}),
    );
    let status = mcp.status_until(failed["task_id"].as_str().unwrap(), |s| {
        s["status"] == "failed"
    });
    assert_eq!(status["error"], "requested model is unavailable");
    assert!(status.get("model").is_none());
    assert!(status.get("effort").is_none());
    assert!(!project.join("fake-pid").exists());
    fs::remove_file(project.join("mode-changes-model")).unwrap();
    fs::remove_file(project.join("mode-and-effort")).unwrap();

    let task = mcp.ok(
        "agy_send_message",
        json!({"session_id":"other","message":"complete on trigger","model":"model-two","effort":"medium"}),
    );
    let id = task["task_id"].as_str().unwrap();
    let running = mcp.status_until(id, |s| s["events"].as_array().is_some_and(|e| e.len() >= 2));
    assert_eq!(running["model"], "model-two");
    assert_eq!(running["effort"], "medium");
    assert!(running.get("requested_effort").is_none());

    let cli_status = command(root, &bin)
        .args(["agy", "status", "--workspace", project.to_str().unwrap(), id])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .unwrap();
    assert!(cli_status.status.success());
    let cli_status: Value = serde_json::from_slice(&cli_status.stdout).unwrap();
    assert_eq!(cli_status["model"], "model-two");
    assert_eq!(cli_status["effort"], "medium");

    let waiter = command(root, &bin)
        .args(["agy", "wait", "--workspace", project.to_str().unwrap(), id])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    fs::write(project.join("release-complete"), "go").unwrap();
    let waited = waiter.wait_with_output().unwrap();
    assert_eq!(waited.status.code(), Some(0));
    assert!(waited.stderr.is_empty());
    let waited: Value = serde_json::from_slice(&waited.stdout).unwrap();
    assert_eq!(waited["status"], "completed");
    assert_eq!(waited["model"], "model-two");
    assert_eq!(waited["effort"], "medium");
    let _ = fs::remove_file(project.join("fake-pid"));

    fs::write(project.join("mode"), "").unwrap();
    let unknown = mcp.ok(
        "agy_send_review",
        json!({"session_id":"other","message":"hello"}),
    );
    let unknown_id = unknown["task_id"].as_str().unwrap();
    let running = mcp.status_until(unknown_id, |s| {
        s["events"].as_array().is_some_and(|e| e.len() >= 2)
    });
    assert!(running.get("model").is_none());
    assert!(running.get("effort").is_none());
    mcp.ok("agy_cancel", json!({"task_id":unknown_id}));
    let finished = mcp.status_until(unknown_id, |s| s["status"] == "cancelled");
    assert!(finished.get("model").is_none());
    assert!(finished.get("effort").is_none());

    signal(&bridge);
    assert!(wait_exit(&mut bridge).success());
    let _ = fs::remove_file(project.join("fake-pid"));
}
