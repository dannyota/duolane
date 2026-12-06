use super::*;
#[test]
fn rejects_non_utf8_workspace_before_starting() {
    use std::os::unix::ffi::OsStringExt;
    let cwd = PathBuf::from(std::ffi::OsString::from_vec(vec![b'/', 0xff]));
    assert!(super::super::local::Workspace::resolve(&cwd).is_err());
}
#[tokio::test]
async fn remembered_ids_cannot_override_foreign_inventory() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("peer");
    std::fs::write(&program, r##"#!/usr/bin/python3
import json, sys
for line in sys.stdin:
    req = json.loads(line)
    method = req.get('method')
    if method == 'initialize':
        result = {'protocolVersion': 1, 'agentCapabilities': {'sessionCapabilities': {'list': {}, 'resume': {}}}}
    elif method == 'session/list':
        result = {'sessions': [{'sessionId': 'collision', 'cwd': '/'}]}
    elif method == 'session/resume':
        result = {'sessionId': req['params']['sessionId']}
    else:
        break
    print(json.dumps({'jsonrpc':'2.0','id':req['id'],'result':result}), flush=True)
"##).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    let cwd = std::fs::canonicalize(dir.path()).unwrap();
    let hub = Hub::new(
        program,
        super::super::local::Workspace::resolve(&cwd).unwrap(),
        false,
    )
    .unwrap();
    hub.remember("collision");
    hub.remember("empty");
    let list = hub.request(Request::List { cursor: None }).await.unwrap();
    assert_eq!(hub.records(), VecDeque::from(["empty".into()]));
    assert!(
        !list["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["session_id"] == "collision")
    );
    assert!(
        hub.request(Request::Resume {
            session_id: "collision".into()
        })
        .await
        .is_err()
    );
    assert!(
        hub.request(Request::Resume {
            session_id: "empty".into()
        })
        .await
        .is_ok()
    );
    hub.shutdown().await;
}
#[tokio::test]
async fn listed_remembered_session_is_removed_from_registry() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("peer");
    std::fs::write(
        &program,
        r##"#!/usr/bin/python3
import json, os, sys
for line in sys.stdin:
    req = json.loads(line)
    if req['method'] == 'initialize':
        result = {'protocolVersion': 1, 'agentCapabilities': {'sessionCapabilities': {'list': {}}}}
    elif req['method'] == 'session/list':
        result = {'sessions': [{'sessionId': 'listed', 'cwd': os.getcwd(), 'title': 'Listed title'}]}
    else:
        break
    print(json.dumps({'jsonrpc': '2.0', 'id': req['id'], 'result': result}), flush=True)
"##,
    )
    .unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    let cwd = std::fs::canonicalize(dir.path()).unwrap();
    let hub = Hub::new(
        program,
        super::super::local::Workspace::resolve(&cwd).unwrap(),
        false,
    )
    .unwrap();
    hub.remember("listed");
    hub.remember("empty");
    hub.request(Request::List { cursor: None }).await.unwrap();
    assert_eq!(hub.records(), VecDeque::from(["empty".into()]));
    hub.inner.state.lock().unwrap().tasks.insert(
        Uuid::new_v4().to_string(),
        Arc::new(Task::new("listed".into(), false)),
    );
    assert_eq!(hub.screen(None).1[0].title.as_deref(), Some("Listed title"));
    hub.shutdown().await;
}

