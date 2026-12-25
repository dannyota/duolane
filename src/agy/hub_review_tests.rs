use super::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn abandoned_review_launch_removes_its_profile() {
    use std::os::unix::fs::PermissionsExt;
    let (_home_dir, home) = super::super::review_launch::tests::temp_home();
    let profiles = || {
        std::fs::read_dir(home.join(".gemini/antigravity-cli"))
            .unwrap()
            .count()
    };
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("agent");
    std::fs::write(&program, "#!/bin/sh\nexec /bin/sleep 20\n").unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    let hub = Hub::new(
        program,
        super::super::local::Workspace::resolve(dir.path()).unwrap(),
        false,
    )
    .unwrap()
    .with_review_home(home.clone());
    let (started_tx, started_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let release_rx = Mutex::new(release_rx);
    *hub.inner.spawn_hook.lock().unwrap() = Some(Arc::new(move || {
        let _ = started_tx.send(());
        let _ = release_rx.lock().unwrap().recv();
    }));
    let reservation = hub.reserve(Some("session")).unwrap();
    let cloned = hub.clone();
    let worker = tokio::spawn(async move {
        let result = cloned
            .start_review_connection(
                tokio::time::Instant::now() + Duration::from_millis(300),
                reservation.permit.clone(),
                None,
            )
            .await;
        drop(reservation);
        result.is_err()
    });
    tokio::task::spawn_blocking(move || started_rx.recv().unwrap())
        .await
        .unwrap();
    assert!(worker.await.unwrap());
    assert_eq!(profiles(), 1);
    release_tx.send(()).unwrap();
    tokio::time::timeout(crate::test_watchdog::TEST_WATCHDOG, async {
        while profiles() != 0 || hub.inner.processes.load(Ordering::Acquire) != 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
}
