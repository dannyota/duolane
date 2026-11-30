use super::*;

#[test]
fn client_titles_filter_controls_in_cli_and_mcp() {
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
    let list = mcp.ok("agy_list_sessions", json!({}));
    assert!(list["sessions"][0]["title"].is_null());
    let output = command(root, &bin)
        .args(["agy", "list"])
        .current_dir(&project)
        .stdout(Stdio::piped())
        .output()
        .unwrap();
    assert!(output.status.success());
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.chars().all(|c| c == '\n' || !c.is_control()));
    let list: Value = serde_json::from_str(&text).unwrap();
    assert!(list["sessions"][0]["title"].is_null());
    fs::write(project.join("c1-text"), "").unwrap();
    let task = mcp.ok(
        "agy_send_message",
        json!({"session_id":"other","message":"hello"}),
    );
    let id = task["task_id"].as_str().unwrap();
    let status = mcp.status_until(id, |s| s["events"].as_array().is_some_and(|e| e.len() >= 2));
    assert!(status["events"][1].get("title").is_none());
    assert_eq!(status["events"][0]["text"], "hello\u{200d}\u{1}\u{85}world");
    let output = command(root, &bin)
        .args(["agy", "status", id])
        .current_dir(&project)
        .stdout(Stdio::piped())
        .output()
        .unwrap();
    assert!(output.status.success());
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.chars().all(|c| c == '\n' || !c.is_control()));
    let status: Value = serde_json::from_str(&text).unwrap();
    assert!(status["events"][1].get("title").is_none());
    assert_eq!(status["events"][0]["text"], "hello\u{200d}\u{1}\u{85}world");
    signal(&bridge);
    assert!(wait_exit(&mut bridge).success());
    let _ = fs::remove_file(project.join("fake-pid"));
}
