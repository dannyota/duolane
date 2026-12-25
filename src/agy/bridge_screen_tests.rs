use super::super::task::Task;
use super::*;

#[test]
fn empty_screen_reports_process_limit_and_no_events() {
    let bridge = Bridge::new("/unused".into(), false, false);
    let screen = bridge.screen(None);
    assert_eq!(screen.processes_in_use, 0);
    assert_eq!(screen.process_limit, 50);
    assert!(screen.projects.is_empty());
    assert!(screen.tasks.is_empty());
    assert!(screen.selected_events.is_none());
    assert_eq!(screen.pending_count, 0);
    assert!(screen.pending.is_none());
}

#[test]
fn review_remains_unavailable_until_terminal_is_confirmed() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = super::super::local::Workspace::resolve(dir.path()).unwrap();
    let bridge = Bridge::new("/unused".into(), true, false);
    let (hub, _operation) = bridge
        .project(&workspace.path, workspace.dev, workspace.ino)
        .unwrap();
    let task = hub.new_task("session".into());
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(60);
    assert!(task.open_permission("action".into(), deadline).is_err());
    bridge.set_interactive(true);
    assert!(task.open_permission("action".into(), deadline).is_ok());
}

#[test]
fn generation_ignores_a_request_that_arrives_and_leaves_behind_the_head() {
    let bridge = Bridge::new("/unused".into(), true, true);
    let first = Task::new_shared(
        "first".into(),
        true,
        bridge.inner.permissions.clone(),
        "/project".into(),
    );
    let second = Task::new_shared(
        "second".into(),
        true,
        bridge.inner.permissions.clone(),
        "/project".into(),
    );
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(60);
    let (id, _receiver) = first.open_permission("action".into(), deadline).unwrap();
    let before = bridge.screen(None);
    let (other, _receiver) = second.open_permission("action".into(), deadline).unwrap();
    second.clear_permission(other);
    let after = bridge.screen(None);
    assert_eq!(before.pending_count, after.pending_count);
    assert_eq!(after.pending.unwrap().id, id);
    assert_eq!(after.pending_generation, before.pending_generation);
    assert!(first.decide_permission_checked(id, true, Some(before.pending_generation)));
}

