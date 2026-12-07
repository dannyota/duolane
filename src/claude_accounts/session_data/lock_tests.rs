use std::fs::{self, File};
use std::time::Duration;

use rustix::fs::{FlockOperation, flock};

use super::core_tests::make_profile;
use super::safety_tests::snapshot_tree;
use super::{Limits, SHARED_SESSION_DIRS, ops::RealOps, prepare_with};

#[test]
fn migration_waits_for_the_claude_directory_lock_then_refuses_and_runs_after_release() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let home = root.join("home");
    fs::create_dir(&home).unwrap();
    let claude = home.join(".claude");
    fs::create_dir(&claude).unwrap();
    let (profile, profile_fd) = make_profile(&root, "profile");
    fs::create_dir(profile.join("plans")).unwrap();
    fs::write(profile.join("plans/plan.md"), b"plan").unwrap();

    let limits = Limits {
        lock_wait: Duration::from_millis(100),
        ..Limits::PRODUCTION
    };
    let holder = File::open(&claude).unwrap();
    flock(&holder, FlockOperation::NonBlockingLockExclusive).unwrap();

    let before = snapshot_tree(&root);
    let err = prepare_with(&profile_fd, &home, limits, &mut RealOps, &mut |_| {}).unwrap_err();
    assert!(err.to_string().contains("holds the lock"));
    assert_eq!(snapshot_tree(&root), before);

    flock(&holder, FlockOperation::Unlock).unwrap();
    prepare_with(&profile_fd, &home, limits, &mut RealOps, &mut |_| {}).unwrap();
    assert_eq!(fs::read(claude.join("plans/plan.md")).unwrap(), b"plan");
    for item in SHARED_SESSION_DIRS {
        assert!(
            fs::symlink_metadata(profile.join(item))
                .unwrap()
                .is_symlink()
        );
    }

    flock(&holder, FlockOperation::NonBlockingLockExclusive).unwrap();
}
