use super::*;
use std::os::unix::fs::PermissionsExt;

#[tokio::test]
async fn permission_uses_frame_receive_time_for_event_and_deadline() {
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("peer");
    std::fs::write(&program, r##"#!/usr/bin/python3
import json, sys
prompt = json.loads(sys.stdin.readline())
request = {'jsonrpc':'2.0','id':42,'method':'session/request_permission','params':{'sessionId':'s','toolCall':{'toolCallId':'c','rawInput':{}},'options':[{'kind':'allow_once','optionId':'yes'},{'kind':'reject_once','optionId':'no'}]}}
print(json.dumps(request), flush=True)
sys.stdin.readline()
print(json.dumps({'jsonrpc':'2.0','id':prompt['id'],'result':{'stopReason':'end_turn'}}), flush=True)
"##).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut client =
        acp::Client::start(&program, &std::fs::File::open(dir.path()).unwrap(), true).unwrap();
    let task = hub::Task::new("s".into(), true);
    let received = Instant::now() - Duration::from_secs(10);
    let interaction = async {
        let mut changed = task.changed.subscribe();
        loop {
            let entry = { task.permissions.lock().unwrap().front().cloned() };
            if let Some(entry) = entry {
                let state = task.state.lock().unwrap();
                if let Some((_, _, _, event_time)) = state
                    .events
                    .iter()
                    .find(|(_, event, _, _)| event["kind"] == "permission_waiting")
                {
                    assert_eq!(*event_time, received.into_std());
                    assert_eq!(
                        entry.deadline,
                        (received + Duration::from_secs(60)).into_std()
                    );
                    drop(state);
                    assert!(task.decide_permission(entry.id, false));
                    break;
                }
            }
            changed.changed().await.unwrap();
        }
    };
    let (result, ()) = tokio::time::timeout(
        crate::test_watchdog::TEST_WATCHDOG,
        FRAME_CLOCK.scope(received, async {
            tokio::join!(
                run(
                    &mut client,
                    &task,
                    "s",
                    "hello",
                    Duration::from_secs(30),
                    true,
                    false
                ),
                interaction
            )
        }),
    )
    .await
    .unwrap();
    assert_eq!(result.unwrap().status, "completed");
    assert!(
        task.status("id", None).unwrap()["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|event| event["kind"] == "permission_resolved"
                && event["outcome"] == "rejected"
                && event["reason"] == "user")
    );
    client.stop().await.unwrap();
}
