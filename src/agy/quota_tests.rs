use super::*;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

fn program(dir: &Path) -> std::path::PathBuf {
    let script = dir.join("fake-agy");
    std::fs::write(&script, format!(r##"#!/bin/sh
printf x >> '{0}/calls'
while [ ! -f '{0}/release' ] && [ -d '{0}' ]; do /bin/sleep 0.02; done
if [ -f '{0}/fail' ]; then exit 1; fi
printf '%s' '{{"status":"SUCCESS","num_turns":0,"command":{{"data":{{"groups":[{{"name":"Gemini Models"}}]}}}}}}'
"##, dir.display())).unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();
    script
}

fn wait_for(path: &Path) {
    let deadline = Instant::now() + crate::test_watchdog::TEST_WATCHDOG;
    while !path.exists() {
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    }
}

fn wait(waiter: QuotaWaiter) -> Result<QuotaSnapshot, LiveAgyFailure> {
    waiter.wait(&AtomicBool::new(false))
}

#[test]
fn overlapping_reads_share_child_and_detached_waiter() {
    let dir = tempfile::tempdir().unwrap();
    let bridge = Bridge::new(program(dir.path()), false, true);
    assert!(!dir.path().join("calls").exists());
    let first = bridge
        .quota_start(Instant::now(), Reuse::Running, 50)
        .unwrap();
    wait_for(&dir.path().join("calls"));
    let detached = bridge
        .quota_start(Instant::now(), Reuse::Snapshot, 50)
        .unwrap();
    let other = bridge
        .quota_start(Instant::now(), Reuse::Running, 50)
        .unwrap();
    assert_eq!(bridge.screen(None).processes_in_use, 1);
    drop(detached);
    std::fs::write(dir.path().join("release"), "").unwrap();
    assert_eq!(wait(first).unwrap(), wait(other).unwrap());
    assert_eq!(std::fs::read(dir.path().join("calls")).unwrap(), b"x");
    assert_eq!(bridge.screen(None).processes_in_use, 0);
}

#[test]
fn pool_exhaustion_returns_fixed_error() {
    let dir = tempfile::tempdir().unwrap();
    let bridge = Bridge::new(program(dir.path()), false, true);
    let _permits: Vec<_> = (0..50).map(|_| bridge.usage_permit().unwrap()).collect();
    assert!(matches!(
        bridge.quota_start(Instant::now(), Reuse::Running, 50),
        Err(LiveAgyFailure::ProcessLimitReached)
    ));
    assert!(!dir.path().join("calls").exists());
}

#[test]
fn cache_expires_live_bypasses_and_failure_discards_old_value() {
    let dir = tempfile::tempdir().unwrap();
    let bridge = Bridge::new(program(dir.path()), false, true);
    let coordinator = Coordinator::default();
    std::fs::write(dir.path().join("release"), "").unwrap();
    let initial = wait(
        coordinator
            .start(bridge.clone(), Instant::now(), Reuse::Snapshot, 50)
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        wait(
            coordinator
                .start(bridge.clone(), Instant::now(), Reuse::Snapshot, 50)
                .unwrap()
        )
        .unwrap(),
        initial
    );
    assert_eq!(std::fs::read(dir.path().join("calls")).unwrap(), b"x");
    wait(
        coordinator
            .start(bridge.clone(), Instant::now(), Reuse::Running, 50)
            .unwrap(),
    )
    .unwrap();
    assert_eq!(std::fs::read(dir.path().join("calls")).unwrap(), b"xx");
    let last = coordinator.last.lock().unwrap().clone().unwrap();
    last.finished
        .lock()
        .unwrap()
        .as_mut()
        .unwrap()
        .snapshot_until = Instant::now();
    wait(
        coordinator
            .start(bridge.clone(), Instant::now(), Reuse::Snapshot, 50)
            .unwrap(),
    )
    .unwrap();
    assert_eq!(std::fs::read(dir.path().join("calls")).unwrap(), b"xxx");
    std::fs::write(dir.path().join("fail"), "").unwrap();
    assert_eq!(
        wait(
            coordinator
                .start(bridge.clone(), Instant::now(), Reuse::Running, 50)
                .unwrap()
        ),
        Err(LiveAgyFailure::Failed)
    );
    assert_eq!(
        wait(
            coordinator
                .start(bridge, Instant::now(), Reuse::Snapshot, 50)
                .unwrap()
        ),
        Err(LiveAgyFailure::Failed)
    );
    assert_eq!(std::fs::read(dir.path().join("calls")).unwrap(), b"xxxxx");
}

#[test]
fn quota_response_maps_groups_and_caps_sorted_models() {
    let payload = serde_json::json!({"status":"SUCCESS","num_turns":0,"command":{"data":{"groups":[
        {"name":"Gemini Models","buckets":[{"window":"5h","remaining_fraction":0.5,"reset_time":"2027-01-01T01:00:00+01:00"}]},
        {"name":"Claude and GPT models","buckets":[{"window":"weekly","remaining_fraction":null,"reset_time":null}]},
        {"name":"gemini models","buckets":[]}
    ]}}});
    let observed = SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000);
    let snapshot =
        super::super::live_usage::parse_usage(payload.to_string().as_bytes(), observed).unwrap();
    let mut models: Vec<_> = (0..150).rev().map(|n| format!("Gemini-{n:03}")).collect();
    models.extend([
        "CLAUDE-a".into(),
        "gPt-b".into(),
        "other".into(),
        "Gemini-001".into(),
    ]);
    let result = response(&snapshot, &models).unwrap();
    assert_eq!(result["checked_at"], "2027-01-15T08:00:00Z");
    assert_eq!(
        result["groups"][0]["model_families"],
        serde_json::json!(["gemini-"])
    );
    assert_eq!(result["groups"][0]["models"].as_array().unwrap().len(), 128);
    assert_eq!(result["groups"][0]["models"][0], "Gemini-000");
    assert_eq!(
        result["groups"][0]["buckets"][0],
        serde_json::json!({"window":"5h","remaining_fraction":0.5,"reset_time":"2027-01-01T00:00:00Z"})
    );
    assert_eq!(
        result["groups"][1]["model_families"],
        serde_json::json!(["claude-", "gpt-"])
    );
    assert_eq!(
        result["groups"][1]["models"],
        serde_json::json!(["CLAUDE-a", "gPt-b"])
    );
    assert_eq!(
        result["groups"][1]["buckets"][0]["remaining_fraction"],
        serde_json::Value::Null
    );
    assert_eq!(result["groups"][2]["model_families"], serde_json::json!([]));
    assert_eq!(result["groups"][2]["models"], serde_json::json!([]));
}

#[test]
fn project_models_come_from_retained_task_session_metadata() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = super::super::local::Workspace::resolve(dir.path()).unwrap();
    let hub = super::super::hub::Hub::new("/unused".into(), workspace, false).unwrap();
    let task = Arc::new(hub.new_task("session".into()));
    task.state.lock().unwrap().model = Some("gemini-example".into());
    hub.inner
        .state
        .lock()
        .unwrap()
        .tasks
        .insert("task".into(), task);
    assert_eq!(hub.quota_models(), vec!["gemini-example"]);
}

