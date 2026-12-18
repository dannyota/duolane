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
        Duration::from_secs(30),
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
