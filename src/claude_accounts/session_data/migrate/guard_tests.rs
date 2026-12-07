use std::fs::{self, File};
use std::path::Path;

use super::{MigrationCtx, migrate_dir};
use crate::claude_accounts::session_data::Limits;
use crate::claude_accounts::session_data::core_tests::make_profile;
use crate::claude_accounts::session_data::ops::RealOps;
use crate::claude_accounts::session_data::validate::validate_phase1;

#[test]
fn migrate_dir_refuses_a_directory_pair_with_equal_identity_and_accepts_distinct_ones() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let home = root.join("home");
    fs::create_dir(&home).unwrap();
    let (profile, profile_fd) = make_profile(&root, "profile");
    let src = root.join("src");
    let dst = root.join("dst");
    fs::create_dir(&src).unwrap();
    fs::create_dir(&dst).unwrap();
    fs::write(src.join("only-copy"), b"keep").unwrap();
    let checked = validate_phase1(&profile_fd, &profile, &home, Limits::PRODUCTION).unwrap();
    let mut ops = RealOps;
    let mut warn = |_: &str| {};
    let mut ctx = MigrationCtx {
        profile_dir: &profile_fd,
        checked: &checked,
        limits: Limits::PRODUCTION,
        ops: &mut ops,
        warn: &mut warn,
        backup: None,
        entries_migrated: 0,
        profile_dir_touched: false,
    };

    let first = File::open(&src).unwrap();
    let second = File::open(&src).unwrap();
    let err = migrate_dir(
        &first,
        &second,
        Path::new("plans"),
        &profile,
        0,
        false,
        &mut ctx,
    )
    .unwrap_err();
    assert!(err.to_string().contains("same directory"));
    assert_eq!(fs::read(src.join("only-copy")).unwrap(), b"keep");

    let target = File::open(&dst).unwrap();
    migrate_dir(
        &first,
        &target,
        Path::new("plans"),
        &dst,
        0,
        false,
        &mut ctx,
    )
    .unwrap();
    assert_eq!(fs::read(dst.join("only-copy")).unwrap(), b"keep");
}
