use super::*;
use std::os::unix::fs::PermissionsExt;

const NOTICE: &str = "⚠ Individual quota reached. Please upgrade your subscription to increase your limits. Resets in 70h23m28s.";
const THIRD_PARTY_NOTICE: &str = "⚠ Third-party quota reached. Please switch to Gemini models or upgrade your subscription to increase your limits. Resets in 1h50m38s.";

async fn check(updates: Vec<Value>, reason: &str, status: &str, expected_reason: &str) {
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("peer");
    std::fs::write(
        dir.path().join("updates"),
        serde_json::to_vec(&updates).unwrap(),
    )
    .unwrap();
    std::fs::write(dir.path().join("reason"), reason).unwrap();
    std::fs::write(&program, r##"#!/usr/bin/python3
import json, sys
prompt = json.loads(sys.stdin.readline())
with open('updates') as f: updates = json.load(f)
with open('reason') as f: reason = f.read()
for update in updates:
    print(json.dumps({'jsonrpc':'2.0','method':'session/update','params':{'sessionId':'s','update':update}}), flush=True)
print(json.dumps({'jsonrpc':'2.0','id':prompt['id'],'result':{'stopReason':reason}}), flush=True)
"##).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut client =
        acp::Client::start(&program, &std::fs::File::open(dir.path()).unwrap(), false).unwrap();
    let task = hub::Task::new("s".into(), false);
    let outcome = run(
        &mut client,
        &task,
        "s",
        "hello",
        Duration::from_secs(5),
        false,
        false,
    )
    .await
    .unwrap();
    assert_eq!(outcome.status, status);
    assert_eq!(outcome.stop_reason.as_deref(), Some(expected_reason));
    if status == "failed" {
        let events = task.status("id", None).unwrap();
        let text: String = events["events"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|event| event["text"].as_str())
            .collect();
        assert!([NOTICE, THIRD_PARTY_NOTICE].contains(&text.trim()));
    }
    client.stop().await.unwrap();
}

fn text(text: &str) -> Value {
    json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":text}})
}

#[tokio::test]
async fn split_quota_notice_fails_and_preserves_text() {
    check(
        vec![
            text("\n⚠ Individual quota reached. "),
            text(
                "Please upgrade your subscription to increase your limits. Resets in 70h23m28s.\n",
            ),
        ],
        "end_turn",
        "failed",
        "quota_exhausted",
    )
    .await;
    check(
        vec![
            text("\n⚠ Third-party quota reached. Please switch to Gemini models or "),
            text("upgrade your subscription to increase your limits. Resets in 1h50m38s.\n"),
        ],
        "end_turn",
        "failed",
        "quota_exhausted",
    )
    .await;
}

#[tokio::test]
async fn ordinary_output_and_nontext_are_not_quota() {
    for updates in [
        vec![text(&format!("The notice says: {NOTICE}"))],
        vec![text(&format!("The notice says: {THIRD_PARTY_NOTICE}"))],
        vec![text(&THIRD_PARTY_NOTICE.replace("1h50m38s", "1h50m"))],
        vec![text("Quota reached is an example.")],
        vec![text(&format!("{}{NOTICE}", " ".repeat(1025)))],
        vec![
            text(NOTICE),
            json!({"sessionUpdate":"agent_message_chunk","content":{"type":"image","data":"x","mimeType":"image/png"}}),
        ],
        vec![
            text(NOTICE),
            json!({"sessionUpdate":"tool_call","toolCallId":"c"}),
        ],
        vec![text(&NOTICE.replace("70h23m28s", "70h23m"))],
    ] {
        check(updates, "end_turn", "completed", "end_turn").await;
    }
    check(vec![text(NOTICE)], "cancelled", "cancelled", "cancelled").await;
    check(vec![text(NOTICE)], "max_tokens", "completed", "max_tokens").await;
}

#[tokio::test]
async fn cancellation_after_notice_remains_cancelled() {
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("peer");
    std::fs::write(dir.path().join("notice"), NOTICE).unwrap();
    std::fs::write(&program, r##"#!/usr/bin/python3
import json, sys
prompt = json.loads(sys.stdin.readline())
with open('notice') as f: notice = f.read()
print(json.dumps({'jsonrpc':'2.0','method':'session/update','params':{'sessionId':'s','update':{'sessionUpdate':'agent_message_chunk','content':{'type':'text','text':notice}}}}), flush=True)
for line in sys.stdin:
    if json.loads(line).get('method') == 'session/cancel':
        print(json.dumps({'jsonrpc':'2.0','id':prompt['id'],'result':{'stopReason':'cancelled'}}), flush=True)
        break
"##).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut client =
        acp::Client::start(&program, &std::fs::File::open(dir.path()).unwrap(), false).unwrap();
    let task = hub::Task::new("s".into(), false);
    let mut changes = task.changed.subscribe();
    let turn = run(
        &mut client,
        &task,
        "s",
        "hello",
        Duration::from_secs(5),
        false,
        false,
    );
    tokio::pin!(turn);
    tokio::select! {
        result = &mut turn => panic!("turn ended before cancellation: {:?}", result.err()),
        result = changes.changed() => result.unwrap(),
    }
    task.cancel();
    let outcome = tokio::time::timeout(Duration::from_secs(5), turn)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(outcome.status, "cancelled");
    assert_eq!(outcome.stop_reason.as_deref(), Some("cancelled"));
}
