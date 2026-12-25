use super::*;
use serde_json::json;

#[tokio::test]
async fn permission_modes_select_once_or_cancel() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("agy");
    std::fs::write(&program, r##"#!/usr/bin/python3
import json, sys
prompt = json.loads(sys.stdin.readline())
print(json.dumps({'jsonrpc':'2.0','id':42,'method':'session/request_permission','params':{'sessionId':'s','toolCall':{'toolCallId':'c','rawInput':{}},'options':[{'kind':'allow_once','optionId':'yes'},{'kind':'reject_once','optionId':'no'}]}}),flush=True)
answer = json.loads(sys.stdin.readline())['result']['outcome']
print(json.dumps({'jsonrpc':'2.0','id':prompt['id'],'result':{'stopReason':answer.get('optionId',answer['outcome'])}}),flush=True)
"##).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    for (review, expected) in [(false, "yes"), (true, "no")] {
        let mut client =
            acp::Client::start(&program, &std::fs::File::open(dir.path()).unwrap(), review)
                .unwrap();
        let task = hub::Task::new("s".into(), false);
        let result = run(
            &mut client,
            &task,
            "s",
            "hello",
            if review {
                None
            } else {
                Some(Duration::from_secs(5))
            },
            review,
            false,
        )
        .await
        .unwrap();
        assert_eq!(result.stop_reason.as_deref(), Some(expected));
        assert!(
            task.status("id", None).unwrap()["events"]
                .as_array()
                .unwrap()
                .iter()
                .any(|e| e["kind"] == "permission_resolved"
                    && e["outcome"] == if review { "rejected" } else { "allowed" }
                    && e["reason"]
                        == if review {
                            "review_unavailable"
                        } else {
                            "automatic"
                        })
        );
        client.stop().await.unwrap();
    }
}

#[tokio::test]
async fn bypass_mode_rejects_sandbox_escape_from_request_or_cache() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("agy");
    std::fs::write(&program, r##"#!/usr/bin/python3
import json, sys
prompt = json.loads(sys.stdin.readline())
options = [{'kind':'allow_once','optionId':'yes'},{'kind':'reject_once','optionId':'no'}]
answers = []
for i, call in enumerate([{'toolCallId':'a','rawInput':{'BypassSandbox':True}}, {'toolCallId':'b'}, {'toolCallId':'c','rawInput':{}}]):
    if i == 1:
        print(json.dumps({'jsonrpc':'2.0','method':'session/update','params':{'sessionId':'s','update':{'sessionUpdate':'tool_call','toolCallId':'b','rawInput':{'BypassSandbox':True}}}}),flush=True)
    print(json.dumps({'jsonrpc':'2.0','id':42+i,'method':'session/request_permission','params':{'sessionId':'s','toolCall':call,'options':options}}),flush=True)
    answers.append(json.loads(sys.stdin.readline())['result']['outcome'].get('optionId','cancelled'))
print(json.dumps({'jsonrpc':'2.0','id':prompt['id'],'result':{'stopReason':','.join(answers)}}),flush=True)
"##).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut client =
        acp::Client::start(&program, &std::fs::File::open(dir.path()).unwrap(), false).unwrap();
    let task = hub::Task::new("s".into(), false);
    let result = run(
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
    assert_eq!(result.stop_reason.as_deref(), Some("no,no,yes"));
    client.stop().await.unwrap();
}

#[tokio::test]
async fn permission_rejects_unsafe_or_unclassifiable_calls_in_both_modes() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("agy");
    std::fs::write(&program, r##"#!/usr/bin/python3
import json, sys
prompt = json.loads(sys.stdin.readline())
options = [{'kind':'allow_once','optionId':'yes'},{'kind':'reject_once','optionId':'no'}]
def update(call):
    call['sessionUpdate'] = 'tool_call_update'
    print(json.dumps({'jsonrpc':'2.0','method':'session/update','params':{'sessionId':'s','update':call}}),flush=True)
def ask(call, opts=options):
    print(json.dumps({'jsonrpc':'2.0','id':42,'method':'session/request_permission','params':{'sessionId':'s','toolCall':call,'options':opts}}),flush=True)
    result = json.loads(sys.stdin.readline())['result']['outcome']
    return result.get('optionId',result['outcome'])
answers = []
answers.append(ask({'toolCallId':'string','rawInput':{'BypassSandbox':'true'}}))
answers.append(ask({'toolCallId':'nested','rawInput':{'nested':[{'BypassSandbox':True}]}}))
update({'toolCallId':'update','rawInput':{'BypassSandbox':True}})
update({'toolCallId':'update','rawInput':{}})
answers.append(ask({'toolCallId':'update','rawInput':{}}))
update({'toolCallId':'other','rawInput':{}})
answers.append(ask({'toolCallId':'mismatch'}))
answers.append(ask({'toolCallId':'missing'}))
answers.append(ask({'toolCallId':'clean','rawInput':{}}, options + [{'optionId':'broken'}]))
answers.append(ask({'toolCallId':'normal','rawInput':{}}))
print(json.dumps({'jsonrpc':'2.0','id':prompt['id'],'result':{'stopReason':','.join(answers)}}),flush=True)
"##).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    for (review, expected) in [
        (false, "no,no,no,no,no,cancelled,yes"),
        (true, "no,no,no,no,no,cancelled,no"),
    ] {
        let mut client =
            acp::Client::start(&program, &std::fs::File::open(dir.path()).unwrap(), review)
                .unwrap();
        let task = hub::Task::new("s".into(), false);
        let result = run(
            &mut client,
            &task,
            "s",
            "hello",
            Duration::from_secs(10),
            review,
            false,
        )
        .await
        .unwrap();
        assert_eq!(result.stop_reason.as_deref(), Some(expected));
        client.stop().await.unwrap();
    }
}

