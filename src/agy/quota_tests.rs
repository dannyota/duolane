use super::*;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

fn program(dir: &Path) -> std::path::PathBuf {
    let script = dir.join("fake-agy");
    std::fs::write(&script, format!(r##"#!/bin/sh
printf x >> '{0}/calls'
while [ ! -f '{0}/release' ]; do /bin/sleep 0.02; done
if [ -f '{0}/fail' ]; then exit 1; fi
printf '%s' '{{"status":"SUCCESS","num_turns":0,"command":{{"data":{{"groups":[{{"name":"Gemini Models"}}]}}}}}}'
"##, dir.display())).unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();
    script
}

fn wait_for(path: &Path) {
    let deadline = Instant::now() + Duration::from_secs(10);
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
    let first = bridge.quota_start(false, 50).unwrap();
    wait_for(&dir.path().join("calls"));
    let detached = bridge.quota_start(true, 50).unwrap();
    let other = bridge.quota_start(false, 50).unwrap();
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
        bridge.quota_start(false, 50),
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
    let initial = wait(coordinator.start(bridge.clone(), true, 50).unwrap()).unwrap();
    assert_eq!(
        wait(coordinator.start(bridge.clone(), true, 50).unwrap()).unwrap(),
        initial
    );
    assert_eq!(std::fs::read(dir.path().join("calls")).unwrap(), b"x");
    wait(coordinator.start(bridge.clone(), false, 50).unwrap()).unwrap();
    assert_eq!(std::fs::read(dir.path().join("calls")).unwrap(), b"xx");
    coordinator.state.lock().unwrap().cache.as_mut().unwrap().1 = Instant::now();
    wait(coordinator.start(bridge.clone(), true, 50).unwrap()).unwrap();
    assert_eq!(std::fs::read(dir.path().join("calls")).unwrap(), b"xxx");
    std::fs::write(dir.path().join("fail"), "").unwrap();
    assert_eq!(
        wait(coordinator.start(bridge.clone(), false, 50).unwrap()),
        Err(LiveAgyFailure::Failed)
    );
    assert_eq!(
        wait(coordinator.start(bridge, true, 50).unwrap()),
        Err(LiveAgyFailure::Failed)
    );
    assert_eq!(std::fs::read(dir.path().join("calls")).unwrap(), b"xxxxx");
}
