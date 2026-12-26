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
async fn a_child_that_exits_slowly_after_a_settled_turn_still_completes() {
    let rig = Rig::new(false);
    rig.mark("slow-exit");
    rig.call(Request::CreateReview).await;
    let id = rig.send(true).await;
    let status = rig.finished(&id).await;
    assert_eq!(status["status"], "completed", "{status}");
    assert!(rig.profiles().is_empty());
}

#[tokio::test]
async fn cancellation_with_an_open_call_keeps_its_status_and_reaps_the_child() {
    let rig = Rig::new(false);
    rig.mark("dangling");
    rig.mark("hang");
    let id = rig.send(true).await;
    tokio::time::timeout(crate::test_watchdog::TEST_WATCHDOG, async {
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

#[tokio::test]
async fn close_stream_errors_and_unanswerable_requests_fail_while_clean_eof_and_cancel_keep_status()
{
    for (marker, expected_id, expected_kind) in [
        ("close-corrupt", None, "unknown"),
        ("close-bad-envelope", None, "unknown"),
        ("close-unanswerable", Some("r"), "read"),
    ] {
        let rig = Rig::new(false);
        rig.mark(marker);
        rig.mark("quota");
        let id = rig.send(true).await;
        let status = rig.finished(&id).await;
        assert_eq!(status["status"], "failed", "{marker}");
        assert_eq!(status["stop_reason"], "review_policy_violation", "{marker}");
        assert!(
            !rig.workspace.path.join("usage-called").exists(),
            "{marker}"
        );
        let violations = events(&status, "review_policy_violation");
        assert_eq!(violations.len(), 1, "{marker}");
        assert_eq!(
            violations[0].get("tool_call_id").and_then(Value::as_str),
            expected_id,
            "{marker}"
        );
        assert_eq!(violations[0]["tool_kind"], expected_kind, "{marker}");
        assert!(rig.profiles().is_empty());
    }

    let rig = Rig::new(false);
    rig.mark("close-eof");
    let id = rig.send(true).await;
    let status = rig.finished(&id).await;
    assert_eq!(status["status"], "completed", "{status}");
    assert!(events(&status, "review_policy_violation").is_empty());

    let rig = Rig::new(false);
    rig.mark("init-corrupt");
    let id = rig.send(true).await;
    let status = rig.finished(&id).await;
    assert_eq!(status["status"], "failed");
    assert_eq!(status["error"], "review policy unavailable");
    assert!(status.get("stop_reason").is_none());

    let rig = Rig::new(false);
    rig.mark("hang");
    rig.mark("close-corrupt");
    let id = rig.send(true).await;
    tokio::time::timeout(crate::test_watchdog::TEST_WATCHDOG, async {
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
    assert_eq!(status["status"], "cancelled", "{status}");
    assert!(rig.profiles().is_empty());

    let rig = Rig::new(false);
    rig.mark("hang");
    rig.mark("close-corrupt");
    let id = rig
        .call(Request::SendReview {
            session_id: "one".into(),
            message: "hello".into(),
            model: None,
            effort: None,
            timeout_secs: Some(1),
            review_policy: None,
        })
        .await["task_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let status = rig.finished(&id).await;
    assert_eq!(status["status"], "timed_out", "{status}");
    assert!(rig.profiles().is_empty());
}

#[tokio::test]
async fn end_turn_during_cancel_grace_with_unsettled_call_reports_cancelled() {
    let rig = Rig::new(false);
    rig.mark("dangling");
    rig.mark("hang");
    rig.mark("cancel-end-turn");
    let id = rig.send(true).await;
    tokio::time::timeout(crate::test_watchdog::TEST_WATCHDOG, async {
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
    assert_eq!(status["status"], "cancelled", "{status}");
    assert!(events(&status, "review_policy_violation").is_empty());
    assert!(rig.profiles().is_empty());
}

#[tokio::test]
async fn cancel_during_slow_exit_returns_quickly_as_cancelled_and_reaps_child() {
    let rig = Rig::new(false);
    rig.mark("slow-exit-hang");
    let id = rig.send(true).await;
    tokio::time::timeout(crate::test_watchdog::TEST_WATCHDOG, async {
        while !rig.workspace.path.join("exiting").exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let pid = rig.launch()["pid"].as_i64().unwrap() as libc::pid_t;
    rig.call(Request::Cancel {
        task_id: id.clone(),
    })
    .await;
    let finished = tokio::time::timeout(Duration::from_secs(3), rig.finished(&id)).await;
    let Ok(status) = finished else {
        rig.bridge.kill_children();
        panic!("cancel during slow exit timed out");
    };
    assert_eq!(status["status"], "cancelled", "{status}");
    assert!(events(&status, "review_policy_violation").is_empty());
    assert_ne!(unsafe { libc::kill(pid, 0) }, 0);
    assert!(rig.profiles().is_empty());
}

#[tokio::test]
async fn shutdown_during_hung_review_creation_returns_quickly() {
    let rig = Rig::new(false);
    rig.mark("hang-create");
    let bridge = rig.bridge.clone();
    let path = rig.workspace.path.clone();
    let dev = rig.workspace.dev;
    let ino = rig.workspace.ino;
    let create =
        tokio::spawn(async move { bridge.request(&path, dev, ino, Request::CreateReview).await });
    tokio::time::timeout(crate::test_watchdog::TEST_WATCHDOG, async {
        while !rig.workspace.path.join("creating").exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let pid = rig.launch()["pid"].as_i64().unwrap() as libc::pid_t;
    rig.bridge.begin_shutdown();
    let done = tokio::time::timeout(Duration::from_secs(3), async {
        let result = create.await.unwrap();
        rig.bridge.closed().await;
        result
    })
    .await;
    let Ok(result) = done else {
        rig.bridge.kill_children();
        panic!("shutdown during hung review creation timed out");
    };
    assert_eq!(result.unwrap_err().to_string(), "service stopping");
    assert_ne!(unsafe { libc::kill(pid, 0) }, 0);
    assert!(rig.profiles().is_empty());
}

#[tokio::test]
async fn request_from_another_session_during_close_does_not_settle_a_review_call() {
    let rig = Rig::new(false);
    rig.mark("dangling");
    rig.mark("close-other-session");
    let id = rig.send(true).await;
    let status = rig.finished(&id).await;
    assert_eq!(status["status"], "failed", "{status}");
    let violations = events(&status, "review_policy_violation");
    assert_eq!(violations.len(), 1);
    assert_eq!(violations[0]["tool_call_id"], "w");
}

#[tokio::test]
async fn permission_request_during_session_new_fails_review_creation() {
    let rig = Rig::new(false);
    rig.mark("setup-request");
    let error = rig.try_call(Request::CreateReview).await.unwrap_err();
    assert_eq!(error.to_string(), "review policy unavailable");
    assert!(rig.profiles().is_empty());
}

#[tokio::test]
async fn violation_during_close_followed_by_cancel_while_reaping_keeps_violation() {
    let rig = Rig::new(false);
    rig.mark("late-close");
    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel();
    *crate::agy::acp::REAP_GATE.lock().unwrap() = Some((entered_tx, release_rx));
    let id = rig.send(true).await;
    tokio::time::timeout(crate::test_watchdog::TEST_WATCHDOG, entered_rx)
        .await
        .unwrap()
        .unwrap();
    rig.call(Request::Cancel {
        task_id: id.clone(),
    })
    .await;
    let _ = release_tx.send(());
    let status = rig.finished(&id).await;
    assert_eq!(status["status"], "failed", "{status}");
    assert_eq!(status["stop_reason"], "review_policy_violation", "{status}");
    let violations = events(&status, "review_policy_violation");
    assert_eq!(violations.len(), 1, "{status}");
    assert_eq!(violations[0]["tool_call_id"], "w");
    assert_eq!(violations[0]["tool_kind"], "edit");
    assert!(rig.profiles().is_empty());

    let rig = Rig::new(false);
    rig.mark("late-close");
    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel();
    *crate::agy::acp::REAP_GATE.lock().unwrap() = Some((entered_tx, release_rx));
    let bridge = rig.bridge.clone();
    let path = rig.workspace.path.clone();
    let dev = rig.workspace.dev;
    let ino = rig.workspace.ino;
    let create =
        tokio::spawn(async move { bridge.request(&path, dev, ino, Request::CreateReview).await });
    tokio::time::timeout(crate::test_watchdog::TEST_WATCHDOG, entered_rx)
        .await
        .unwrap()
        .unwrap();
    rig.bridge.begin_shutdown();
    let _ = release_tx.send(());
    let error = create.await.unwrap().unwrap_err();
    assert_eq!(error.to_string(), "review policy unavailable");
    rig.bridge.closed().await;
    assert!(rig.profiles().is_empty());
}

#[tokio::test]
async fn expired_deadline_during_verify_review_times_out_without_sending_prompt() {
    let rig = Rig::new(false);
    rig.mark("hang");
    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
    let (_release_tx, release_rx) = tokio::sync::oneshot::channel();
    *crate::agy::review_launch::VERIFY_GATE.lock().unwrap() = Some((entered_tx, release_rx));
    let id = rig
        .call(Request::SendReview {
            session_id: "one".into(),
            message: "hello".into(),
            model: None,
            effort: None,
            timeout_secs: Some(1),
            review_policy: None,
        })
        .await["task_id"]
        .as_str()
        .unwrap()
        .to_owned();
    tokio::time::timeout(crate::test_watchdog::TEST_WATCHDOG, entered_rx)
        .await
        .unwrap()
        .unwrap();
    let finished = tokio::time::timeout(Duration::from_secs(3), rig.finished(&id)).await;
    let Ok(status) = finished else {
        rig.bridge.kill_children();
        panic!("verify_review did not stop on expired turn deadline");
    };
    assert_eq!(status["status"], "timed_out", "{status}");
    assert!(events(&status, "review_policy_violation").is_empty());
    assert!(!rig.workspace.path.join("prompting").exists());
    assert!(rig.profiles().is_empty());
}
