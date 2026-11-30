use super::*;
use std::os::unix::fs::PermissionsExt;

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
        assert!(task.permissions.lock().unwrap().is_empty());
        client.stop().await.unwrap();
    }
}
