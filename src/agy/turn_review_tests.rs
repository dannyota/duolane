use super::*;
use std::os::unix::fs::PermissionsExt;

#[tokio::test]
async fn args_only_update_rejects_pending_approval() {
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("agy");
    std::fs::write(&program, r##"#!/usr/bin/python3
import json, sys, os, time
prompt = json.loads(sys.stdin.readline())
options = [{'kind':'allow_once','optionId':'yes'},{'kind':'reject_once','optionId':'no'}]
call = {'toolCallId':'c','rawInput':{'path':'a'},'args':{'path':'a'}}
print(json.dumps({'jsonrpc':'2.0','id':42,'method':'session/request_permission','params':{'sessionId':'s','toolCall':call,'options':options}}),flush=True)
while not os.path.exists('ready'): time.sleep(0.005)
print(json.dumps({'jsonrpc':'2.0','method':'session/update','params':{'sessionId':'s','update':{'sessionUpdate':'tool_call_update','toolCallId':'c','args':{'path':'b'}}}}),flush=True)
answer = json.loads(sys.stdin.readline())['result']['outcome']
print(json.dumps({'jsonrpc':'2.0','id':prompt['id'],'result':{'stopReason':answer.get('optionId',answer['outcome'])}}),flush=True)
"##).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut client =
        acp::Client::start(&program, &std::fs::File::open(dir.path()).unwrap(), true).unwrap();
    let task = hub::Task::new("s".into(), true);
    let interaction = async {
        let mut changes = task.changed.subscribe();
        let id = loop {
            if let Some(id) = task.permissions.lock().unwrap().front().map(|p| p.id) {
                break id;
            }
            changes.changed().await.unwrap();
        };
        std::fs::write(dir.path().join("ready"), b"").unwrap();
        loop {
            if task.permissions.lock().unwrap().is_empty() {
                break;
            }
            changes.changed().await.unwrap();
        }
        assert!(!task.decide_permission(id, true));
    };
    let (result, ()) = tokio::time::timeout(Duration::from_secs(5), async {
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
    assert_eq!(result.unwrap().stop_reason.as_deref(), Some("no"));
    assert!(
        task.status("id", None).unwrap()["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|event| event["kind"] == "permission_resolved"
                && event["outcome"] == "rejected"
                && event["reason"] == "action_changed")
    );
    client.stop().await.unwrap();
}

#[tokio::test]
async fn review_turn_rejects_without_queuing_in_both_modes() {
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("agy");
    std::fs::write(&program, r##"#!/usr/bin/python3
import json, sys
prompt = json.loads(sys.stdin.readline())
answers = []
for options in [[{'kind':'allow_once','optionId':'yes'},{'kind':'reject_once','optionId':'no'}], [{'kind':'reject_once','optionId':'no'},{'optionId':'bad'}]]:
    print(json.dumps({'jsonrpc':'2.0','id':42,'method':'session/request_permission','params':{'sessionId':'s','toolCall':{'toolCallId':'c','rawInput':{}},'options':options}}), flush=True)
    answer = json.loads(sys.stdin.readline())['result']['outcome']
    answers.append(answer.get('optionId', answer['outcome']))
print(json.dumps({'jsonrpc':'2.0','id':prompt['id'],'result':{'stopReason':','.join(answers)}}),flush=True)
"##).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    for review in [false, true] {
        let mut client =
            acp::Client::start(&program, &std::fs::File::open(dir.path()).unwrap(), review)
                .unwrap();
        let task = hub::Task::new("s".into(), true);
        let outcome = tokio::time::timeout(
            Duration::from_secs(5),
            run(
                &mut client,
                &task,
                "s",
                "hello",
                Duration::from_secs(4),
                review,
                true,
            ),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(outcome.stop_reason.as_deref(), Some("no,cancelled"));
        let status = task.status("id", None).unwrap();
        let events: Vec<_> = status["events"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|event| event["kind"] == "permission_resolved")
            .collect();
        assert_eq!(events.len(), 2);
        assert!(events.iter().all(|event| event["reason"] == "review_turn"));
        assert_eq!(events[0]["outcome"], "rejected");
        assert_eq!(events[1]["outcome"], "cancelled");
        assert!(task.permissions.lock().unwrap().is_empty());
        client.stop().await.unwrap();
    }
}
