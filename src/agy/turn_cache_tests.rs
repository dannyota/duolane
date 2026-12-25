use super::*;
use std::os::unix::fs::PermissionsExt;

async fn exercise(updates: Vec<Value>, call: Value, review: bool, queue: bool, reason: &str) {
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("peer");
    std::fs::write(
        dir.path().join("fixture"),
        serde_json::to_vec(&json!({"updates":updates,"call":call})).unwrap(),
    )
    .unwrap();
    std::fs::write(&program, r##"#!/usr/bin/python3
import json, sys
prompt = json.loads(sys.stdin.readline())
with open('fixture') as f: fixture = json.load(f)
for update in fixture['updates']:
    update['sessionUpdate'] = 'tool_call_update'
    print(json.dumps({'jsonrpc':'2.0','method':'session/update','params':{'sessionId':'s','update':update}}),flush=True)
params = {'sessionId':'s','toolCall':fixture['call'],'options':[{'kind':'allow_once','optionId':'yes'},{'kind':'reject_once','optionId':'no'}]}
print(json.dumps({'jsonrpc':'2.0','id':42,'method':'session/request_permission','params':params}),flush=True)
sys.stdin.readline()
print(json.dumps({'jsonrpc':'2.0','id':prompt['id'],'result':{'stopReason':'end_turn'}}),flush=True)
"##).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut client =
        acp::Client::start(&program, &std::fs::File::open(dir.path()).unwrap(), review).unwrap();
    let task = hub::Task::new("s".into(), review);
    let interaction = async {
        if queue {
            let mut changes = task.changed.subscribe();
            loop {
                let id = task.permissions.lock().unwrap().front().map(|p| p.id);
                if let Some(id) = id {
                    assert!(task.decide_permission(id, true));
                    break;
                }
                changes.changed().await.unwrap();
            }
        }
    };
    let (result, ()) = tokio::time::timeout(crate::test_watchdog::TEST_WATCHDOG, async {
        tokio::join!(
            run(
                &mut client,
                &task,
                "s",
                "hello",
                Duration::from_secs(8),
                review,
                false
            ),
            interaction
        )
    })
    .await
    .unwrap();
    result.unwrap();
    let status = task.status("id", None).unwrap();
    let events = status["events"].as_array().unwrap();
    assert_eq!(
        events
            .iter()
            .filter(|event| event["kind"] == "permission_waiting")
            .count(),
        usize::from(queue)
    );
    assert!(
        events
            .iter()
            .any(|event| event["kind"] == "permission_resolved"
                && event["reason"] == reason
                && event["outcome"] == if queue { "allowed" } else { "rejected" })
    );
    client.stop().await.unwrap();
}

#[tokio::test]
async fn review_bound_applies_after_merge_and_duplicate_args_removed() {
    for size in [65536, 65537] {
        let mut call = json!({"toolCallId":"c","rawInput":{"data":""}});
        let mut merged = call.clone();
        merged["title"] = json!("Read");
        let base = permissions::display_action(&merged).unwrap().0.len();
        call["rawInput"]["data"] = json!("x".repeat(size - base));
        call["args"] = call["rawInput"].clone();
        merged = call.clone();
        merged["title"] = json!("Read");
        assert_eq!(permissions::display_action(&merged).unwrap().0.len(), size);
        exercise(
            vec![json!({"toolCallId":"c","title":"Read"})],
            call,
            true,
            size == 65536,
            if size == 65536 { "user" } else { "too_large" },
        )
        .await;
    }
}

#[tokio::test]
async fn oversized_and_evicted_updates_are_rejected() {
    let call = json!({"toolCallId":"c","rawInput":{}});
    exercise(
        vec![json!({"toolCallId":"c","args":{"data":"x".repeat(65537)}})],
        call.clone(),
        true,
        false,
        "too_large",
    )
    .await;
    let mut updates = vec![json!({"toolCallId":"c","rawInput":{}})];
    updates.extend((0..32).map(|n| json!({"toolCallId":format!("other{n}"),"rawInput":{}})));
    exercise(updates, call, true, false, "too_large").await;
    exercise(
        vec![json!({"toolCallId":"c","rawInput":{"data":"x".repeat(65537)}})],
        json!({"toolCallId":"c"}),
        true,
        false,
        "too_large",
    )
    .await;
    let mut updates = vec![json!({"toolCallId":"c","rawInput":{}})];
    updates.extend((0..32).map(|n| json!({"toolCallId":format!("other{n}"),"rawInput":{}})));
    exercise(updates, json!({"toolCallId":"c"}), true, false, "too_large").await;
}

#[tokio::test]
async fn conflicts_override_sandbox_and_args_bypass_is_rejected() {
    let call = json!({"toolCallId":"c","rawInput":{},"args":{"path":"a"}});
    exercise(
        vec![json!({"toolCallId":"c","rawInput":{"BypassSandbox":true},"args":{"path":"b"}})],
        call.clone(),
        true,
        false,
        "missing_details",
    )
    .await;
    exercise(
        vec![json!({"toolCallId":"c","args":{"path":"b"}})],
        call,
        true,
        false,
        "missing_details",
    )
    .await;
    for review in [false, true] {
        exercise(
            vec![],
            json!({"toolCallId":"c","rawInput":{},"args":{"BypassSandbox":true}}),
            review,
            false,
            "sandbox_bypass",
        )
        .await;
        exercise(
            vec![json!({"toolCallId":"c","args":{"BypassSandbox":true}})],
            json!({"toolCallId":"c","rawInput":{}}),
            review,
            false,
            "sandbox_bypass",
        )
        .await;
    }
}

#[tokio::test]
async fn raw_input_conflict_alone_is_missing_details() {
    exercise(
        vec![json!({"toolCallId":"c","rawInput":{"path":"a"}})],
        json!({"toolCallId":"c","rawInput":{"path":"b"}}),
        true,
        false,
        "missing_details",
    )
    .await;
}

#[tokio::test]
async fn evicted_metadata_update_has_missing_details() {
    let mut updates = vec![json!({"toolCallId":"c","content":[{"type":"text","text":"read"}]})];
    updates.extend((0..32).map(|n| json!({"toolCallId":format!("other{n}"),"rawInput":{}})));
    exercise(
        updates,
        json!({"toolCallId":"c","rawInput":{}}),
        true,
        false,
        "missing_details",
    )
    .await;
}

#[tokio::test]
async fn full_drop_markers_do_not_mark_unknown_ids() {
    let updates: Vec<_> = (0..1057)
        .map(|n| json!({"toolCallId":format!("other{n}"),"rawInput":{}}))
        .collect();
    for review in [false, true] {
        exercise(
            updates.clone(),
            json!({"toolCallId":"unseen","rawInput":{}}),
            review,
            false,
            "missing_details",
        )
        .await;
    }
}

#[tokio::test]
async fn evicted_input_update_has_too_large_reason() {
    let mut updates = vec![json!({"toolCallId":"c","rawInput":{}})];
    updates.extend((0..32).map(|n| json!({"toolCallId":format!("other{n}"),"rawInput":{}})));
    exercise(updates, json!({"toolCallId":"c"}), true, false, "too_large").await;
}

#[tokio::test]
async fn call_without_loss_opens_dialog() {
    exercise(
        vec![json!({"toolCallId":"c","content":[]})],
        json!({"toolCallId":"c","rawInput":{}}),
        true,
        true,
        "user",
    )
    .await;
}

#[tokio::test]
async fn eviction_update_is_recorded_when_reply_fails() {
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("peer");
    std::fs::write(&program, r##"#!/usr/bin/python3
import json, os, sys, time
json.loads(sys.stdin.readline())
def update(ident):
    u = {'sessionUpdate':'tool_call_update','toolCallId':ident,'title':'Read'}
    print(json.dumps({'jsonrpc':'2.0','method':'session/update','params':{'sessionId':'s','update':u}}),flush=True)
update('c')
p = {'sessionId':'s','toolCall':{'toolCallId':'c','rawInput':{}},'options':[{'kind':'allow_once','optionId':'yes'},{'kind':'reject_once','optionId':'no'}]}
print(json.dumps({'jsonrpc':'2.0','id':42,'method':'session/request_permission','params':p}),flush=True)
while not os.path.exists('ready'): time.sleep(0.005)
for n in range(31): update('other'+str(n))
os.close(0)
update('evict')
time.sleep(2)
"##).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut client =
        acp::Client::start(&program, &std::fs::File::open(dir.path()).unwrap(), true).unwrap();
    let task = hub::Task::new("s".into(), true);
    let interaction = async {
        let mut changes = task.changed.subscribe();
        loop {
            if !task.permissions.lock().unwrap().is_empty() {
                break;
            }
            changes.changed().await.unwrap();
        }
        std::fs::write(dir.path().join("ready"), b"").unwrap();
    };
    let (result, ()) = tokio::time::timeout(crate::test_watchdog::TEST_WATCHDOG, async {
        tokio::join!(
            run(
                &mut client,
                &task,
                "s",
                "hello",
                Duration::from_secs(4),
                true,
                false
            ),
            interaction
        )
    })
    .await
    .unwrap();
    assert!(result.is_err());
    let status = task.status("id", None).unwrap();
    let events = status["events"].as_array().unwrap();
    assert_eq!(
        events
            .iter()
            .filter(|event| event["kind"] == "permission_resolved"
                && event["reason"] == "action_changed")
            .count(),
        1
    );
    assert_eq!(
        events
            .iter()
            .filter(|event| event["kind"] == "tool_call_update" && event["tool_call_id"] == "evict")
            .count(),
        1
    );
    client.stop_immediately().await.unwrap();
}

#[tokio::test]
async fn oversized_title_only_update_has_missing_details() {
    exercise(
        vec![json!({"toolCallId":"c","title":"x".repeat(65537)})],
        json!({"toolCallId":"c","rawInput":{}}),
        true,
        false,
        "missing_details",
    )
    .await;
}

#[tokio::test]
async fn non_review_multi_update_uses_latest_action_and_preserves_outcomes() {
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("peer");
    std::fs::write(
        &program,
        r##"#!/usr/bin/python3
import json, sys
prompt = json.loads(sys.stdin.readline())
for u in [
    {'sessionUpdate':'tool_call_update','toolCallId':'c','rawInput':{},'locations':[{'path':'/old'}]},
    {'sessionUpdate':'tool_call_update','toolCallId':'c','rawInput':{'path':'/new'},'locations':[{'path':'/new'}]},
]:
    print(json.dumps({'jsonrpc':'2.0','method':'session/update','params':{'sessionId':'s','update':u}}), flush=True)
p = {'sessionId':'s','toolCall':{'toolCallId':'c','rawInput':{'path':'/new'}},'options':[{'kind':'allow_once','optionId':'yes'},{'kind':'reject_once','optionId':'no'}]}
print(json.dumps({'jsonrpc':'2.0','id':42,'method':'session/request_permission','params':p}), flush=True)
sys.stdin.readline()
print(json.dumps({'jsonrpc':'2.0','id':prompt['id'],'result':{'stopReason':'end_turn'}}), flush=True)
"##,
    )
    .unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut client =
        acp::Client::start(&program, &std::fs::File::open(dir.path()).unwrap(), true).unwrap();
    let task = hub::Task::new("s".into(), true);
    let shown = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
    let shown_out = shown.clone();
    let interaction = async {
        let mut changes = task.changed.subscribe();
        loop {
            let pending = task.permissions.lock().unwrap().front().cloned();
            if let Some(pending) = pending {
                *shown_out.lock().unwrap() = pending.details;
                assert!(task.decide_permission(pending.id, true));
                break;
            }
            changes.changed().await.unwrap();
        }
    };
    let (result, ()) = tokio::time::timeout(crate::test_watchdog::TEST_WATCHDOG, async {
        tokio::join!(
            run(
                &mut client,
                &task,
                "s",
                "hello",
                Duration::from_secs(8),
                true,
                false
            ),
            interaction
        )
    })
    .await
    .unwrap();
    result.unwrap();
    let details: Value = serde_json::from_str(&shown.lock().unwrap()).unwrap();
    assert_eq!(details["rawInput"], json!({"path":"/new"}));
    assert_eq!(details["locations"], json!([{"path":"/new"}]));
    client.stop().await.unwrap();

    let mut client =
        acp::Client::start(&program, &std::fs::File::open(dir.path()).unwrap(), false).unwrap();
    let task = hub::Task::new("s".into(), false);
    run(
        &mut client,
        &task,
        "s",
        "hello",
        Duration::from_secs(8),
        false,
        false,
    )
    .await
    .unwrap();
    let events = task.status("id", None).unwrap()["events"]
        .as_array()
        .unwrap()
        .clone();
    assert!(events.iter().any(|e| e["kind"] == "permission_resolved"
        && e["outcome"] == "allowed"
        && e["reason"] == "automatic"));
    client.stop().await.unwrap();

    exercise(
        vec![
            json!({"toolCallId":"c","rawInput":{"BypassSandbox":true}}),
            json!({"toolCallId":"c","rawInput":{}}),
        ],
        json!({"toolCallId":"c","rawInput":{}}),
        true,
        false,
        "sandbox_bypass",
    )
    .await;

    exercise(
        vec![
            json!({"toolCallId":"c","rawInput":{"path":"/a"}}),
            json!({"toolCallId":"c","rawInput":{"data":"x".repeat(65537)}}),
        ],
        json!({"toolCallId":"c","rawInput":{"path":"/a"}}),
        true,
        false,
        "too_large",
    )
    .await;

    exercise(
        vec![
            json!({"toolCallId":"c","rawInput":{"path":"/a"}}),
            json!({"toolCallId":"c","extra":"x".repeat(65537)}),
        ],
        json!({"toolCallId":"c","rawInput":{"path":"/a"}}),
        true,
        false,
        "too_large",
    )
    .await;
}
