use super::{
    review_read_tests::{
        link_worktree, permission_events, read_call, run_fixture, write_fake_script,
    },
    *,
};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};

#[tokio::test]
async fn review_read_reuses_roots_across_followups() {
    let temp = tempfile::tempdir().unwrap();
    let base = std::fs::canonicalize(temp.path()).unwrap();
    let repo = base.join("repo");
    let wt = base.join("wt");
    link_worktree(&repo.join(".git"), "wt", &wt, false);
    let ok_file = wt.join("ok.rs");
    std::fs::write(&ok_file, "ok").unwrap();

    let loads = Arc::new(AtomicUsize::new(0));
    let counter = loads.clone();
    let loader: review_roots::RootLoader = Arc::new(move |w| {
        counter.fetch_add(1, Ordering::AcqRel);
        review_roots::load_roots(w)
    });
    let (outcome, status) = review_roots::TEST_ROOT_LOADER
        .scope(
            loader,
            run_fixture(
                &repo,
                json!({"turns":[
                    {"stopReason":"end_turn","steps":[
                        {"type":"permission","id":1,"call":read_call("c1", &ok_file)},
                        {"type":"permission","id":2,"call":{"toolCallId":"c2","kind":"execute","rawInput":{"cmd":"ls"}}}
                    ]},
                    {"stopReason":"end_turn","steps":[
                        {"type":"permission","id":3,"call":read_call("c3", &ok_file)},
                        {"type":"text","text":"done"}
                    ]}
                ]}),
                false,
                true,
            ),
        )
        .await;
    assert_eq!(outcome.status, "completed");
    assert_eq!(loads.load(Ordering::Acquire), 1);
    assert_eq!(
        permission_events(&status),
        vec![
            ("allowed".into(), "review_read".into()),
            ("rejected".into(), "review_turn".into()),
            ("allowed".into(), "review_read".into()),
        ]
    );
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

#[tokio::test(start_paused = true)]
async fn review_read_slow_load_times_out_and_leaves_task_without_roots() {
    let (clock_release, clock_handle) = hold_paused_clock().await;
    let temp = tempfile::tempdir().unwrap();
    let base = std::fs::canonicalize(temp.path()).unwrap();
    let repo = base.join("repo");
    let wt = base.join("wt");
    link_worktree(&repo.join(".git"), "wt", &wt, false);
    let ok_file = wt.join("ok.rs");
    std::fs::write(&ok_file, "ok").unwrap();

    let script_dir = tempfile::tempdir().unwrap();
    let program = write_fake_script(
        script_dir.path(),
        &json!({"turns":[{"steps":[
            {"type":"permission","id":1,"call":read_call("s1", &ok_file)},
            {"type":"permission","id":2,"call":read_call("s2", &ok_file)}
        ]}]}),
    );
    let mut client = acp::Client::start(
        &program,
        &std::fs::File::open(script_dir.path()).unwrap(),
        true,
    )
    .unwrap();
    let task = hub::Task::new_shared(
        "s".into(),
        false,
        Arc::new(Mutex::new(super::super::task::PermissionQueue::default())),
        repo,
    );
    let loads = Arc::new(AtomicUsize::new(0));
    let (started_tx, started_rx) = std::sync::mpsc::channel::<()>();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let release_rx = Arc::new(Mutex::new(release_rx));
    let loader: review_roots::RootLoader = {
        let loads = loads.clone();
        let release_rx = release_rx.clone();
        Arc::new(move |_| {
            loads.fetch_add(1, Ordering::AcqRel);
            let _ = started_tx.send(());
            let _ = release_rx.lock().unwrap().recv();
            vec![wt.clone()]
        })
    };
    let driver = async {
        tokio::task::spawn_blocking(move || started_rx.recv().unwrap())
            .await
            .unwrap();
        tokio::task::yield_now().await;
        tokio::time::advance(Duration::from_secs(2)).await;
    };
    let (outcome, ()) = review_roots::TEST_ROOT_LOADER
        .scope(loader, async {
            tokio::join!(
                run(
                    &mut client,
                    &task,
                    "s",
                    "hello",
                    Duration::from_secs(10),
                    false,
                    true
                ),
                driver
            )
        })
        .await;
    tokio::time::resume();
    drop(clock_release);
    clock_handle.await.unwrap();
    drop(release_tx);
    let outcome = outcome.unwrap();
    let status = task.status("id", None).unwrap();
    client.stop().await.unwrap();
    assert_eq!(outcome.stop_reason.as_deref(), Some("no,no"));
    assert_eq!(loads.load(Ordering::Acquire), 1);
    assert_eq!(
        permission_events(&status),
        vec![
            ("rejected".into(), "review_turn".into()),
            ("rejected".into(), "review_turn".into()),
        ]
    );
}

#[tokio::test]
async fn review_read_cancel_during_root_load_cancels_request() {
    let temp = tempfile::tempdir().unwrap();
    let base = std::fs::canonicalize(temp.path()).unwrap();
    let repo = base.join("repo");
    let wt = base.join("wt");
    link_worktree(&repo.join(".git"), "wt", &wt, false);
    let ok_file = wt.join("ok.rs");
    std::fs::write(&ok_file, "ok").unwrap();

    let script_dir = tempfile::tempdir().unwrap();
    let program = write_fake_script(
        script_dir.path(),
        &json!({"turns":[{"stopReason":"cancelled","steps":[{"type":"permission","id":1,"call":read_call("c1", &ok_file)}]}]}),
    );
    let mut client = acp::Client::start(
        &program,
        &std::fs::File::open(script_dir.path()).unwrap(),
        true,
    )
    .unwrap();
    let task = hub::Task::new_shared(
        "s".into(),
        false,
        Arc::new(Mutex::new(super::super::task::PermissionQueue::default())),
        repo,
    );
    let (started_tx, started_rx) = std::sync::mpsc::channel::<()>();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let release_rx = Arc::new(Mutex::new(release_rx));
    let blocker: review_roots::RootLoader = Arc::new(move |_| {
        let _ = started_tx.send(());
        let _ = release_rx.lock().unwrap().recv();
        Vec::new()
    });
    let driver = async {
        tokio::task::spawn_blocking(move || started_rx.recv().unwrap())
            .await
            .unwrap();
        task.cancel();
    };
    let (outcome, ()) = review_roots::TEST_ROOT_LOADER
        .scope(blocker, async {
            tokio::join!(
                run(
                    &mut client,
                    &task,
                    "s",
                    "hello",
                    Duration::from_secs(6),
                    false,
                    true
                ),
                driver
            )
        })
        .await;
    drop(release_tx);
    let outcome = outcome.unwrap();
    let status = task.status("id", None).unwrap();
    client.stop().await.unwrap();
    assert_eq!(outcome.status, "cancelled");
    assert_eq!(
        permission_events(&status),
        vec![("cancelled".into(), "cancelled".into())]
    );
}

#[tokio::test(start_paused = true)]
async fn review_read_deadline_during_root_load_expires_request() {
    let (clock_release, clock_handle) = hold_paused_clock().await;
    let temp = tempfile::tempdir().unwrap();
    let base = std::fs::canonicalize(temp.path()).unwrap();
    let repo = base.join("repo");
    let wt = base.join("wt");
    link_worktree(&repo.join(".git"), "wt", &wt, false);
    let ok_file = wt.join("ok.rs");
    std::fs::write(&ok_file, "ok").unwrap();

    let script_dir = tempfile::tempdir().unwrap();
    let program = write_fake_script(
        script_dir.path(),
        &json!({"turns":[{"stopReason":"cancelled","steps":[{"type":"permission","id":1,"call":read_call("c1", &ok_file)}]}]}),
    );
    let mut client = acp::Client::start(
        &program,
        &std::fs::File::open(script_dir.path()).unwrap(),
        true,
    )
    .unwrap();
    let task = hub::Task::new_shared(
        "s".into(),
        false,
        Arc::new(Mutex::new(super::super::task::PermissionQueue::default())),
        repo,
    );
    let started = Arc::new(AtomicBool::new(false));
    let (started_tx, started_rx) = std::sync::mpsc::channel::<()>();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let release_rx = Arc::new(Mutex::new(release_rx));
    let blocker: review_roots::RootLoader = Arc::new(move |_| {
        let _ = started_tx.send(());
        let _ = release_rx.lock().unwrap().recv();
        Vec::new()
    });
    let started_driver = started.clone();
    let driver = async {
        tokio::task::spawn_blocking(move || started_rx.recv().unwrap())
            .await
            .unwrap();
        started_driver.store(true, Ordering::Release);
        tokio::task::yield_now().await;
        tokio::time::advance(Duration::from_secs(1)).await;
    };
    let (outcome, ()) = review_roots::TEST_ROOT_LOADER
        .scope(blocker, async {
            tokio::join!(
                run(
                    &mut client,
                    &task,
                    "s",
                    "hello",
                    Duration::from_secs(1),
                    false,
                    true
                ),
                driver
            )
        })
        .await;
    tokio::time::resume();
    drop(clock_release);
    clock_handle.await.unwrap();
    drop(release_tx);
    assert!(started.load(Ordering::Acquire));
    let outcome = outcome.unwrap();
    let status = task.status("id", None).unwrap();
    client.stop().await.unwrap();
    assert_eq!(outcome.status, "timed_out");
    assert_eq!(
        permission_events(&status),
        vec![("cancelled".into(), "expired".into())]
    );
}
