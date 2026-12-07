use std::fs::{self, File};
use std::time::{Duration, Instant};

use rustix::fs::{FlockOperation, flock};

use super::core_tests::make_profile;
use super::hook_ops::HookOps;
use super::safety_tests::snapshot_tree;
use super::{Limits, SHARED_SESSION_DIRS, ops::RealOps, prepare_with};
use crate::claude_accounts::store::open_private_lock;

const LOCK_NAME: &str = ".session-migration.lock";

fn hold_migration_lock(profile: &std::path::Path) -> File {
    let store = File::open(profile.parent().unwrap()).unwrap();
    let holder = open_private_lock(&store, LOCK_NAME).unwrap();
    flock(&holder, FlockOperation::NonBlockingLockExclusive).unwrap();
    holder
}

#[test]
fn migration_refuses_after_the_full_wait_while_another_launch_holds_the_lock() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let home = root.join("home");
    fs::create_dir_all(home.join(".claude")).unwrap();
    let (profile, profile_fd) = make_profile(&root, "profile");
    fs::create_dir(profile.join("plans")).unwrap();
    fs::write(profile.join("plans/plan.md"), b"plan").unwrap();

    let wait = Duration::from_millis(300);
    let limits = Limits {
        lock_wait: wait,
        ..Limits::PRODUCTION
    };
    let holder = hold_migration_lock(&profile);

    let before = snapshot_tree(&root);
    let started = Instant::now();
    let err = prepare_with(
        &profile_fd,
        &profile,
        &home,
        limits,
        &mut RealOps,
        &mut |_| {},
    )
    .unwrap_err();
    assert!(started.elapsed() >= wait);
    assert!(err.to_string().contains("holds the lock"));
    assert_eq!(snapshot_tree(&root), before);

    drop(holder);
    prepare_with(
        &profile_fd,
        &profile,
        &home,
        limits,
        &mut RealOps,
        &mut |_| {},
    )
    .unwrap();
    assert_eq!(
        fs::read(home.join(".claude/plans/plan.md")).unwrap(),
        b"plan"
    );
    for item in SHARED_SESSION_DIRS {
        assert!(
            fs::symlink_metadata(profile.join(item))
                .unwrap()
                .is_symlink()
        );
    }
}

#[test]
fn migration_waits_for_a_holder_that_releases_during_the_wait_then_succeeds() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let home = root.join("home");
    fs::create_dir_all(home.join(".claude")).unwrap();
    let (profile, profile_fd) = make_profile(&root, "profile");
    fs::create_dir(profile.join("plans")).unwrap();
    fs::write(profile.join("plans/plan.md"), b"plan").unwrap();

    let mut holder = Some(hold_migration_lock(&profile));
    let mut ops = HookOps {
        on_sleep: Some(Box::new(move || drop(holder.take()))),
        ..HookOps::default()
    };
    prepare_with(
        &profile_fd,
        &profile,
        &home,
        Limits::PRODUCTION,
        &mut ops,
        &mut |_| {},
    )
    .unwrap();
    assert_eq!(ops.sleeps, 1);
    assert_eq!(
        fs::read(home.join(".claude/plans/plan.md")).unwrap(),
        b"plan"
    );
}

#[test]
fn migration_lock_is_released_when_prepare_returns() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let home = root.join("home");
    fs::create_dir(&home).unwrap();
    let (profile, profile_fd) = make_profile(&root, "profile");
    prepare_with(
        &profile_fd,
        &profile,
        &home,
        Limits::PRODUCTION,
        &mut RealOps,
        &mut |_| {},
    )
    .unwrap();
    drop(hold_migration_lock(&profile));
}