#[test]
fn out_of_range_utc_reset_is_null_in_quota_response() {
    let payload = serde_json::json!({"status":"SUCCESS","num_turns":0,"command":{"data":{"groups":[
        {"name":"Gemini Models","buckets":[{"window":"5h","reset_time":"9999-12-31T23:59:59-01:00"}]}
    ]}}});
    let snapshot = super::super::live_usage::parse_usage(
        payload.to_string().as_bytes(),
        SystemTime::UNIX_EPOCH,
    )
    .unwrap();
    assert_eq!(snapshot.groups[0].buckets[0].reset_at, None);
    assert!(response(&snapshot, &[]).unwrap()["groups"][0]["buckets"][0]["reset_time"].is_null());
}

#[test]
fn dropped_quota_request_releases_blocking_pool_and_preserves_flight() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = super::super::local::Workspace::resolve(dir.path()).unwrap();
    let bridge = Bridge::new(program(dir.path()), false, false);
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .max_blocking_threads(1)
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let first_bridge = bridge.clone();
        let path = workspace.path.clone();
        let dev = workspace.dev;
        let ino = workspace.ino;
        let first = tokio::spawn(async move {
            first_bridge
                .request(&path, dev, ino, super::super::hub::Request::Quota {})
                .await
        });
        tokio::time::timeout(crate::test_watchdog::TEST_WATCHDOG, async {
            while !dir.path().join("calls").exists() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        first.abort();
        let _ = first.await;
        let started = std::time::Instant::now();
        let probe = tokio::time::timeout(
            crate::test_watchdog::TEST_WATCHDOG,
            tokio::task::spawn_blocking(|| ()),
        )
        .await;
        assert!(started.elapsed() < Duration::from_secs(5));
        assert_eq!(bridge.screen(None).processes_in_use, 1);
        std::fs::write(dir.path().join("release"), "").unwrap();
        assert!(
            probe.is_ok(),
            "quota waiter held the blocking pool after request dropped"
        );
        let result = bridge
            .request(
                &workspace.path,
                workspace.dev,
                workspace.ino,
                super::super::hub::Request::Quota {},
            )
            .await
            .unwrap();
        assert_eq!(result["groups"][0]["group"], "Gemini Models");
        assert_eq!(std::fs::read(dir.path().join("calls")).unwrap(), b"x");
        bridge.begin_shutdown();
        bridge.closed().await;
    });
}

