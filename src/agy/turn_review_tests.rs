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
            crate::test_watchdog::TEST_WATCHDOG,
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

#[tokio::test]
async fn review_turn_prefixes_notice_and_continues_after_empty_rejection() {
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("agy");
    std::fs::write(&program, r##"#!/usr/bin/python3
import json, os, sys
prompts = []
for i in range(2):
    prompt = json.loads(sys.stdin.readline())
    prompts.append(prompt['params']['prompt'][0]['text'])
    with open('prompts.json.tmp', 'w') as f: json.dump(prompts, f)
    os.replace('prompts.json.tmp', 'prompts.json')
    if i == 0:
        options = [{'kind':'allow_once','optionId':'yes'},{'kind':'reject_once','optionId':'no'}]
        print(json.dumps({'jsonrpc':'2.0','id':42,'method':'session/request_permission','params':{'sessionId':'s','toolCall':{'toolCallId':'c','rawInput':{}},'options':options}}), flush=True)
        sys.stdin.readline()
    else:
        print(json.dumps({'jsonrpc':'2.0','method':'session/update','params':{'sessionId':'s','update':{'sessionUpdate':'agent_message_chunk','content':{'type':'text','text':'final review answer'}}}}), flush=True)
    print(json.dumps({'jsonrpc':'2.0','id':prompt['id'],'result':{'stopReason':'end_turn'}}), flush=True)
"##).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut client =
        acp::Client::start(&program, &std::fs::File::open(dir.path()).unwrap(), true).unwrap();
    let task = hub::Task::new("s".into(), false);
    assert!(
        task.status_options("id", None, false, true)
            .unwrap()
            .get("prompt")
            .is_none()
    );
    let outcome = tokio::time::timeout(
        crate::test_watchdog::TEST_WATCHDOG,
        run(
            &mut client,
            &task,
            "s",
            "check files",
            Duration::from_secs(4),
            false,
            true,
        ),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(outcome.status, "completed");
    assert_eq!(outcome.stop_reason.as_deref(), Some("end_turn"));
    task.finish(outcome.status, outcome.stop_reason, None);
    let status = task.status("id", None).unwrap();
    assert_eq!(status["result"], "final review answer");
    let continues = status["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|event| event["kind"] == "review_continue")
        .count();
    assert_eq!(continues, 1);
    client.stop().await.unwrap();
    let prompts: Vec<String> =
        serde_json::from_str(&std::fs::read_to_string(dir.path().join("prompts.json")).unwrap())
            .unwrap();
    assert_eq!(prompts.len(), 2);
    assert_eq!(prompts[0], review_prompt("check files"));
    assert_eq!(
        task.status_options("id", None, false, true).unwrap()["prompt"],
        prompts[0]
    );
    assert_eq!(prompts[1], review_continue());
}

#[tokio::test]
async fn review_turn_stops_after_two_empty_followups() {
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("agy");
    std::fs::write(&program, r##"#!/usr/bin/python3
import json, os, sys
count = 0
for line in sys.stdin:
    prompt = json.loads(line)
    if prompt.get('method') != 'session/prompt': continue
    count += 1
    with open('count.tmp', 'w') as f: f.write(str(count))
    os.replace('count.tmp', 'count')
    if count > 3: sys.exit(1)
    if count == 1:
        options = [{'kind':'allow_once','optionId':'yes'},{'kind':'reject_once','optionId':'no'}]
        print(json.dumps({'jsonrpc':'2.0','id':42,'method':'session/request_permission','params':{'sessionId':'s','toolCall':{'toolCallId':'c','rawInput':{}},'options':options}}), flush=True)
        sys.stdin.readline()
    print(json.dumps({'jsonrpc':'2.0','id':prompt['id'],'result':{'stopReason':'end_turn'}}), flush=True)
"##).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut client =
        acp::Client::start(&program, &std::fs::File::open(dir.path()).unwrap(), true).unwrap();
    let task = hub::Task::new("s".into(), false);
    let outcome = tokio::time::timeout(
        crate::test_watchdog::TEST_WATCHDOG,
        run(
            &mut client,
            &task,
            "s",
            "check files",
            Duration::from_secs(4),
            false,
            true,
        ),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(outcome.status, "completed");
    assert_eq!(outcome.stop_reason.as_deref(), Some("end_turn"));
    let continues = task.status("id", None).unwrap()["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|event| event["kind"] == "review_continue")
        .count();
    assert_eq!(continues, 2);
    client.stop().await.unwrap();
    assert_eq!(
        std::fs::read_to_string(dir.path().join("count")).unwrap(),
        "3"
    );
}

#[tokio::test]
async fn non_review_turn_gets_no_notice_or_followup() {
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("agy");
    std::fs::write(&program, r##"#!/usr/bin/python3
import json, os, sys
prompts = []
for line in sys.stdin:
    prompt = json.loads(line)
    if prompt.get('method') != 'session/prompt': continue
    prompts.append(prompt['params']['prompt'][0]['text'])
    with open('prompts.json.tmp', 'w') as f: json.dump(prompts, f)
    os.replace('prompts.json.tmp', 'prompts.json')
    if len(prompts) > 1: sys.exit(1)
    options = [{'kind':'allow_once','optionId':'yes'},{'kind':'reject_once','optionId':'no'}]
    print(json.dumps({'jsonrpc':'2.0','id':42,'method':'session/request_permission','params':{'sessionId':'s','toolCall':{'toolCallId':'c','rawInput':{}},'options':options}}), flush=True)
    sys.stdin.readline()
    print(json.dumps({'jsonrpc':'2.0','id':prompt['id'],'result':{'stopReason':'end_turn'}}), flush=True)
"##).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut client =
        acp::Client::start(&program, &std::fs::File::open(dir.path()).unwrap(), true).unwrap();
    let task = hub::Task::new("s".into(), false);
    let outcome = tokio::time::timeout(
        crate::test_watchdog::TEST_WATCHDOG,
        run(
            &mut client,
            &task,
            "s",
            "hello",
            Duration::from_secs(4),
            true,
            false,
        ),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(outcome.status, "completed");
    assert_eq!(outcome.stop_reason.as_deref(), Some("end_turn"));
    assert!(
        !task.status("id", None).unwrap()["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|event| event["kind"] == "review_continue")
    );
    client.stop().await.unwrap();
    let prompts: Vec<String> =
        serde_json::from_str(&std::fs::read_to_string(dir.path().join("prompts.json")).unwrap())
            .unwrap();
    assert_eq!(prompts, ["hello"]);
}

#[tokio::test]
async fn review_turn_without_rejection_gets_no_followup() {
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("agy");
    std::fs::write(&program, r##"#!/usr/bin/python3
import json, os, sys
prompts = []
for line in sys.stdin:
    prompt = json.loads(line)
    if prompt.get('method') != 'session/prompt': continue
    prompts.append(prompt['params']['prompt'][0]['text'])
    with open('prompts.json.tmp', 'w') as f: json.dump(prompts, f)
    os.replace('prompts.json.tmp', 'prompts.json')
    if len(prompts) > 1: sys.exit(1)
    print(json.dumps({'jsonrpc':'2.0','id':prompt['id'],'result':{'stopReason':'end_turn'}}), flush=True)
"##).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut client =
        acp::Client::start(&program, &std::fs::File::open(dir.path()).unwrap(), true).unwrap();
    let task = hub::Task::new("s".into(), false);
    let outcome = tokio::time::timeout(
        crate::test_watchdog::TEST_WATCHDOG,
        run(
            &mut client,
            &task,
            "s",
            "hello",
            Duration::from_secs(4),
            false,
            true,
        ),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(outcome.status, "completed");
    assert_eq!(outcome.stop_reason.as_deref(), Some("end_turn"));
    assert!(
        !task.status("id", None).unwrap()["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|event| event["kind"] == "review_continue")
    );
    client.stop().await.unwrap();
    let prompts: Vec<String> =
        serde_json::from_str(&std::fs::read_to_string(dir.path().join("prompts.json")).unwrap())
            .unwrap();
    assert_eq!(prompts, [review_prompt("hello")]);
}

#[tokio::test]
async fn review_turn_text_after_rejection_suppresses_followup() {
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("agy");
    std::fs::write(&program, r##"#!/usr/bin/python3
import json, os, sys
prompts = []
for line in sys.stdin:
    prompt = json.loads(line)
    if prompt.get('method') != 'session/prompt': continue
    prompts.append(prompt['params']['prompt'][0]['text'])
    with open('prompts.json.tmp', 'w') as f: json.dump(prompts, f)
    os.replace('prompts.json.tmp', 'prompts.json')
    if len(prompts) > 1: sys.exit(1)
    options = [{'kind':'allow_once','optionId':'yes'},{'kind':'reject_once','optionId':'no'}]
    print(json.dumps({'jsonrpc':'2.0','id':42,'method':'session/request_permission','params':{'sessionId':'s','toolCall':{'toolCallId':'c','rawInput':{}},'options':options}}), flush=True)
    sys.stdin.readline()
    print(json.dumps({'jsonrpc':'2.0','method':'session/update','params':{'sessionId':'s','update':{'sessionUpdate':'agent_message_chunk','content':{'type':'text','text':'answered after rejection'}}}}), flush=True)
    print(json.dumps({'jsonrpc':'2.0','id':prompt['id'],'result':{'stopReason':'end_turn'}}), flush=True)
"##).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut client =
        acp::Client::start(&program, &std::fs::File::open(dir.path()).unwrap(), true).unwrap();
    let task = hub::Task::new("s".into(), false);
    let outcome = tokio::time::timeout(
        crate::test_watchdog::TEST_WATCHDOG,
        run(
            &mut client,
            &task,
            "s",
            "hello",
            Duration::from_secs(4),
            false,
            true,
        ),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(outcome.status, "completed");
    task.finish(outcome.status, outcome.stop_reason, None);
    let status = task.status("id", None).unwrap();
    assert_eq!(status["result"], "answered after rejection");
    assert!(
        !status["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["kind"] == "review_continue")
    );
    client.stop().await.unwrap();
    let prompts: Vec<String> =
        serde_json::from_str(&std::fs::read_to_string(dir.path().join("prompts.json")).unwrap())
            .unwrap();
    assert_eq!(prompts.len(), 1);
}

#[tokio::test]
async fn review_turn_preserves_text_before_rejection_and_followup_text() {
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("agy");
    std::fs::write(&program, r##"#!/usr/bin/python3
import json, os, sys
prompts = []
for i in range(2):
    prompt = json.loads(sys.stdin.readline())
    prompts.append(prompt['params']['prompt'][0]['text'])
    with open('prompts.json.tmp', 'w') as f: json.dump(prompts, f)
    os.replace('prompts.json.tmp', 'prompts.json')
    if i == 0:
        print(json.dumps({'jsonrpc':'2.0','method':'session/update','params':{'sessionId':'s','update':{'sessionUpdate':'agent_message_chunk','content':{'type':'text','text':'before '}}}}), flush=True)
        options = [{'kind':'allow_once','optionId':'yes'},{'kind':'reject_once','optionId':'no'}]
        print(json.dumps({'jsonrpc':'2.0','id':42,'method':'session/request_permission','params':{'sessionId':'s','toolCall':{'toolCallId':'c','rawInput':{}},'options':options}}), flush=True)
        sys.stdin.readline()
    else:
        print(json.dumps({'jsonrpc':'2.0','method':'session/update','params':{'sessionId':'s','update':{'sessionUpdate':'agent_message_chunk','content':{'type':'text','text':'after'}}}}), flush=True)
    print(json.dumps({'jsonrpc':'2.0','id':prompt['id'],'result':{'stopReason':'end_turn'}}), flush=True)
"##).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut client =
        acp::Client::start(&program, &std::fs::File::open(dir.path()).unwrap(), true).unwrap();
    let task = hub::Task::new("s".into(), false);
    let outcome = tokio::time::timeout(
        crate::test_watchdog::TEST_WATCHDOG,
        run(
            &mut client,
            &task,
            "s",
            "hello",
            Duration::from_secs(4),
            false,
            true,
        ),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(outcome.status, "completed");
    task.finish(outcome.status, outcome.stop_reason, None);
    let status = task.status("id", None).unwrap();
    assert_eq!(status["result"], "before after");
    assert_eq!(
        status["events"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["kind"] == "review_continue")
            .count(),
        1
    );
    client.stop().await.unwrap();
    let prompts: Vec<String> =
        serde_json::from_str(&std::fs::read_to_string(dir.path().join("prompts.json")).unwrap())
            .unwrap();
    assert_eq!(prompts.len(), 2);
}

#[tokio::test]
async fn review_turn_cancel_and_deadline_stop_followups_without_extending_timeout() {
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("agy");
    std::fs::write(&program, r##"#!/usr/bin/python3
import json, os, sys
open('ready', 'w').close()
count = 0
for line in sys.stdin:
    req = json.loads(line)
    if req.get('method') != 'session/prompt': continue
    count += 1
    with open('count.tmp', 'w') as f: f.write(str(count))
    os.replace('count.tmp', 'count')
    options = [{'kind':'allow_once','optionId':'yes'},{'kind':'reject_once','optionId':'no'}]
    print(json.dumps({'jsonrpc':'2.0','id':42,'method':'session/request_permission','params':{'sessionId':'s','toolCall':{'toolCallId':'c','rawInput':{}},'options':options}}), flush=True)
    sys.stdin.readline()
    for next_line in sys.stdin:
        if json.loads(next_line).get('method') == 'session/cancel':
            break
    print(json.dumps({'jsonrpc':'2.0','id':req['id'],'result':{'stopReason':'end_turn'}}), flush=True)
"##).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut client =
        acp::Client::start(&program, &std::fs::File::open(dir.path()).unwrap(), true).unwrap();
    let task = hub::Task::new("s".into(), false);
    let cancel_after_reject = async {
        let mut changed = task.changed.subscribe();
        loop {
            if task.status("id", None).unwrap()["events"]
                .as_array()
                .unwrap()
                .iter()
                .any(|e| e["kind"] == "permission_resolved")
            {
                task.cancel();
                break;
            }
            changed.changed().await.unwrap();
        }
    };
    let (outcome, ()) = tokio::time::timeout(crate::test_watchdog::TEST_WATCHDOG, async {
        tokio::join!(
            run(
                &mut client,
                &task,
                "s",
                "hello",
                Duration::from_secs(4),
                false,
                true
            ),
            cancel_after_reject
        )
    })
    .await
    .unwrap();
    assert_eq!(outcome.unwrap().status, "cancelled");
    assert!(
        !task.status("id", None).unwrap()["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["kind"] == "review_continue")
    );
    client.stop().await.unwrap();
    assert_eq!(
        std::fs::read_to_string(dir.path().join("count")).unwrap(),
        "1"
    );

    std::fs::remove_file(dir.path().join("count")).unwrap();
    std::fs::remove_file(dir.path().join("ready")).unwrap();
    let mut client =
        acp::Client::start(&program, &std::fs::File::open(dir.path()).unwrap(), true).unwrap();
    tokio::time::timeout(crate::test_watchdog::TEST_WATCHDOG, async {
        while !dir.path().join("ready").exists() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    let task = hub::Task::new("s".into(), false);
    let started = Instant::now();
    let outcome = tokio::time::timeout(
        crate::test_watchdog::TEST_WATCHDOG,
        run(
            &mut client,
            &task,
            "s",
            "hello",
            Duration::from_millis(500),
            false,
            true,
        ),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(outcome.status, "timed_out");
    assert!(started.elapsed() < Duration::from_secs(2));
    assert!(
        !task.status("id", None).unwrap()["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["kind"] == "review_continue")
    );
    client.stop().await.unwrap();
    assert_eq!(
        std::fs::read_to_string(dir.path().join("count")).unwrap(),
        "1"
    );

    std::fs::remove_file(dir.path().join("count")).unwrap();
    let mut client =
        acp::Client::start(&program, &std::fs::File::open(dir.path()).unwrap(), true).unwrap();
    let task = hub::Task::new("s".into(), false);
    let outcome = run(
        &mut client,
        &task,
        "s",
        "hello",
        Duration::ZERO,
        false,
        true,
    )
    .await
    .unwrap();
    assert_eq!(outcome.status, "timed_out");
    client.stop().await.unwrap();
    assert!(!dir.path().join("count").exists());
}

#[tokio::test]
async fn second_review_task_on_same_session_gets_fresh_followup_budget() {
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("agy");
    std::fs::write(&program, r##"#!/usr/bin/python3
import json, os, sys
count = 0
for line in sys.stdin:
    prompt = json.loads(line)
    if prompt.get('method') != 'session/prompt': continue
    count += 1
    with open('count.tmp', 'w') as f: f.write(str(count))
    os.replace('count.tmp', 'count')
    if count in (1, 4):
        options = [{'kind':'allow_once','optionId':'yes'},{'kind':'reject_once','optionId':'no'}]
        print(json.dumps({'jsonrpc':'2.0','id':42,'method':'session/request_permission','params':{'sessionId':'s','toolCall':{'toolCallId':'c','rawInput':{}},'options':options}}), flush=True)
        sys.stdin.readline()
    print(json.dumps({'jsonrpc':'2.0','id':prompt['id'],'result':{'stopReason':'end_turn'}}), flush=True)
"##).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut client =
        acp::Client::start(&program, &std::fs::File::open(dir.path()).unwrap(), true).unwrap();
    for _ in 0..2 {
        let task = hub::Task::new("s".into(), false);
        let outcome = tokio::time::timeout(
            crate::test_watchdog::TEST_WATCHDOG,
            run(
                &mut client,
                &task,
                "s",
                "hello",
                Duration::from_secs(4),
                false,
                true,
            ),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(outcome.status, "completed");
        assert_eq!(
            task.status("id", None).unwrap()["events"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|e| e["kind"] == "review_continue")
                .count(),
            2
        );
    }
    client.stop().await.unwrap();
    assert_eq!(
        std::fs::read_to_string(dir.path().join("count")).unwrap(),
        "6"
    );
}
