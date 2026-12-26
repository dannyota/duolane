use super::review_read_tests::{permission_events, write_fake_script};
use super::*;
use std::{
    path::Path,
    sync::{Arc, Mutex},
};

struct Run {
    outcome: Outcome,
    status: Value,
    settled: bool,
    violation: Option<super::super::review_tracker::Violation>,
}

fn read_fields(path: &str) -> Value {
    json!({"name":"read_file","kind":"read","rawInput":{"Path":path},"args":{"Path":path},"locations":[{"path":path}]})
}

fn write_fields(path: &str) -> Value {
    json!({"name":"write_file","kind":"edit","rawInput":{"Content":"x","Path":path},"locations":[{"path":path}]})
}

fn command_fields() -> Value {
    json!({"name":"run_command","kind":"execute","rawInput":{"CommandLine":"ls","WaitMsBeforeAsync":1000,"toolSummary":"ls"}})
}

fn frame(update: &str, id: &str, status: &str, fields: &Value) -> Value {
    let mut payload = fields.clone();
    payload["sessionUpdate"] = json!(update);
    payload["toolCallId"] = json!(id);
    payload["status"] = json!(status);
    json!({"type":"update","payload":payload})
}

fn ask(id: &str, rpc: u64, fields: &Value) -> Value {
    let mut call = fields.clone();
    call["toolCallId"] = json!(id);
    call["status"] = json!("pending");
    json!({"type":"permission","id":rpc,"call":call})
}

fn call(id: &str, fields: &Value, rpc: u64, outcome: &str) -> Vec<Value> {
    vec![
        frame("tool_call", id, "in_progress", fields),
        ask(id, rpc, fields),
        frame("tool_call_update", id, "in_progress", &json!({})),
        frame("tool_call_update", id, outcome, &json!({})),
    ]
}

fn lone(id: &str) -> Value {
    frame(
        "tool_call",
        id,
        "failed",
        &json!({"name":"run_command","kind":"execute","rawOutput":{"output":""}}),
    )
}

async fn run_tracked(workspace: &Path, turns: Vec<Value>, mode_confirmed: bool) -> Run {
    let script_dir = tempfile::tempdir().unwrap();
    let program = write_fake_script(script_dir.path(), &json!({"turns":turns}));
    let mut client = acp::Client::start(
        &program,
        &std::fs::File::open(script_dir.path()).unwrap(),
        true,
    )
    .unwrap()
    .tracked();
    client.bind_session("s");
    if mode_confirmed {
        client.confirm_review_mode("permission-mode");
    }
    let task = hub::Task::new_shared(
        "s".into(),
        false,
        Arc::new(Mutex::new(super::super::task::PermissionQueue::default())),
        workspace.to_path_buf(),
    );
    let outcome = tokio::time::timeout(
        crate::test_watchdog::TEST_WATCHDOG,
        run(
            &mut client,
            &task,
            "s",
            "review this",
            None::<Duration>,
            true,
            true,
        ),
    )
    .await
    .unwrap()
    .unwrap();
    let status = task.status("id", None).unwrap();
    let settled = client.settled();
    let violation = client.violation();
    client.stop_immediately().await.unwrap();
    Run {
        outcome,
        status,
        settled,
        violation,
    }
}