#[tokio::test]
async fn deleted_remembered_session_is_forgotten_and_empty_session_remains() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("peer");
    std::fs::write(&program, r##"#!/usr/bin/python3
import json, sys
for line in sys.stdin:
    req = json.loads(line)
    method = req['method']
    if method == 'initialize':
        result = {'protocolVersion': 1, 'agentCapabilities': {'loadSession': True, 'sessionCapabilities': {'list': {}, 'resume': {}}}}
    elif method == 'session/list':
        result = {'sessions': []}
    elif method in ('session/resume', 'session/load'):
        if req['params']['sessionId'] == 'deleted':
            code = -32603 if method == 'session/resume' else -32002
            print(json.dumps({'jsonrpc': '2.0', 'id': req['id'], 'error': {'code': code, 'message': 'failed'}}), flush=True)
            continue
        result = {}
    else:
        break
    print(json.dumps({'jsonrpc': '2.0', 'id': req['id'], 'result': result}), flush=True)
"##).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    let cwd = std::fs::canonicalize(dir.path()).unwrap();
    let hub = Hub::new(
        program,
        super::super::local::Workspace::resolve(&cwd).unwrap(),
        false,
    )
    .unwrap();
    hub.remember("deleted");
    hub.remember("empty");
    hub.request(Request::Resume {
        session_id: "empty".into(),
    })
    .await
    .unwrap();
    hub.request(Request::Load {
        session_id: "empty".into(),
    })
    .await
    .unwrap();
    assert_eq!(
        hub.request(Request::Resume {
            session_id: "deleted".into()
        })
        .await
        .unwrap_err()
        .to_string(),
        "session no longer exists in Antigravity; it may have been deleted. List sessions or create a new one."
    );
    assert_eq!(hub.records(), VecDeque::from(["empty".into()]));
    let list = hub.request(Request::List { cursor: None }).await.unwrap();
    assert_eq!(list["sessions"].as_array().unwrap().len(), 1);
    assert_eq!(list["sessions"][0]["session_id"], "empty");
    hub.shutdown().await;
}

#[tokio::test]
async fn stalled_probe_preserves_original_open_error() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("peer");
    std::fs::write(&program, r##"#!/usr/bin/python3
import json, sys, time
for line in sys.stdin:
    req = json.loads(line)
    if req['method'] == 'initialize':
        result = {'protocolVersion': 1, 'agentCapabilities': {'loadSession': True, 'sessionCapabilities': {'resume': {}}}}
        print(json.dumps({'jsonrpc':'2.0','id':req['id'],'result':result}), flush=True)
    elif req['method'] == 'session/resume':
        print(json.dumps({'jsonrpc':'2.0','id':req['id'],'error':{'code':-32603,'message':'failed'}}), flush=True)
    elif req['method'] == 'session/load':
        while True: time.sleep(0.01)
"##).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    let cwd = std::fs::canonicalize(dir.path()).unwrap();
    let hub = Hub::new(
        program.clone(),
        super::super::local::Workspace::resolve(&cwd).unwrap(),
        false,
    )
    .unwrap();
    let mut conn =
        Connection::start(&program, &cwd, &std::fs::File::open(&cwd).unwrap(), false).unwrap();
    conn.initialize().await.unwrap();
    hub.remember("empty");
    let result = hub
        .restore_checked(
            &mut conn,
            "empty",
            false,
            true,
            tokio::time::Instant::now() + Duration::from_millis(1300),
        )
        .await
        .unwrap_err();
    assert_eq!(
        result
            .downcast_ref::<super::super::acp::AcpError>()
            .unwrap()
            .code,
        -32603
    );
    assert!(hub.is_remembered("empty"));
    conn.client.stop_immediately().await.unwrap();
    hub.shutdown().await;
}

#[tokio::test]
async fn workspace_replacement_prevents_probe() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let workspace = dir.path().join("workspace");
    std::fs::create_dir(&workspace).unwrap();
    let program = dir.path().join("peer");
    std::fs::write(&program, r##"#!/usr/bin/python3
import json, os, sys
for line in sys.stdin:
    req = json.loads(line)
    if req['method'] == 'initialize':
        print(json.dumps({'jsonrpc':'2.0','id':req['id'],'result':{'protocolVersion':1,'agentCapabilities':{'loadSession':True,'sessionCapabilities':{'resume':{}}}}}), flush=True)
    elif req['method'] == 'session/resume':
        cwd = os.getcwd()
        os.rename(cwd, cwd + '-old')
        os.mkdir(cwd)
        print(json.dumps({'jsonrpc':'2.0','id':req['id'],'error':{'code':-32603,'message':'failed'}}), flush=True)
    elif req['method'] == 'session/load':
        open('probe', 'w').close()
"##).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    let cwd = std::fs::canonicalize(&workspace).unwrap();
    let hub = Hub::new(
        program.clone(),
        super::super::local::Workspace::resolve(&cwd).unwrap(),
        false,
    )
    .unwrap();
    let mut conn =
        Connection::start(&program, &cwd, &std::fs::File::open(&cwd).unwrap(), false).unwrap();
    conn.initialize().await.unwrap();
    hub.remember("empty");
    let result = hub
        .restore_checked(
            &mut conn,
            "empty",
            false,
            true,
            tokio::time::Instant::now() + Duration::from_secs(5),
        )
        .await
        .unwrap_err();
    assert_eq!(
        result
            .downcast_ref::<super::super::acp::AcpError>()
            .unwrap()
            .code,
        -32603
    );
    assert!(hub.is_remembered("empty"));
    assert!(!dir.path().join("workspace-old/probe").exists());
    conn.client.stop_immediately().await.unwrap();
    hub.shutdown().await;
}