#[test]
fn pending_head_and_count_are_read_together() {
    let bridge = Bridge::new("/unused".into(), true, true);
    let task = super::super::task::Task::new_shared(
        "session".into(),
        true,
        bridge.inner.permissions.clone(),
        "/project".into(),
    );
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(60);
    let (id, _receiver) = task.open_permission("action".into(), deadline).unwrap();
    let screen = bridge.screen(None);
    assert_eq!(screen.pending_count, 1);
    let pending = screen.pending.unwrap();
    assert_eq!(pending.id, id);
    assert_eq!(pending.session_id, "session");
    assert_eq!(pending.deadline, deadline.into_std());
    task.clear_permission(id);
    let screen = bridge.screen(None);
    assert_eq!(screen.pending_count, 0);
    assert!(screen.pending.is_none());

    std::thread::scope(|scope| {
        scope.spawn(|| {
            for _ in 0..5000 {
                let (id, _receiver) = task.open_permission("action".into(), deadline).unwrap();
                task.clear_permission(id);
            }
        });
        for _ in 0..5000 {
            let screen = bridge.screen(None);
            assert_eq!(screen.pending_count == 0, screen.pending.is_none());
        }
    });
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn fake_activities_populate_snapshot_and_permission_deadlines() {
    use std::os::unix::fs::PermissionsExt;
    use std::time::{Duration, Instant};
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("fake-agy");
    std::fs::write(&program, r##"#!/usr/bin/python3
import json, os, sys, time
for line in sys.stdin:
    request = json.loads(line)
    method = request.get('method')
    params = request.get('params', {})
    if method == 'initialize':
        result = {'protocolVersion': 1, 'agentCapabilities': {'sessionCapabilities': {'list': {}, 'resume': {}}}}
    elif method == 'session/list':
        if os.path.exists('block-list'):
            open('list-started', 'w').close()
            while os.path.exists('block-list'): time.sleep(0.005)
        result = {'sessions': [{'sessionId': i, 'cwd': os.getcwd(), 'title': 'Title\n\u0085'+i} for i in ['a','b','c','d']]}
    elif method == 'session/resume':
        result = {'title': None, 'configOptions': [{'id':'model','category':'model','currentValue':'original','options':[{'value':'original'},{'value':'new'}]}, {'id':'mode','category':'mode','currentValue':'other','options':[{'value':'default'},{'value':'other'}]}]}
    elif method == 'session/set_config_option':
        if params['configId'] == 'mode':
            print(json.dumps({'jsonrpc':'2.0','id':request['id'],'error':{'code':-32603,'message':'failed'}}), flush=True)
            continue
        result = {'configOptions': [{'id':'model','category':'model','currentValue':'new','options':[{'value':'original'},{'value':'new'}]}]}
    elif method == 'session/prompt':
        prompt_id = request['id']
        session = params['sessionId']
        print(json.dumps({'jsonrpc':'2.0','method':'session/update','params':{'sessionId':session,'update':{'sessionUpdate':'agent_message_chunk','content':{'type':'text','text':'x'*17000}}}}), flush=True)
        print(json.dumps({'jsonrpc':'2.0','method':'session/update','params':{'sessionId':session,'update':{'sessionUpdate':'tool_call','toolCallId':'tool','title':'Line\n\u0085Title','status':'pending','rawInput':{}}}}), flush=True)
        options = [{'kind':'allow_once','optionId':'yes'},{'kind':'reject_once','optionId':'no'}]
        print(json.dumps({'jsonrpc':'2.0','id':99,'method':'session/request_permission','params':{'sessionId':session,'toolCall':{'toolCallId':'tool','rawInput':{}},'options':options}}), flush=True)
        continue
    elif method == 'session/cancel':
        print(json.dumps({'jsonrpc':'2.0','id':prompt_id,'result':{'stopReason':'cancelled'}}), flush=True)
        continue
    else:
        result = {}
    if 'id' in request: print(json.dumps({'jsonrpc':'2.0','id':request['id'],'result':result}), flush=True)
"##).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    let workspace = super::super::local::Workspace::resolve(dir.path()).unwrap();
    let (_home, home) = crate::agy::review_launch::tests::temp_home();
    let bridge = Bridge::new_with_home(program, true, true, Some(home));
    let started = Instant::now();
    let mut ids = Vec::new();
    let mut first_permission = None;
    for session in ["a", "b"] {
        let value = bridge
            .request(
                &workspace.path,
                workspace.dev,
                workspace.ino,
                Request::Send {
                    session_id: session.into(),
                    message: "test".into(),
                    model: None,
                    effort: None,
                    timeout_secs: None,
                },
            )
            .await
            .unwrap();
        ids.push(Uuid::parse_str(value["task_id"].as_str().unwrap()).unwrap());
        tokio::time::timeout(crate::test_watchdog::TEST_WATCHDOG, async {
            while bridge.screen(None).pending_count < ids.len() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        if first_permission.is_none() {
            let snapshot = bridge.screen(None);
            first_permission = Some((snapshot.pending.unwrap().id, snapshot.pending_generation));
        }
    }
    let (first_id, first_generation) = first_permission.unwrap();
    assert_eq!(bridge.screen(None).pending_generation, first_generation);
    assert_eq!(bridge.screen(None).pending.unwrap().id, first_id);
    let screen = tokio::time::timeout(crate::test_watchdog::TEST_WATCHDOG, async {
        loop {
            let screen = bridge.screen(Some(ids[0]));
            if screen.pending_count == 2 {
                break screen;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    let pending = screen.pending.unwrap();
    assert_eq!(pending.session_id, "a");
    assert!(bridge.decide_permission_at(first_id, screen.pending_generation));
    assert_eq!(bridge.screen(None).pending.unwrap().session_id, "b");
    assert!(pending.deadline >= started + Duration::from_secs(60));
    assert!(pending.deadline <= Instant::now() + Duration::from_secs(60));
    let task = screen.tasks.iter().find(|task| task.id == ids[0]).unwrap();
    assert_eq!(task.title.as_deref(), Some("Title\n\u{85}a"));
    assert_eq!(task.model.as_deref(), Some("original"));
    let events = screen.selected_events.unwrap().events;
    let chunks: Vec<_> = events
        .iter()
        .filter(|event| event.event["kind"] == "agent_message_chunk")
        .collect();
    assert_eq!(chunks.len(), 3);
    assert!(
        chunks
            .windows(2)
            .all(|pair| pair[0].received == pair[1].received)
    );
    assert!(
        events
            .iter()
            .any(|event| event.event["title"] == "Line\n\u{85}Title")
    );
    let failed = bridge
        .request(
            &workspace.path,
            workspace.dev,
            workspace.ino,
            Request::Send {
                session_id: "c".into(),
                message: "test".into(),
                model: Some("missing".into()),
                effort: None,
                timeout_secs: None,
            },
        )
        .await
        .unwrap();
    let failed = Uuid::parse_str(failed["task_id"].as_str().unwrap()).unwrap();
    tokio::time::timeout(crate::test_watchdog::TEST_WATCHDOG, async {
        loop {
            let screen = bridge.screen(None);
            if let Some(row) = screen
                .tasks
                .iter()
                .find(|row| row.id == failed && row.status == "failed")
            {
                assert_eq!(row.model, None);
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    let review = bridge
        .request(
            &workspace.path,
            workspace.dev,
            workspace.ino,
            Request::SendReview {
                session_id: "d".into(),
                message: "test".into(),
                model: Some("new".into()),
                effort: None,
                timeout_secs: None,
                review_policy: None,
            },
        )
        .await
        .unwrap();
    let review_id = Uuid::parse_str(review["task_id"].as_str().unwrap()).unwrap();
    tokio::time::timeout(crate::test_watchdog::TEST_WATCHDOG, async {
        loop {
            let screen = bridge.screen(None);
            if let Some(row) = screen
                .tasks
                .iter()
                .find(|row| row.id == review_id && row.status == "failed")
            {
                assert_eq!(row.model, None);
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    let block = dir.path().join("block-list");
    std::fs::write(&block, "").unwrap();
    let worker_bridge = bridge.clone();
    let path = workspace.path.clone();
    let dev = workspace.dev;
    let ino = workspace.ino;
    let worker = tokio::spawn(async move {
        worker_bridge
            .request(&path, dev, ino, Request::List { cursor: None })
            .await
    });
    tokio::time::timeout(crate::test_watchdog::TEST_WATCHDOG, async {
        while !dir.path().join("list-started").exists() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        bridge.cancel_task(Uuid::new_v4()),
        super::super::CancelOutcome::NotFound
    );
    assert_eq!(
        bridge.cancel_task(failed),
        super::super::CancelOutcome::AlreadyFinished
    );
    assert_eq!(
        bridge.cancel_task(ids[0]),
        super::super::CancelOutcome::Requested
    );
    tokio::time::timeout(crate::test_watchdog::TEST_WATCHDOG, async {
        loop {
            let screen = bridge.screen(None);
            if screen
                .tasks
                .iter()
                .any(|task| task.id == ids[0] && task.status == "cancelled")
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        bridge.cancel_task(ids[0]),
        super::super::CancelOutcome::AlreadyFinished
    );
    assert_eq!(bridge.screen(None).processes_in_use, 2);
    std::fs::remove_file(block).unwrap();
    worker.await.unwrap().unwrap();
    bridge.begin_shutdown();
    bridge.closed().await;
}
