use super::*;

#[test]
fn cli_review_turn_cancels_permission_during_cancel_retry() {
    let temp = tempfile::Builder::new().prefix("agy-").tempdir().unwrap();
    let root = temp.path();
    let bin = root.join("bin");
    let project = root.join("project");
    fs::create_dir_all(&bin).unwrap();
    fs::create_dir_all(&project).unwrap();
    fake_agy(&bin);
    fs::write(project.join("mode"), "").unwrap();
    fs::write(project.join("cancel-permission"), "").unwrap();
    let _fake = FakeProcess(project.join("fake-pid"));
    let mut bridge = start_bridge(root, &bin, false);
    let mut child = command(root, &bin).args(["agy", "send", "other", "--review-turn"])
        .current_dir(&project).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    child.stdin.take().unwrap().write_all(b"request permission").unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    let task: Value = serde_json::from_slice(&output.stdout).unwrap();
    let id = task["task_id"].as_str().unwrap();
    let mut mcp = adapter(root, &bin, &project, None);
    mcp.status_until(id, |s| s["events"].as_array().is_some_and(|e| !e.is_empty()));
    assert!(is_review_args(turn_args(root, &project).trim()));
    let answer: Value = serde_json::from_str(&wait_file(&root.join("answer"))).unwrap();
    assert_eq!(answer["result"]["outcome"]["outcome"], "selected");
    assert_eq!(answer["result"]["outcome"]["optionId"], "no");
    let cancel = command(root, &bin).args(["agy", "cancel", id]).current_dir(&project).output().unwrap();
    assert!(cancel.status.success());
    let answer: Value = serde_json::from_str(&wait_file(&root.join("cancel-answer"))).unwrap();
    assert_eq!(answer["result"]["outcome"]["outcome"], "cancelled");
    let status = mcp.status_until(id, |s| s["status"] == "cancelled");
    assert!(!status["events"].as_array().unwrap().iter().any(|e| e["kind"] == "permission_waiting"));
    signal(&bridge);
    assert!(wait_exit(&mut bridge).success());
    let _ = fs::remove_file(project.join("fake-pid"));
}
