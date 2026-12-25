use super::*;
use std::os::unix::fs::PermissionsExt;

async fn check(request: Value, review: bool, expected_outcome: &str, expected_reason: &str) {
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("peer");
    std::fs::write(
        dir.path().join("request"),
        serde_json::to_vec(&request).unwrap(),
    )
    .unwrap();
    std::fs::write(&program, r##"#!/usr/bin/python3
import json, sys
prompt = json.loads(sys.stdin.readline())
with open('request') as f: request = json.load(f)
print(json.dumps({'jsonrpc':'2.0','id':42,'method':'session/request_permission','params':request}), flush=True)
sys.stdin.readline()
print(json.dumps({'jsonrpc':'2.0','id':prompt['id'],'result':{'stopReason':'end_turn'}}), flush=True)
"##).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut client =
        acp::Client::start(&program, &std::fs::File::open(dir.path()).unwrap(), review).unwrap();
    let task = hub::Task::new("s".into(), false);
    run(
        &mut client,
        &task,
        "s",
        "hello",
        Duration::from_secs(5),
        review,
        false,
    )
    .await
    .unwrap();
    let status = task.status("id", None).unwrap();
    let events: Vec<_> = status["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|event| event["kind"] == "permission_resolved")
        .collect();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["outcome"], expected_outcome);
    assert_eq!(events[0]["reason"], expected_reason);
    client.stop().await.unwrap();
}

fn request() -> Value {
    json!({"sessionId":"s","toolCall":{"toolCallId":"c","rawInput":{}},"options":[{"kind":"allow_once","optionId":"yes"},{"kind":"reject_once","optionId":"no"}]})
}

#[tokio::test]
async fn unknown_tool() {
    let mut r = request();
    r["toolCall"] = json!({});
    check(r, true, "rejected", "unknown_tool").await;
}
#[tokio::test]
async fn invalid_options() {
    let mut r = request();
    r["options"] = json!([{"kind":"allow_once"}]);
    check(r, true, "cancelled", "invalid_options").await;
}
#[tokio::test]
async fn no_allow_option() {
    let mut r = request();
    r["options"] = json!([{"kind":"reject_once","optionId":"no"}]);
    check(r, true, "rejected", "no_allow_option").await;
}
#[tokio::test]
async fn missing_details() {
    let mut r = request();
    r["toolCall"] = json!({"toolCallId":"c"});
    check(r, true, "rejected", "missing_details").await;
}
#[tokio::test]
async fn sandbox_bypass() {
    let mut r = request();
    r["toolCall"]["rawInput"] = json!({"nested":{"BypassSandbox":true}});
    check(r, true, "rejected", "sandbox_bypass").await;
}
#[tokio::test]
async fn too_large() {
    let mut r = request();
    r["toolCall"]["rawInput"] = json!({"data":"x".repeat(65537)});
    check(r, true, "rejected", "too_large").await;
}
#[tokio::test]
async fn no_reject_option() {
    let mut r = request();
    r["options"] = json!([{"kind":"allow_once","optionId":"yes"}]);
    check(r, true, "cancelled", "no_reject_option").await;
}
#[tokio::test]
async fn invalid_options_precede_missing_details() {
    let mut r = request();
    r["toolCall"] = json!({"toolCallId":"c"});
    r["options"] = json!([{"kind":"allow_once"}]);
    check(r, true, "cancelled", "invalid_options").await;
}

#[tokio::test]
async fn grace_requests_record_expired_only_for_current_session() {
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("peer");
    std::fs::write(&program, r##"#!/usr/bin/python3
import json, sys
prompt = json.loads(sys.stdin.readline())
sys.stdin.readline()
for session in ['other','s']:
    print(json.dumps({'jsonrpc':'2.0','id':42,'method':'session/request_permission','params':{'sessionId':session}}),flush=True)
    while True:
        reply = json.loads(sys.stdin.readline())
        if reply.get('id') == 42: break
print(json.dumps({'jsonrpc':'2.0','id':prompt['id'],'result':{'stopReason':'cancelled'}}),flush=True)
"##).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut client =
        acp::Client::start(&program, &std::fs::File::open(dir.path()).unwrap(), false).unwrap();
    let task = hub::Task::new("s".into(), false);
    run(
        &mut client,
        &task,
        "s",
        "hello",
        Duration::from_millis(100),
        false,
        false,
    )
    .await
    .unwrap();
    let status = task.status("id", None).unwrap();
    let events = status["events"].as_array().unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["kind"], "permission_resolved");
    assert_eq!(events[0]["outcome"], "cancelled");
    assert_eq!(events[0]["reason"], "expired");
    client.stop().await.unwrap();
}

#[tokio::test]
async fn pending_permission_causes_busy() {
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("peer");
    std::fs::write(&program, r##"#!/usr/bin/python3
import json, sys
prompt = json.loads(sys.stdin.readline())
params = {'sessionId':'s','toolCall':{'toolCallId':'c','rawInput':{}},'options':[{'kind':'allow_once','optionId':'yes'},{'kind':'reject_once','optionId':'no'}]}
for ident in [42,43]:
    print(json.dumps({'jsonrpc':'2.0','id':ident,'method':'session/request_permission','params':params}),flush=True)
sys.stdin.readline()
sys.stdin.readline()
print(json.dumps({'jsonrpc':'2.0','id':prompt['id'],'result':{'stopReason':'end_turn'}}),flush=True)
"##).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut client =
        acp::Client::start(&program, &std::fs::File::open(dir.path()).unwrap(), true).unwrap();
    let task = hub::Task::new("s".into(), true);
    let interaction = async {
        let mut changes = task.changed.subscribe();
        loop {
            let status = task.status("id", None).unwrap();
            if status["events"]
                .as_array()
                .unwrap()
                .iter()
                .any(|event| event["reason"] == "busy")
            {
                break;
            }
            changes.changed().await.unwrap();
        }
        let id = task.permissions.lock().unwrap().front().unwrap().id;
        assert!(task.decide_permission(id, true));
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
    result.unwrap();
    let status = task.status("id", None).unwrap();
    let events = status["events"].as_array().unwrap();
    assert!(
        events
            .iter()
            .any(|event| event["outcome"] == "rejected" && event["reason"] == "busy")
    );
    assert!(
        events
            .iter()
            .any(|event| event["outcome"] == "allowed" && event["reason"] == "user")
    );
    client.stop().await.unwrap();
}

#[tokio::test]
async fn cancelled_pending_request_is_recorded() {
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("peer");
    std::fs::write(&program, r##"#!/usr/bin/python3
import json, sys
prompt = json.loads(sys.stdin.readline())
params = {'sessionId':'s','toolCall':{'toolCallId':'c','rawInput':{}},'options':[{'kind':'allow_once','optionId':'yes'},{'kind':'reject_once','optionId':'no'}]}
print(json.dumps({'jsonrpc':'2.0','id':42,'method':'session/request_permission','params':params}),flush=True)
while True:
    frame = json.loads(sys.stdin.readline())
    if frame.get('id') == 42: break
print(json.dumps({'jsonrpc':'2.0','id':prompt['id'],'result':{'stopReason':'cancelled'}}),flush=True)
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
        task.cancel();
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
    result.unwrap();
    let status = task.status("id", None).unwrap();
    let events = status["events"].as_array().unwrap();
    assert!(
        events
            .iter()
            .any(|event| event["outcome"] == "cancelled" && event["reason"] == "cancelled")
    );
    client.stop().await.unwrap();
}

#[test]
fn cached_oversized_and_evicted_calls_remain_unreviewable() {
    let mut cache = ToolCache::default();
    cache.update(&json!({"toolCallId":"large","args":{"data":"x".repeat(65537)}}));
    assert_eq!(
        cache.lost_call(&json!({"toolCall":{"toolCallId":"large"}})),
        Some(true)
    );
    for n in 0..33 {
        cache.update(&json!({"toolCallId":format!("c{n}"),"rawInput":{}}));
    }
    assert_eq!(
        cache.lost_call(&json!({"toolCall":{"toolCallId":"c0"}})),
        Some(true)
    );
}

#[test]
fn cache_detects_input_conflicts_before_sandbox() {
    let mut cache = ToolCache::default();
    cache.update(&json!({"toolCallId":"c","rawInput":{"BypassSandbox":true},"args":{"x":1}}));
    let request = json!({"toolCall":{"toolCallId":"c","rawInput":{},"args":{"x":2}}});
    assert!(!cache.complete(&request));
    assert!(cache.unsafe_call(&request));
}

#[test]
fn args_sandbox_bypass_is_remembered() {
    let mut cache = ToolCache::default();
    cache.update(&json!({"toolCallId":"c","args":{"nested":{"BypassSandbox":true}}}));
    assert!(cache.unsafe_call(&json!({"toolCall":{"toolCallId":"c","rawInput":{}}})));
}

#[test]
fn cancelled_task_cannot_open_permission() {
    let task = hub::Task::new("s".into(), true);
    task.cancel();
    assert!(matches!(
        task.open_permission("action".into(), Instant::now()),
        Err(Reason::Cancelled)
    ));
}

#[tokio::test]
async fn closed_upstream_resolves_pending_permission_once() {
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("peer");
    std::fs::write(&program, r##"#!/usr/bin/python3
import json, sys, os, time
json.loads(sys.stdin.readline())
p = {'sessionId':'s','toolCall':{'toolCallId':'c','rawInput':{}},'options':[{'kind':'allow_once','optionId':'yes'},{'kind':'reject_once','optionId':'no'}]}
print(json.dumps({'jsonrpc':'2.0','id':42,'method':'session/request_permission','params':p}),flush=True)
while not os.path.exists('ready'): time.sleep(0.005)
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
    let events: Vec<_> = status["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|event| event["kind"] == "permission_resolved")
        .collect();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["outcome"], "cancelled");
    assert_eq!(events[0]["reason"], "cancelled");
    assert!(task.permissions.lock().unwrap().is_empty());
    client.stop().await.unwrap();
}

#[tokio::test]
async fn overlapping_request_is_recorded_when_old_reply_fails() {
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("peer");
    std::fs::write(&program, r##"#!/usr/bin/python3
import json, sys, os, time
json.loads(sys.stdin.readline())
options = [{'kind':'allow_once','optionId':'yes'},{'kind':'reject_once','optionId':'no'}]
def ask(i, raw):
    p = {'sessionId':'s','toolCall':{'toolCallId':'c','rawInput':raw},'options':options}
    print(json.dumps({'jsonrpc':'2.0','id':i,'method':'session/request_permission','params':p}),flush=True)
ask(42,{})
while not os.path.exists('ready'): time.sleep(0.005)
os.close(0)
ask(43,{'BypassSandbox':True})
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
    let events: Vec<_> = status["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|event| event["kind"] == "permission_resolved")
        .collect();
    assert_eq!(events.len(), 2);
    assert_eq!(events[0]["reason"], "action_changed");
    assert_eq!(events[1]["outcome"], "cancelled");
    assert_eq!(events[1]["reason"], "cancelled");
    client.stop_immediately().await.unwrap();
}

#[tokio::test]
async fn pending_reply_write_failure_records_one_event() {
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("peer");
    std::fs::write(&program, r##"#!/usr/bin/python3
import json, sys, os, time
json.loads(sys.stdin.readline())
p = {'sessionId':'s','toolCall':{'toolCallId':'c','rawInput':{}},'options':[{'kind':'allow_once','optionId':'yes'},{'kind':'reject_once','optionId':'no'}]}
print(json.dumps({'jsonrpc':'2.0','id':42,'method':'session/request_permission','params':p}),flush=True)
os.close(0)
with open('closed', 'w'): pass
time.sleep(2)
"##).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut client =
        acp::Client::start(&program, &std::fs::File::open(dir.path()).unwrap(), true).unwrap();
    let task = hub::Task::new("s".into(), true);
    let interaction = async {
        let mut changes = task.changed.subscribe();
        loop {
            let id = task.permissions.lock().unwrap().front().map(|p| p.id);
            if let Some(id) = id {
                while !dir.path().join("closed").exists() {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
                assert!(task.decide_permission(id, false));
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
    let events: Vec<_> = status["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|event| event["kind"] == "permission_resolved")
        .collect();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["outcome"], "rejected");
    assert_eq!(events[0]["reason"], "user");
    client.stop_immediately().await.unwrap();
}

#[tokio::test]
async fn prompt_completion_cleanup_records_event_when_reply_write_fails() {
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("peer");
    std::fs::write(&program, r##"#!/usr/bin/python3
import json, sys, os, time
prompt = json.loads(sys.stdin.readline())
p = {'sessionId':'s','toolCall':{'toolCallId':'c','rawInput':{}},'options':[{'kind':'allow_once','optionId':'yes'},{'kind':'reject_once','optionId':'no'}]}
print(json.dumps({'jsonrpc':'2.0','id':42,'method':'session/request_permission','params':p}),flush=True)
while not os.path.exists('ready'): time.sleep(0.005)
os.close(0)
print(json.dumps({'jsonrpc':'2.0','id':prompt['id'],'result':{'stopReason':'end_turn'}}),flush=True)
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
    assert_eq!(result.unwrap().status, "completed");
    let status = task.status("id", None).unwrap();
    let events: Vec<_> = status["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|event| event["kind"] == "permission_resolved")
        .collect();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["outcome"], "cancelled");
    assert_eq!(events[0]["reason"], "cancelled");
    assert!(task.permissions.lock().unwrap().is_empty());
    client.stop_immediately().await.unwrap();
}