#[test]
fn bypass_flags_survive_cache_eviction_and_stop_at_capacity() {
    let mut tools = ToolCache::default();
    tools.update(&json!({"toolCallId":"flagged","rawInput":{"BypassSandbox":true}}));
    for id in 0..40 {
        tools.update(&json!({"toolCallId":format!("clean-{id}"),"rawInput":{}}));
    }
    assert!(!tools.classifiable(&json!({"toolCall":{"toolCallId":"flagged","rawInput":{}}})));
    tools.update(
        &json!({"toolCallId":"oversized","rawInput":{"BypassSandbox":true,"data":"x".repeat(600)}}),
    );
    assert!(!tools.classifiable(&json!({"toolCall":{"toolCallId":"oversized","rawInput":{}}})));
    assert!(!tools.classifiable(
        &json!({"toolCallId":"wrong","toolCall":{"toolCallId":"clean-39","rawInput":{}}})
    ));
    assert!(!tools.classifiable(
        &json!({"toolCall":{"toolCallId":"clean-39","rawInput":{"path":"different"}}})
    ));
    assert!(tools.classifiable(
        &json!({"toolCall":{"toolCallId":"false","rawInput":{"BypassSandbox":false}}})
    ));
    for id in 0..1022 {
        tools.update(&json!({"toolCallId":format!("flag-{id}"),"rawInput":{"BypassSandbox":null}}));
    }
    assert!(!tools.classifiable(&json!({"toolCall":{"toolCallId":"new","rawInput":{}}})));
}

#[test]
fn changed_action_invalidates_only_matching_permission() {
    let action = json!({"toolCallId":"one","title":"Read","rawInput":{"path":"a"}});
    assert!(action_changed(
        &action,
        &json!({"toolCallId":"one","rawInput":{"path":"b"}})
    ));
    assert!(action_changed(
        &action,
        &json!({"toolCallId":"one","args":{"path":"changed"}})
    ));
    assert!(!action_changed(
        &action,
        &json!({"toolCallId":"one","status":"completed"})
    ));
    assert!(!action_changed(
        &action,
        &json!({"toolCallId":"other","title":"Write"})
    ));
}