#[tokio::test]
async fn workspace_replacement_is_rejected_before_spawn() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = dir.path().join("workspace");
    std::fs::create_dir(&workspace).unwrap();
    let hub = Hub::new(
        PathBuf::from("/bin/true"),
        super::super::local::Workspace::resolve(&workspace).unwrap(),
        false,
    )
    .unwrap();
    assert!(hub.check_workspace().await.is_ok());
    std::fs::rename(&workspace, dir.path().join("original")).unwrap();
    std::fs::create_dir(&workspace).unwrap();
    assert!(hub.check_workspace().await.is_err());
}
#[tokio::test]
async fn shutdown_cancels_tasks_and_rejects_new_reservations() {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::new(
        dir.path().join("peer"),
        super::super::local::Workspace::resolve(dir.path()).unwrap(),
        true,
    )
    .unwrap();
    let reservation = hub.reserve(Some("session")).unwrap();
    assert!(hub.reserve(Some("session")).is_err());
    hub.begin_shutdown();
    assert!(hub.reserve(None).is_err());
    drop(reservation);
    hub.shutdown().await;
}
#[tokio::test]
async fn closed_waits_for_child_and_reservation() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("agy");
    std::fs::write(&program, r##"#!/usr/bin/python3
import json, os, sys
for line in sys.stdin:
    req = json.loads(line)
    method = req.get('method')
    if method == 'initialize':
        result = {'protocolVersion':1,'agentCapabilities':{'sessionCapabilities':{'list':{},'resume':{},'close':{}}}}
    elif method == 'session/list':
        result = {'sessions':[{'sessionId':'s','cwd':os.getcwd()}]}
    elif method == 'session/resume':
        result = {}
    elif method == 'session/prompt':
        with open('child-pid.tmp', 'w') as f: f.write(str(os.getpid()))
        os.replace('child-pid.tmp', 'child-pid')
        continue
    elif method == 'session/cancel':
        continue
    elif method == 'session/close':
        result = {}
    else:
        continue
    print(json.dumps({'jsonrpc':'2.0','id':req['id'],'result':result}),flush=True)
"##).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    let hub = Hub::new(
        program,
        super::super::local::Workspace::resolve(dir.path()).unwrap(),
        false,
    )
    .unwrap();
    hub.request(Request::Send {
        session_id: "s".into(),
        message: "test".into(),
        model: None,
        effort: None,
        timeout_secs: None,
    })
    .await
    .unwrap();
    let pid_path = dir.path().join("child-pid");
    let pid = tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            if let Some(pid) = std::fs::read_to_string(&pid_path)
                .ok()
                .and_then(|s| s.parse::<libc::pid_t>().ok())
            {
                break pid;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    hub.begin_shutdown();
    assert!(
        tokio::time::timeout(Duration::from_millis(50), hub.closed())
            .await
            .is_err()
    );
    tokio::time::timeout(Duration::from_secs(30), hub.closed())
        .await
        .unwrap();
    assert_ne!(unsafe { libc::kill(pid, 0) }, 0);
}
#[test]
fn event_window_reports_truncation_and_permission_decisions_are_single_use() {
    let task = Task::new("session".into(), true);
    for _ in 0..300 {
        task.append_event("agent_message_chunk", json!({"text":"a".repeat(1024)}));
    }
    let state = task.state.lock().unwrap();
    assert!(state.first_cursor > 0);
    drop(state);
    let (id, receiver) = task
        .open_permission(
            "action".into(),
            tokio::time::Instant::now() + std::time::Duration::from_secs(60),
        )
        .unwrap();
    assert!(task.decide_permission(id, true));
    assert!(!task.decide_permission(id, true));
    assert_eq!(receiver.blocking_recv(), Ok(true));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shutdown_abandons_stalled_workspace_check_and_releases_reservation() {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::new(
        "/unused".into(),
        super::super::local::Workspace::resolve(dir.path()).unwrap(),
        false,
    )
    .unwrap();
    let (started_tx, started_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let release_rx = Mutex::new(release_rx);
    *hub.inner.check_hook.lock().unwrap() = Some(Arc::new(move || {
        let _ = started_tx.send(());
        let _ = release_rx.lock().unwrap().recv();
    }));
    let request_hub = hub.clone();
    let request =
        tokio::spawn(async move { request_hub.request(Request::List { cursor: None }).await });
    tokio::task::spawn_blocking(move || started_rx.recv().unwrap())
        .await
        .unwrap();
    hub.begin_shutdown();
    assert_eq!(
        request.await.unwrap().unwrap_err().to_string(),
        "project directory is not responding"
    );
    tokio::time::timeout(Duration::from_secs(10), hub.closed())
        .await
        .unwrap();
    release_tx.send(()).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancel_during_first_workspace_check_marks_task_cancelled() {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::new(
        "/unused".into(),
        super::super::local::Workspace::resolve(dir.path()).unwrap(),
        false,
    )
    .unwrap();
    let (started_tx, started_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let release_rx = Mutex::new(release_rx);
    *hub.inner.check_hook.lock().unwrap() = Some(Arc::new(move || {
        let _ = started_tx.send(());
        let _ = release_rx.lock().unwrap().recv();
    }));
    let sent = hub
        .request(Request::Send {
            session_id: "s".into(),
            message: "hello".into(),
            model: None,
            effort: None,
            timeout_secs: None,
        })
        .await
        .unwrap();
    tokio::task::spawn_blocking(move || started_rx.recv().unwrap())
        .await
        .unwrap();
    let id = sent["task_id"].as_str().unwrap().to_owned();
    hub.request(Request::Cancel {
        task_id: id.clone(),
    })
    .await
    .unwrap();
    tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            if hub.find_task(&id).unwrap().state.lock().unwrap().status != "running" {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        hub.find_task(&id).unwrap().state.lock().unwrap().status,
        "cancelled"
    );
    release_tx.send(()).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn delayed_spawn_keeps_process_permit_after_timeout() {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::new(
        "/unused".into(),
        super::super::local::Workspace::resolve(dir.path()).unwrap(),
        false,
    )
    .unwrap();
    let (started_tx, started_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let release_rx = Mutex::new(release_rx);
    *hub.inner.spawn_hook.lock().unwrap() = Some(Arc::new(move || {
        let _ = started_tx.send(());
        let _ = release_rx.lock().unwrap().recv();
    }));
    let project_count = Arc::new(AtomicUsize::new(1));
    let operation = Arc::new(super::super::bridge::Operation::for_test(
        project_count.clone(),
    ));
    let reservation = hub
        .reserve_with_operation(Some("session"), Some(operation))
        .unwrap();
    let cloned = hub.clone();
    let worker = tokio::spawn(async move {
        let result = cloned
            .start_connection(
                tokio::time::Instant::now() + Duration::from_millis(100),
                reservation.permit.clone(),
            )
            .await;
        drop(reservation);
        result.is_err()
    });
    tokio::task::spawn_blocking(move || started_rx.recv().unwrap())
        .await
        .unwrap();
    assert!(worker.await.unwrap());
    assert_eq!(hub.inner.processes.load(Ordering::Acquire), 1);
    assert!(hub.reserve(Some("session")).is_err());
    assert!(hub.busy());
    assert_eq!(project_count.load(Ordering::Acquire), 1);
    release_tx.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(30), async {
        while hub.inner.processes.load(Ordering::Acquire) != 0
            || project_count.load(Ordering::Acquire) != 0
        {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(project_count.load(Ordering::Acquire), 0);
    assert!(hub.reserve(Some("session")).is_ok());
}

#[test]
fn finished_status_waits_for_session_reservation_release() {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::new(
        "/unused".into(),
        super::super::local::Workspace::resolve(dir.path()).unwrap(),
        false,
    )
    .unwrap();
    let reservation = hub.reserve(Some("session")).unwrap();
    let task = Arc::new(Task::new("session".into(), false));
    let guard = hub.inner.state.lock().unwrap();
    let worker_task = task.clone();
    let (started, receiver) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        started.send(()).unwrap();
        reservation.finish(&worker_task, "completed", None, None);
    });
    receiver.recv().unwrap();
    std::thread::sleep(Duration::from_millis(100));
    let status = task.status("task", None).unwrap();
    drop(guard);
    worker.join().unwrap();
    assert_eq!(status["status"], "running");
    assert_eq!(task.status("task", None).unwrap()["status"], "completed");
    assert!(hub.reserve(Some("session")).is_ok());
}

#[test]
fn completion_waits_for_last_process_permit_clone() {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::new(
        "/unused".into(),
        super::super::local::Workspace::resolve(dir.path()).unwrap(),
        false,
    )
    .unwrap();
    let reservation = hub.reserve(Some("session")).unwrap();
    let permit = reservation.permit.clone();
    let task = Arc::new(Task::new("session".into(), false));
    reservation.finish(&task, "failed", None, Some("operation failed".into()));
    assert_eq!(task.status("task", None).unwrap()["status"], "running");
    assert!(hub.reserve(Some("session")).is_err());
    drop(permit);
    let status = task.status("task", None).unwrap();
    assert_eq!(status["status"], "failed");
    assert_eq!(status["error"], "operation failed");
    assert!(hub.reserve(Some("session")).is_ok());
}

#[tokio::test]
async fn invalid_effort_is_rejected_as_invalid_request() {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::new(
        "/unused".into(),
        super::super::local::Workspace::resolve(dir.path()).unwrap(),
        false,
    )
    .unwrap();
    for bad in ["".to_owned(), "high\n".to_owned(), "a".repeat(33)] {
        assert_eq!(
            hub.request(Request::Send {
                session_id: "s".into(),
                message: "hello".into(),
                model: None,
                effort: Some(bad.clone()),
                timeout_secs: None,
            })
            .await
            .unwrap_err()
            .to_string(),
            "invalid request"
        );
        assert_eq!(
            hub.request(Request::SendReview {
                session_id: "s".into(),
                message: "hello".into(),
                model: None,
                effort: Some(bad),
                timeout_secs: None,
            })
            .await
            .unwrap_err()
            .to_string(),
            "invalid request"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn status_wait_wakes_on_shutdown() {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::new(
        "/unused".into(),
        super::super::local::Workspace::resolve(dir.path()).unwrap(),
        false,
    )
    .unwrap();
    let task_id = Uuid::new_v4().to_string();
    let task = Arc::new(Task::new("session".into(), false));
    hub.inner
        .state
        .lock()
        .unwrap()
        .tasks
        .insert(task_id.clone(), task);
    let waiter_hub = hub.clone();
    let waiter_id = task_id.clone();
    let waiter = tokio::spawn(async move {
        waiter_hub
            .request(Request::Status {
                task_id: waiter_id,
                cursor: Some(0),
                wait_secs: Some(60),
            })
            .await
    });
    tokio::time::timeout(Duration::from_secs(10), async {
        while hub.inner.stopping.receiver_count() == 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let started = tokio::time::Instant::now();
    hub.begin_shutdown();
    let status = tokio::time::timeout(Duration::from_secs(5), waiter)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(started.elapsed() < Duration::from_secs(5));
    assert_eq!(status["status"], "running");
}
#[tokio::test]
async fn timeout_refusal_comes_from_hub_before_session_lookup() {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::new_shared(
        "/unused".into(),
        super::super::local::Workspace::resolve(dir.path()).unwrap(),
        Arc::new(super::super::registry::RecordStore::default()),
        Arc::new(std::sync::atomic::AtomicBool::new(false)),
        false,
        (
            Arc::new(AtomicUsize::new(0)),
            Arc::new(super::super::children::Children::new()),
            Arc::new(Mutex::new(super::super::task::PermissionQueue::default())),
        ),
        super::super::limits::Limits {
            default: 600,
            max: 1800,
        },
    )
    .unwrap();
    for timeout_secs in [0, 1801] {
        let error = hub
            .request(Request::Send {
                session_id: "missing".into(),
                message: "hello".into(),
                model: None,
                effort: None,
                timeout_secs: Some(timeout_secs),
            })
            .await
            .unwrap_err();
        assert!(error.to_string().contains("1800"));
    }
}
