use super::*;

fn events(status: &Value, kind: &str) -> Vec<Value> {
    status["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|event| event["kind"] == kind)
        .cloned()
        .collect()
}

#[tokio::test]
async fn tool_call_during_new_session_setup_fails_review_setup() {
    let rig = Rig::new(false);
    rig.mark("setup-tool");
    let error = rig.try_call(Request::CreateReview).await.unwrap_err();
    assert_eq!(error.to_string(), "review policy unavailable");
    assert!(rig.profiles().is_empty());
}

#[tokio::test]
async fn unresolved_call_at_shutdown_fails_the_review() {
    let rig = Rig::new(false);
    rig.mark("dangling");
    let id = rig.send(true).await;
    let status = rig.finished(&id).await;
    assert_eq!(status["status"], "failed");
    assert_eq!(status["stop_reason"], "review_policy_violation");
    let violations = events(&status, "review_policy_violation");
    assert_eq!(violations.len(), 1, "{status}");
    assert_eq!(violations[0]["tool_call_id"], "w");
    assert_eq!(violations[0]["tool_kind"], "edit");
    assert!(rig.profiles().is_empty());
}

#[tokio::test]
async fn unauthorized_update_after_end_turn_fails_without_a_quota_lookup() {
    for marker in ["late-close", "late-eof"] {
        let rig = Rig::new(false);
        rig.mark(marker);
        rig.mark("quota");
        let id = rig.send(true).await;
        let status = rig.finished(&id).await;
        assert_eq!(status["status"], "failed", "{marker}");
        assert_eq!(status["stop_reason"], "review_policy_violation", "{marker}");
        assert!(status.get("quota").is_none());
        assert!(
            !rig.workspace.path.join("usage-called").exists(),
            "{marker}"
        );
        let violations = events(&status, "review_policy_violation");
        assert_eq!(violations.len(), 1);
        assert_eq!(violations[0]["tool_call_id"], "w");
        assert_eq!(violations[0]["tool_kind"], "edit");
        assert_eq!(violations[0].as_object().unwrap().len(), 4);
    }
}

#[tokio::test]
async fn quota_notice_without_a_violation_still_looks_up_usage() {
    let rig = Rig::new(false);
    rig.mark("quota");
    let id = rig.send(true).await;
    let status = rig.finished(&id).await;
    assert_eq!(status["status"], "failed");
    assert_ne!(status["stop_reason"], "review_policy_violation");
    assert!(rig.workspace.path.join("usage-called").exists());
}

#[tokio::test]
async fn read_completing_during_the_drain_still_completes() {
    let rig = Rig::new(false);
    std::fs::write(rig.workspace.path.join("notes.txt"), "notes").unwrap();
    rig.mark("drain-read");
    let id = rig.send(true).await;
    let status = rig.finished(&id).await;
    assert_eq!(status["status"], "completed", "{status}");
    assert!(events(&status, "review_policy_violation").is_empty());
    assert!(rig.profiles().is_empty());
}

#[tokio::test]
async fn cancellation_with_an_open_call_keeps_its_status_and_reaps_the_child() {
    let rig = Rig::new(false);
    rig.mark("dangling");
    rig.mark("hang");
    let id = rig.send(true).await;
    tokio::time::timeout(Duration::from_secs(30), async {
        while !rig.workspace.path.join("prompting").exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    rig.call(Request::Cancel {
        task_id: id.clone(),
    })
    .await;
    let status = rig.finished(&id).await;
    assert_eq!(status["status"], "cancelled");
    assert!(events(&status, "review_policy_violation").is_empty());
    assert!(rig.profiles().is_empty());
}

#[tokio::test]
async fn violation_during_task_setup_fails_with_the_policy_stop_reason() {
    let rig = Rig::new(false);
    rig.mark("setup-write");
    let id = rig.send(true).await;
    let status = rig.finished(&id).await;
    assert_eq!(status["status"], "failed");
    assert_eq!(status["stop_reason"], "review_policy_violation");
    assert_eq!(events(&status, "review_policy_violation").len(), 1);
    assert!(!rig.workspace.path.join("prompting").exists());
    assert!(rig.profiles().is_empty());
}
