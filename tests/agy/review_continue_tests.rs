use super::*;

#[test]
fn status_cursor_past_next_cursor_reports_guidance_via_mcp_and_cli() {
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
    let status = mcp.status_until(id, |s| {
        s["events"].as_array().is_some_and(|e| e.len() >= 2)
    });
    let next = status["next_cursor"].as_u64().unwrap();
    let empty = mcp.ok("agy_get_status", json!({"task_id":id,"cursor":next}));
    assert_eq!(empty["events"], json!([]));
    let past = next + 1;
    let reply = mcp.call("agy_get_status", json!({"task_id":id,"cursor":past}));
    assert_eq!(reply["isError"], true);
    assert_eq!(
        reply["content"][0]["text"],
        "invalid cursor; use next_cursor from the last status"
    );
    let output = command(root, &bin)
        .args(["agy", "status", id, "--cursor", &past.to_string()])
        .current_dir(&project)
        .stderr(Stdio::piped())
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert_eq!(
        String::from_utf8(output.stderr).unwrap().trim(),
        "Error: invalid cursor; use next_cursor from the last status"
    );
    mcp.ok("agy_cancel", json!({"task_id":id}));
    mcp.status_until(id, |s| s["status"] == "cancelled");
    signal(&bridge);
    assert!(wait_exit(&mut bridge).success());
    let _ = fs::remove_file(project.join("fake-pid"));
}
