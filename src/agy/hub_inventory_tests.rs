use super::*;
use std::os::unix::fs::PermissionsExt;

#[tokio::test]
async fn probes_only_remembered_sessions_and_forgets_confirmed_deletion() {
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("peer");
    std::fs::write(&program, r##"#!/usr/bin/python3
import json, sys
for line in sys.stdin:
    req = json.loads(line)
    method = req['method']
    with open('calls', 'a') as f:
        f.write(method + '\n')
    if method == 'initialize':
        result = {'protocolVersion': 1, 'agentCapabilities': {'loadSession': True, 'sessionCapabilities': {'list': {}, 'resume': {}}}}
    elif method == 'session/list':
        result = {'sessions': [{'sessionId': 'foreign', 'cwd': '/'}]}
    elif method == 'session/load':
        code = -32002 if req['params']['sessionId'] == 'deleted' else -32603
        print(json.dumps({'jsonrpc':'2.0','id':req['id'],'error':{'code':code,'message':'failed'}}), flush=True)
        continue
    elif method == 'session/resume':
        print(json.dumps({'jsonrpc':'2.0','id':req['id'],'error':{'code':-32603,'message':'failed'}}), flush=True)
        continue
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
    hub.remember("foreign");
    hub.remember("deleted");
    hub.remember("alive");
    assert!(
        hub.request(Request::Resume {
            session_id: "foreign".into()
        })
        .await
        .is_err()
    );
    assert_eq!(
        std::fs::read_to_string(dir.path().join("calls"))
            .unwrap()
            .lines()
            .collect::<Vec<_>>(),
        ["initialize", "session/list"]
    );
    std::fs::write(dir.path().join("calls"), "").unwrap();
    let error = hub
        .request(Request::Load {
            session_id: "deleted".into(),
        })
        .await
        .unwrap_err();
    assert_eq!(error.to_string(), super::super::session::DELETED_SESSION);
    assert_eq!(
        std::fs::read_to_string(dir.path().join("calls"))
            .unwrap()
            .lines()
            .collect::<Vec<_>>(),
        ["initialize", "session/list", "session/load"]
    );
    std::fs::write(dir.path().join("calls"), "").unwrap();
    let error = hub
        .request(Request::Resume {
            session_id: "alive".into(),
        })
        .await
        .unwrap_err();
    assert_eq!(
        error
            .downcast_ref::<super::super::acp::AcpError>()
            .unwrap()
            .code,
        -32603
    );
    assert_eq!(
        std::fs::read_to_string(dir.path().join("calls"))
            .unwrap()
            .lines()
            .collect::<Vec<_>>(),
        [
            "initialize",
            "session/list",
            "session/resume",
            "session/load"
        ]
    );
    assert_eq!(hub.records(), VecDeque::from(["alive".into()]));
    hub.shutdown().await;
}

async fn hold_paused_clock() -> (std::sync::mpsc::Sender<()>, tokio::task::JoinHandle<()>) {
    let (release, held) = std::sync::mpsc::channel::<()>();
    let (started, ready) = tokio::sync::oneshot::channel();
    let handle = tokio::task::spawn_blocking(move || {
        let _ = started.send(());
        let _ = held.recv();
    });
    ready.await.unwrap();
    (release, handle)
}

#[tokio::test]
async fn unchanged_inventory_gets_full_operation_deadline() {
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("peer");
    std::fs::write(
        &program,
        r##"#!/usr/bin/python3
import json, os, select, sys
for line in sys.stdin:
    req = json.loads(line)
    if req['method'] == 'initialize':
        result = {'protocolVersion': 1, 'agentCapabilities': {'sessionCapabilities': {'list': {}}}}
    elif req['method'] == 'session/list':
        open('waiting', 'w').close()
        while not os.path.exists('release'):
            if select.select([sys.stdin], [], [], 0.001)[0] and not sys.stdin.read(1):
                open('closed', 'w').close()
                sys.exit(0)
        result = {'sessions': []}
    else: break
    print(json.dumps({'jsonrpc':'2.0','id':req['id'],'result':result}), flush=True)
    if req['method'] == 'session/list':
        sys.stdin.read()
        open('closed', 'w').close()
        break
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
    hub.inner.deadline_ms.store(2000, Ordering::Release);
    for (delay, expected) in [(1900, true), (2100, false)] {
        let _ = std::fs::remove_file(dir.path().join("waiting"));
        let _ = std::fs::remove_file(dir.path().join("release"));
        let _ = std::fs::remove_file(dir.path().join("closed"));
        tokio::time::pause();
        let (clock_release, clock_handle) = hold_paused_clock().await;
        let other = hub.clone();
        let request =
            tokio::spawn(async move { other.request(Request::List { cursor: None }).await });
        let limit = std::time::Instant::now() + crate::test_watchdog::TEST_WATCHDOG;
        while !dir.path().join("waiting").exists() {
            assert!(
                std::time::Instant::now() < limit,
                "waiting marker timed out"
            );
            tokio::task::yield_now().await;
        }
        tokio::time::advance(Duration::from_millis(delay)).await;
        if expected {
            std::fs::write(dir.path().join("release"), "").unwrap();
        }
        let limit = std::time::Instant::now() + crate::test_watchdog::TEST_WATCHDOG;
        while !dir.path().join("closed").exists() {
            assert!(std::time::Instant::now() < limit, "closed marker timed out");
            tokio::task::yield_now().await;
        }
        tokio::time::resume();
        drop(clock_release);
        clock_handle.await.unwrap();
        let result = request.await.unwrap();
        if expected {
            assert!(result.is_ok());
        } else {
            assert_eq!(result.unwrap_err().to_string(), "operation timed out");
        }
    }
    hub.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stalled_workspace_check_keeps_original_open_error() {
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("peer");
    std::fs::write(&program, r##"#!/usr/bin/python3
import json, sys
for line in sys.stdin:
    req = json.loads(line)
    if req['method'] == 'initialize':
        print(json.dumps({'jsonrpc':'2.0','id':req['id'],'result':{'protocolVersion':1,'agentCapabilities':{'loadSession':True,'sessionCapabilities':{'resume':{}}}}}), flush=True)
    elif req['method'] == 'session/resume':
        print(json.dumps({'jsonrpc':'2.0','id':req['id'],'error':{'code':-32603,'message':'failed'}}), flush=True)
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
    let (started_tx, started_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let release_rx = Mutex::new(release_rx);
    *hub.inner.check_hook.lock().unwrap() = Some(Arc::new(move || {
        let _ = started_tx.send(());
        let _ = release_rx.lock().unwrap().recv();
    }));
    hub.remember("target");
    let started = std::time::Instant::now();
    let result = tokio::time::timeout(
        crate::test_watchdog::TEST_WATCHDOG,
        hub.restore_checked(
            &mut conn,
            "target",
            false,
            true,
            tokio::time::Instant::now() + Duration::from_secs(2),
        ),
    )
    .await;
    assert!(started.elapsed() < Duration::from_secs(30));
    assert!(
        started_rx.try_recv().is_ok(),
        "workspace check hook did not run before deadline"
    );
    release_tx.send(()).unwrap();
    conn.client.stop_immediately().await.unwrap();
    let error = result
        .expect("workspace check exceeded probe deadline")
        .unwrap_err();
    assert_eq!(
        error
            .downcast_ref::<super::super::acp::AcpError>()
            .unwrap()
            .code,
        -32603
    );
}

#[tokio::test]
async fn completed_workspace_check_after_deadline_does_not_probe() {
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("peer");
    std::fs::write(&program, r##"#!/usr/bin/python3
import json, sys
for line in sys.stdin:
    req = json.loads(line)
    if req['method'] == 'initialize':
        result = {'protocolVersion':1,'agentCapabilities':{'loadSession':True,'sessionCapabilities':{'resume':{}}}}
    elif req['method'] == 'session/resume':
        print(json.dumps({'jsonrpc':'2.0','id':req['id'],'error':{'code':-32603,'message':'failed'}}), flush=True)
        continue
    elif req['method'] == 'session/load':
        open('probe', 'w').close()
        result = {}
    else: break
    print(json.dumps({'jsonrpc':'2.0','id':req['id'],'result':result}), flush=True)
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
    hub.remember("target");
    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let started_tx = Mutex::new(Some(started_tx));
    let (finished_tx, finished_rx) = std::sync::mpsc::channel();
    *hub.inner.check_hook.lock().unwrap() = Some(Arc::new(move || {
        started_tx.lock().unwrap().take().unwrap().send(()).unwrap();
        std::thread::sleep(Duration::from_millis(2100));
        finished_tx.send(()).unwrap();
    }));
    let other = hub.clone();
    let task = tokio::spawn(async move {
        let result = other
            .restore_checked(
                &mut conn,
                "target",
                false,
                true,
                tokio::time::Instant::now() + Duration::from_secs(2),
            )
            .await;
        conn.client.stop().await.unwrap();
        result
    });
    started_rx.await.unwrap();
    finished_rx.recv().unwrap();
    std::thread::sleep(Duration::from_millis(100));
    let error = task.await.unwrap().unwrap_err();
    assert_eq!(
        error
            .downcast_ref::<super::super::acp::AcpError>()
            .unwrap()
            .code,
        -32603
    );
    assert!(!dir.path().join("probe").exists());
    hub.shutdown().await;
}

#[tokio::test]
async fn concurrent_foreign_discovery_prevents_probe() {
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("peer");
    std::fs::write(&program, r##"#!/usr/bin/python3
import json, os, sys, time
for line in sys.stdin:
    req = json.loads(line)
    method = req['method']
    if method == 'initialize':
        result = {'protocolVersion': 1, 'agentCapabilities': {'loadSession': True, 'sessionCapabilities': {'list': {}, 'resume': {}}}}
    elif method == 'session/list':
        result = {'sessions': [{'sessionId':'target','cwd':'/'}] if os.path.exists('opening') else []}
    elif method == 'session/resume':
        open('opening','w').close()
        while not os.path.exists('release'): time.sleep(0.01)
        print(json.dumps({'jsonrpc':'2.0','id':req['id'],'error':{'code':-32603,'message':'failed'}}), flush=True)
        continue
    elif method == 'session/load':
        open('probe','w').close()
        result = {}
    else: break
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
    hub.remember("target");
    let other = hub.clone();
    let resume = tokio::spawn(async move {
        other
            .request(Request::Resume {
                session_id: "target".into(),
            })
            .await
    });
    tokio::time::timeout(crate::test_watchdog::TEST_WATCHDOG, async {
        while !dir.path().join("opening").exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    hub.request(Request::List { cursor: None }).await.unwrap();
    std::fs::write(dir.path().join("release"), "").unwrap();
    assert!(resume.await.unwrap().is_err());
    assert!(!dir.path().join("probe").exists());
    hub.shutdown().await;
}

#[tokio::test]
async fn inventory_forgets_id_added_during_operation() {
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("peer");
    std::fs::write(
        &program,
        r##"#!/usr/bin/python3
import json, os, sys, time
for line in sys.stdin:
    req = json.loads(line)
    if req['method'] == 'initialize':
        result = {'protocolVersion': 1, 'agentCapabilities': {'sessionCapabilities': {'list': {}}}}
    elif req['method'] == 'session/list':
        if req['params'].get('cursor'):
            open('waiting', 'w').close()
            while not os.path.exists('release'): time.sleep(0.01)
            result = {'sessions': [{'sessionId': 'late', 'cwd': os.getcwd()}]}
        else:
            result = {'sessions': [], 'nextCursor': 'next'}
    else: break
    print(json.dumps({'jsonrpc':'2.0','id':req['id'],'result':result}), flush=True)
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
    hub.remember("empty");
    let other = hub.clone();
    let list = tokio::spawn(async move { other.request(Request::List { cursor: None }).await });
    tokio::time::timeout(crate::test_watchdog::TEST_WATCHDOG, async {
        while !dir.path().join("waiting").exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    hub.remember("late");
    std::fs::write(dir.path().join("release"), "").unwrap();
    list.await.unwrap().unwrap();
    assert_eq!(hub.records(), VecDeque::from(["empty".into()]));
    hub.shutdown().await;
}

#[tokio::test]
async fn list_omits_remembered_id_forgotten_during_pagination() {
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("peer");
    std::fs::write(
        &program,
        r##"#!/usr/bin/python3
import json, os, sys, time
for line in sys.stdin:
    req = json.loads(line)
    if req['method'] == 'initialize':
        result = {'protocolVersion': 1, 'agentCapabilities': {'sessionCapabilities': {'list': {}}}}
    elif req['method'] == 'session/list':
        cursor = req['params'].get('cursor')
        if cursor == 'next':
            open('waiting', 'w').close()
            while not os.path.exists('release'): time.sleep(0.01)
            result = {'sessions': []}
        elif cursor == 'foreign':
            result = {'sessions': [{'sessionId': 'target', 'cwd': '/'}]}
        else:
            result = {'sessions': [], 'nextCursor': 'next'}
    else: break
    print(json.dumps({'jsonrpc':'2.0','id':req['id'],'result':result}), flush=True)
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
    hub.remember("target");
    hub.remember("kept");
    let other = hub.clone();
    let list = tokio::spawn(async move { other.request(Request::List { cursor: None }).await });
    tokio::time::timeout(crate::test_watchdog::TEST_WATCHDOG, async {
        while !dir.path().join("waiting").exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    hub.request(Request::List {
        cursor: Some("foreign".into()),
    })
    .await
    .unwrap();
    std::fs::write(dir.path().join("release"), "").unwrap();
    let result = list.await.unwrap().unwrap();
    let sessions = result["sessions"].as_array().unwrap();
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0]["session_id"], "kept");
    hub.shutdown().await;
}

#[tokio::test]
async fn cancelled_setup_forgets_ids_seen_on_prior_page() {
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("peer");
    std::fs::write(&program, r##"#!/usr/bin/python3
import json, os, sys, time
for line in sys.stdin:
    req = json.loads(line)
    if req['method'] == 'initialize':
        result = {'protocolVersion': 1, 'agentCapabilities': {'sessionCapabilities': {'list': {}, 'resume': {}}}}
    elif req['method'] == 'session/list':
        if req['params'].get('cursor'):
            open('page-two', 'w').close()
            while True: time.sleep(0.01)
        result = {'sessions': [{'sessionId': 'listed', 'cwd': os.getcwd()}], 'nextCursor': 'next'}
    else:
        break
    print(json.dumps({'jsonrpc':'2.0', 'id':req['id'], 'result':result}), flush=True)
"##).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    let cwd = std::fs::canonicalize(dir.path()).unwrap();
    let hub = Hub::new(
        program,
        super::super::local::Workspace::resolve(&cwd).unwrap(),
        false,
    )
    .unwrap();
    hub.remember("listed");
    hub.remember("other");
    let task = hub
        .request(Request::Send {
            session_id: "other".into(),
            message: "test".into(),
            model: None,
            effort: None,
            timeout_secs: None,
        })
        .await
        .unwrap();
    let task_id = task["task_id"].as_str().unwrap();
    tokio::time::timeout(crate::test_watchdog::TEST_WATCHDOG, async {
        while !dir.path().join("page-two").exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    hub.request(Request::Cancel {
        task_id: task_id.into(),
    })
    .await
    .unwrap();
    tokio::time::timeout(crate::test_watchdog::TEST_WATCHDOG, async {
        while hub.find_task(task_id).unwrap().state.lock().unwrap().status == "running" {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(hub.records(), VecDeque::from(["other".into()]));
    hub.shutdown().await;
}