#[test]
fn negative_utc_year_reset_is_null_in_quota_response() {
    let payload = serde_json::json!({"status":"SUCCESS","num_turns":0,"command":{"data":{"groups":[
        {"name":"Gemini Models","buckets":[{"window":"5h","reset_time":"0000-01-01T00:00:00+01:00"}]}
    ]}}});
    let snapshot = super::super::live_usage::parse_usage(
        payload.to_string().as_bytes(),
        SystemTime::UNIX_EPOCH,
    )
    .unwrap();
    assert!(response(&snapshot, &[]).unwrap()["groups"][0]["buckets"][0]["reset_time"].is_null());
}

#[tokio::test]
async fn confirmation_discards_flight_started_before_receipt() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = super::super::local::Workspace::resolve(dir.path()).unwrap();
    let bridge = Bridge::new(program(dir.path()), false, true);
    let hub = super::super::hub::Hub::new("/unused".into(), workspace, false).unwrap();
    let task = Arc::new(hub.new_task("session".into()));
    let first = bridge
        .quota_start(Instant::now(), Reuse::Running, 50)
        .unwrap();
    wait_for(&dir.path().join("calls"));
    let confirming = tokio::spawn({
        let bridge = bridge.clone();
        async move {
            hub.confirm_quota(
                Some(bridge),
                &task,
                Some("gemini-test".into()),
                super::super::turn::quota_candidate::Candidate {
                    countdown: Duration::from_secs(60),
                    window: None,
                    third_party: false,
                },
                (time::OffsetDateTime::now_utc(), tokio::time::Instant::now()),
                None,
            )
            .await
        }
    });
    tokio::time::timeout(crate::test_watchdog::TEST_WATCHDOG, async {
        while first.flight.async_ready.receiver_count() == 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    std::fs::write(dir.path().join("release"), "").unwrap();
    let outcome = tokio::time::timeout(crate::test_watchdog::TEST_WATCHDOG, confirming)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(outcome.1.as_deref(), Some("quota_unconfirmed"));
    assert_eq!(std::fs::read(dir.path().join("calls")).unwrap(), b"xx");
    wait(first).unwrap();
}