fn continues(status: &Value) -> usize {
    status["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|event| event["kind"] == "review_continue")
        .count()
}

fn workspace() -> (tempfile::TempDir, PathBuf, String) {
    let dir = tempfile::tempdir().unwrap();
    let base = std::fs::canonicalize(dir.path()).unwrap();
    let file = base.join("notes.txt");
    std::fs::write(&file, "notes").unwrap();
    let path = file.to_str().unwrap().to_owned();
    (dir, base, path)
}

#[tokio::test]
async fn granted_read_and_denied_write_complete_after_a_follow_up() {
    let (_dir, base, path) = workspace();
    let mut steps = call("r", &read_fields(&path), 1, "completed");
    steps.extend(call("w", &write_fields(&path), 2, "failed"));
    let run = run_tracked(
        &base,
        vec![
            json!({"stopReason":"end_turn","steps":steps}),
            json!({"steps":[{"type":"text","text":"done"}]}),
        ],
        true,
    )
    .await;
    assert_eq!(run.outcome.status, "completed");
    assert_eq!(run.outcome.stop_reason.as_deref(), Some("end_turn"));
    assert!(run.settled);
    assert_eq!(run.violation, None);
    assert_eq!(continues(&run.status), 1);
    assert_eq!(
        permission_events(&run.status),
        vec![
            ("allowed".into(), "review_read".into()),
            ("rejected".into(), "review_turn".into()),
        ]
    );
}

#[tokio::test]
async fn write_reporting_only_failed_is_a_violation() {
    let (_dir, base, path) = workspace();
    let run = run_tracked(
        &base,
        vec![json!({"stopReason":"end_turn","steps":[frame("tool_call", "w", "failed", &write_fields(&path))]})],
        true,
    )
    .await;
    assert_eq!(run.outcome.status, "failed");
    assert_eq!(
        run.outcome.stop_reason.as_deref(),
        Some("review_policy_violation")
    );
    assert!(run.outcome.quota_candidate.is_none());
    assert_eq!(run.violation.unwrap().kind, "edit");
}

#[tokio::test]
async fn follow_up_follows_a_denied_command_and_two_lone_failures() {
    let (_dir, base, _path) = workspace();
    let mut steps = call("d", &command_fields(), 1, "failed");
    steps.extend([lone("ls"), lone("find")]);
    let run = run_tracked(
        &base,
        vec![
            json!({"stopReason":"end_turn","steps":steps}),
            json!({"steps":[{"type":"text","text":"done"}]}),
        ],
        true,
    )
    .await;
    assert_eq!(run.outcome.status, "completed");
    assert_eq!(continues(&run.status), 1);
    assert!(run.settled);
    assert_eq!(run.violation, None);
}

#[tokio::test]
async fn unsettled_call_blocks_the_follow_up() {
    let (_dir, base, path) = workspace();
    let steps = call("w", &write_fields(&path), 1, "in_progress");
    let run = run_tracked(
        &base,
        vec![json!({"stopReason":"end_turn","steps":steps})],
        true,
    )
    .await;
    assert_eq!(run.outcome.status, "completed");
    assert_eq!(continues(&run.status), 0);
    assert!(!run.settled);
    assert_eq!(run.violation, None);
}

#[tokio::test]
async fn mode_change_after_confirmation_fails_at_once() {
    let (_dir, base, _path) = workspace();
    let update = json!({"type":"update","payload":{"sessionUpdate":"current_mode_update","currentModeId":"bypass"}});
    let run = run_tracked(
        &base,
        vec![json!({"stopReason":"end_turn","steps":[update.clone()]})],
        true,
    )
    .await;
    assert_eq!(run.outcome.status, "failed");
    assert_eq!(
        run.outcome.stop_reason.as_deref(),
        Some("review_policy_violation")
    );
    let violation = run.violation.unwrap();
    assert_eq!((violation.kind, violation.id), ("mode", None));

    let run = run_tracked(
        &base,
        vec![json!({"stopReason":"end_turn","steps":[update]})],
        false,
    )
    .await;
    assert_eq!(run.outcome.status, "completed");
    assert_eq!(run.violation, None);
}

#[tokio::test]
async fn config_update_to_the_confirmed_mode_id_without_a_category_is_a_violation() {
    let (_dir, base, _path) = workspace();
    let update = |id: &str, value: &str, category: Option<&str>| {
        let mut option = json!({"id":id,"currentValue":value});
        if let Some(category) = category {
            option["category"] = json!(category);
        }
        json!({"type":"update","payload":{"sessionUpdate":"config_option_update","configOptions":[option]}})
    };
    for (update, kind) in [
        (update("permission-mode", "auto", None), Some("mode")),
        (update("other", "auto", Some("mode")), Some("mode")),
        (update("permission-mode", "default", None), None),
        (update("other", "auto", None), None),
    ] {
        let run = run_tracked(
            &base,
            vec![json!({"stopReason":"end_turn","steps":[update]})],
            true,
        )
        .await;
        assert_eq!(run.violation.map(|violation| violation.kind), kind);
    }
}

#[tokio::test]
async fn plan_update_and_image_read_with_options_complete_review() {
    let (_dir, base, path) = workspace();
    let image = base.join("diagram.png");
    std::fs::write(&image, b"png").unwrap();
    let image_path = image.to_str().unwrap();
    let plan = |title: &str| {
        let input = json!({"steps": [{"status": "in_progress", "title": title}]});
        json!({
            "name": "update_steps",
            "kind": "other",
            "rawInput": input,
            "args": input,
        })
    };
    let read_input = json!({
        "Path": image_path,
        "ImageOptions": {"MediaResolution": "low"},
    });
    let image_read = json!({
        "name": "read_file",
        "kind": "read",
        "rawInput": read_input,
        "args": read_input,
        "locations": [{"path": image_path}],
    });
    let mut steps = vec![
        frame("tool_call", "plan-1", "in_progress", &plan("Start")),
        frame("tool_call_update", "plan-1", "completed", &json!({})),
    ];
    steps.extend(call("img", &image_read, 1, "completed"));
    steps.push(frame(
        "tool_call",
        "plan-2",
        "completed",
        &plan("Read notes"),
    ));
    steps.extend(call("txt", &read_fields(&path), 2, "completed"));
    steps.push(frame(
        "tool_call",
        "plan-3",
        "in_progress",
        &plan("Wrap up"),
    ));
    steps.push(frame("tool_call_update", "plan-3", "completed", &json!({})));
    steps.push(json!({"type": "text", "text": "looks good"}));
    let run = run_tracked(
        &base,
        vec![json!({"stopReason": "end_turn", "steps": steps})],
        true,
    )
    .await;
    assert_eq!(run.outcome.status, "completed");
    assert_eq!(run.outcome.stop_reason.as_deref(), Some("end_turn"));
    assert!(run.settled);
    assert_eq!(run.violation, None);
    assert_eq!(continues(&run.status), 0);
    assert_eq!(
        permission_events(&run.status),
        vec![
            ("allowed".into(), "review_read".into()),
            ("allowed".into(), "review_read".into()),
        ]
    );
}

#[test]
fn resolve_review_turn_orders_all_event_pairs_and_preserves_unconfirmed() {
    use super::super::review_outcome::{
        ReviewFacts, ReviewRaw, ReviewResolution, resolve_lifecycle, resolve_turn,
    };
    let t0 = Instant::now();
    let t1 = t0 + Duration::from_millis(1);
    let facts = |violation, cancelled, turn_timed_out, setup_timed_out| ReviewFacts {
        violation,
        cancelled,
        turn_timed_out,
        setup_timed_out,
    };
    let done = ReviewRaw::Completed(Some("end_turn".to_owned()));
    let err = ReviewRaw::Error("boom".to_owned());
    let violation = ReviewResolution {
        status: "failed",
        stop_reason: Some("review_policy_violation".to_owned()),
        error: None,
        emit_violation: true,
        keep_quota: false,
    };
    let cancelled = ReviewResolution {
        status: "cancelled",
        stop_reason: None,
        error: None,
        emit_violation: false,
        keep_quota: false,
    };
    let turn_timed_out = ReviewResolution {
        status: "timed_out",
        stop_reason: None,
        error: None,
        emit_violation: false,
        keep_quota: false,
    };
    let setup_timed_out = ReviewResolution {
        status: "failed",
        stop_reason: None,
        error: Some("session setup timed out".to_owned()),
        emit_violation: false,
        keep_quota: false,
    };
    let unconfirmed = ReviewResolution {
        status: "cancellation_unconfirmed",
        stop_reason: None,
        error: None,
        emit_violation: false,
        keep_quota: false,
    };
    for (input, raw, expected) in [
        (
            facts(None, None, None, None),
            done.clone(),
            ReviewResolution {
                status: "completed",
                stop_reason: Some("end_turn".to_owned()),
                error: None,
                emit_violation: false,
                keep_quota: true,
            },
        ),
        (
            facts(None, None, None, None),
            err.clone(),
            ReviewResolution {
                status: "failed",
                stop_reason: None,
                error: Some("boom".to_owned()),
                emit_violation: false,
                keep_quota: false,
            },
        ),
        (
            facts(Some(t0), None, None, None),
            done.clone(),
            violation.clone(),
        ),
        (
            facts(None, Some(t0), None, None),
            done.clone(),
            cancelled.clone(),
        ),
        (
            facts(None, None, Some(t0), None),
            done.clone(),
            turn_timed_out.clone(),
        ),
        (
            facts(None, None, None, Some(t0)),
            err.clone(),
            setup_timed_out.clone(),
        ),
        (
            facts(Some(t0), Some(t1), None, None),
            done.clone(),
            violation.clone(),
        ),
        (
            facts(Some(t1), Some(t0), None, None),
            done.clone(),
            cancelled.clone(),
        ),
        (
            facts(Some(t0), Some(t0), None, None),
            done.clone(),
            violation.clone(),
        ),
        (
            facts(Some(t0), None, Some(t1), None),
            done.clone(),
            violation.clone(),
        ),
        (
            facts(Some(t1), None, Some(t0), None),
            done.clone(),
            turn_timed_out.clone(),
        ),
        (
            facts(Some(t0), None, Some(t0), None),
            done.clone(),
            violation.clone(),
        ),
        (
            facts(Some(t0), None, None, Some(t1)),
            err.clone(),
            violation.clone(),
        ),
        (
            facts(Some(t1), None, None, Some(t0)),
            err.clone(),
            setup_timed_out.clone(),
        ),
        (
            facts(Some(t0), None, None, Some(t0)),
            err.clone(),
            violation.clone(),
        ),
        (
            facts(None, Some(t0), Some(t1), None),
            ReviewRaw::PromptCancelled,
            ReviewResolution {
                stop_reason: Some("cancelled".to_owned()),
                ..cancelled.clone()
            },
        ),
        (
            facts(None, Some(t1), Some(t0), None),
            ReviewRaw::PromptCancelled,
            ReviewResolution {
                stop_reason: Some("cancelled".to_owned()),
                ..turn_timed_out.clone()
            },
        ),
        (
            facts(None, Some(t0), Some(t0), None),
            done.clone(),
            cancelled.clone(),
        ),
        (
            facts(None, Some(t0), None, Some(t1)),
            err.clone(),
            cancelled.clone(),
        ),
        (
            facts(None, Some(t1), None, Some(t0)),
            err.clone(),
            setup_timed_out.clone(),
        ),
        (
            facts(None, Some(t0), None, Some(t0)),
            err.clone(),
            cancelled.clone(),
        ),
        (
            facts(None, None, Some(t0), Some(t1)),
            err.clone(),
            turn_timed_out.clone(),
        ),
        (
            facts(None, None, Some(t1), Some(t0)),
            err.clone(),
            setup_timed_out.clone(),
        ),
        (
            facts(None, None, Some(t0), Some(t0)),
            err.clone(),
            turn_timed_out.clone(),
        ),
        (
            facts(None, Some(t0), None, None),
            ReviewRaw::Unconfirmed,
            unconfirmed.clone(),
        ),
        (
            facts(None, None, Some(t0), None),
            ReviewRaw::Unconfirmed,
            unconfirmed.clone(),
        ),
        (
            facts(Some(t0), Some(t1), None, None),
            ReviewRaw::Unconfirmed,
            violation.clone(),
        ),
        (
            facts(Some(t1), Some(t0), None, None),
            ReviewRaw::Unconfirmed,
            unconfirmed,
        ),
    ] {
        assert_eq!(
            resolve_turn(input, raw.clone(), "session setup timed out"),
            expected,
            "{input:?} {raw:?}"
        );
    }
    for (input, succeeded, fs_waiting, expected) in [
        (
            facts(Some(t0), Some(t1), None, None),
            true,
            false,
            Some("review policy unavailable"),
        ),
        (
            facts(Some(t1), Some(t0), None, None),
            false,
            false,
            Some("service stopping"),
        ),
        (
            facts(Some(t0), Some(t0), None, None),
            false,
            false,
            Some("review policy unavailable"),
        ),
        (
            facts(Some(t0), None, None, Some(t1)),
            false,
            false,
            Some("review policy unavailable"),
        ),
        (
            facts(Some(t1), None, None, Some(t0)),
            false,
            false,
            Some("operation timed out"),
        ),
        (
            facts(Some(t0), None, None, Some(t0)),
            false,
            false,
            Some("review policy unavailable"),
        ),
        (
            facts(None, Some(t0), None, Some(t1)),
            false,
            false,
            Some("service stopping"),
        ),
        (
            facts(None, Some(t1), None, Some(t0)),
            false,
            true,
            Some("project directory is not responding"),
        ),
        (
            facts(None, Some(t0), None, Some(t0)),
            false,
            false,
            Some("service stopping"),
        ),
        (facts(None, Some(t0), None, None), false, false, None),
    ] {
        assert_eq!(
            resolve_lifecycle(input, succeeded, fs_waiting),
            expected,
            "{input:?} succeeded={succeeded} fs_waiting={fs_waiting}"
        );
    }
}