#[test]
fn merges_only_matching_bounded_tool_action() {
    let mut tools = ToolCache::default();
    tools.update(&json!({"toolCallId":"one","title":"Read","rawInput":{"path":"notes.txt"}}));
    let mut request = json!({"toolCall":{"toolCallId":"one"}});
    tools.merge(&mut request);
    assert_eq!(request["toolCall"]["rawInput"]["path"], "notes.txt");
    let mut other = json!({"toolCall":{"toolCallId":"other"}});
    tools.merge(&mut other);
    assert!(other["toolCall"].get("rawInput").is_none());
}
#[tokio::test]
async fn flagged_pending_permission_is_withdrawn_and_clean_approval_works() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("agy");
    std::fs::write(&program, r##"#!/usr/bin/python3
import json, sys, os, time
prompt = json.loads(sys.stdin.readline())
options = [{'kind':'allow_once','optionId':'yes'},{'kind':'reject_once','optionId':'no'}]
def ask(i, call):
    print(json.dumps({'jsonrpc':'2.0','id':i,'method':'session/request_permission','params':{'sessionId':'s','toolCall':call,'options':options}}),flush=True)
ask(42, {'toolCallId':'c','rawInput':{}})
while not os.path.exists('ready'): time.sleep(0.005)
ask(43, {'toolCallId':'c','rawInput':{'BypassSandbox':True}})
answers = {}
for _ in range(2):
    response = json.loads(sys.stdin.readline())
    answers[response['id']] = response['result']['outcome'].get('optionId','cancelled')
ask(44, {'toolCallId':'clean','rawInput':{}})
response = json.loads(sys.stdin.readline())
print(json.dumps({'jsonrpc':'2.0','id':prompt['id'],'result':{'stopReason':answers[42]+','+answers[43]+','+response['result']['outcome'].get('optionId','cancelled')}}),flush=True)
"##).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut client =
        acp::Client::start(&program, &std::fs::File::open(dir.path()).unwrap(), true).unwrap();
    let task = hub::Task::new("s".into(), true);
    let interaction = async {
        let mut changes = task.changed.subscribe();
        let first = loop {
            if let Some(id) = task.permissions.lock().unwrap().front().map(|p| p.id) {
                break id;
            }
            changes.changed().await.unwrap();
        };
        std::fs::write(dir.path().join("ready"), b"").unwrap();
        loop {
            if task
                .permissions
                .lock()
                .unwrap()
                .front()
                .is_some_and(|p| p.id != first)
            {
                break;
            }
            changes.changed().await.unwrap();
        }
        assert!(!task.decide_permission(first, true));
        let clean = task.permissions.lock().unwrap().front().unwrap().id;
        assert!(task.decide_permission(clean, true));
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
    assert_eq!(result.unwrap().stop_reason.as_deref(), Some("no,no,yes"));
    client.stop().await.unwrap();
}

#[tokio::test]
async fn unlimited_turn_waits_until_cancelled() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("agy");
    std::fs::write(&program, r##"#!/usr/bin/python3
import json, sys
prompt = json.loads(sys.stdin.readline())
print(json.dumps({'jsonrpc':'2.0','method':'session/update','params':{'sessionId':'s','update':{'sessionUpdate':'agent_message_chunk','content':{'type':'text','text':'ready'}}}}), flush=True)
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
    let turn = run(&mut client, &task, "s", "hello", None, false, false);
    tokio::pin!(turn);
    tokio::select! {
        result = &mut turn => panic!("turn ended before upstream received prompt: {:?}", result.err()),
        result = changes.changed() => result.unwrap(),
    }
    assert!(
        task.status("id", None).unwrap()["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|event| event["kind"] == "agent_message_chunk")
    );
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(1801)).await;
    assert!(
        std::future::poll_fn(|cx| std::task::Poll::Ready(
            std::future::Future::poll(turn.as_mut(), cx).is_pending()
        ))
        .await
    );
    task.cancel();
    tokio::time::resume();
    let result = tokio::time::timeout(crate::test_watchdog::TEST_WATCHDOG, turn)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(result.status, "cancelled");
}
