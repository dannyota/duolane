use std::ffi::CString;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;

use super::core_tests::make_profile;
use super::ops::RealOps;
use super::{Limits, check, check_with, prepare, prepare_with};

fn assert_refused_zero_mutation(profile: &Path, profile_fd: &fs::File, home: &Path) -> String {
    let check_err = check(profile_fd, home).unwrap_err().to_string();
    assert!(!check_err.contains('\x1b'));
    let mut warnings = Vec::new();
    let prep_err = prepare(profile_fd, home, &mut |msg| warnings.push(msg.to_owned()))
        .unwrap_err()
        .to_string();
    assert!(!prep_err.contains('\x1b'));
    assert!(warnings.is_empty());
    assert!(
        !fs::symlink_metadata(profile.join("projects"))
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(
        fs::read(profile.join("projects/untouched.jsonl")).unwrap(),
        b"untouched"
    );
    assert!(!home.join(".claude/projects/untouched.jsonl").exists());
    prep_err
}

fn setup_case(root: &Path, label: &str) -> (std::path::PathBuf, std::path::PathBuf, fs::File) {
    let case_root = root.join(label);
    fs::create_dir(&case_root).unwrap();
    let home = case_root.join("home");
    fs::create_dir(&home).unwrap();
    let (profile, fd) = make_profile(&case_root, "profile");
    fs::create_dir(profile.join("projects")).unwrap();
    fs::write(profile.join("projects/untouched.jsonl"), b"untouched").unwrap();
    (home, profile, fd)
}

#[test]
fn unsafe_paths_refuse_with_filtered_paths_and_zero_mutation() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let outside = root.join("outside");
    fs::create_dir(&outside).unwrap();

    let (home, profile, fd) = setup_case(&root, "foreign-item-link");
    symlink(&outside, profile.join("plans")).unwrap();
    assert_refused_zero_mutation(&profile, &fd, &home);

    let (home, profile, fd) = setup_case(&root, "resolved-default-item-link");
    let dotfiles = root.join("dots-claude");
    fs::create_dir_all(dotfiles.join("plans")).unwrap();
    symlink(&dotfiles, home.join(".claude")).unwrap();
    symlink(dotfiles.join("plans"), profile.join("plans")).unwrap();
    assert_refused_zero_mutation(&profile, &fd, &home);

    let (home, profile, fd) = setup_case(&root, "foreign-project-link");
    let evil_name = "bad\x1b[31mlink";
    symlink(&outside, profile.join("projects").join(evil_name)).unwrap();
    let msg = assert_refused_zero_mutation(&profile, &fd, &home);
    assert!(msg.contains("badlink"));

    let (home, profile, fd) = setup_case(&root, "mismatched-legacy-name");
    symlink(
        home.join(".claude/projects/other"),
        profile.join("projects/mine"),
    )
    .unwrap();
    assert_refused_zero_mutation(&profile, &fd, &home);

    let (home, profile, fd) = setup_case(&root, "depth2-project-link");
    fs::create_dir(profile.join("projects/sub")).unwrap();
    symlink(
        home.join(".claude/projects/p"),
        profile.join("projects/sub/p"),
    )
    .unwrap();
    assert_refused_zero_mutation(&profile, &fd, &home);

    let (home, profile, fd) = setup_case(&root, "symlink-in-plans");
    fs::create_dir(profile.join("plans")).unwrap();
    symlink(home.join(".claude/plans/x"), profile.join("plans/x")).unwrap();
    assert_refused_zero_mutation(&profile, &fd, &home);

    let (home, profile, fd) = setup_case(&root, "target-item-symlink");
    fs::create_dir(home.join(".claude")).unwrap();
    symlink(&outside, home.join(".claude/plans")).unwrap();
    assert_refused_zero_mutation(&profile, &fd, &home);

    let (home, profile, fd) = setup_case(&root, "colliding-target-symlink");
    fs::create_dir_all(home.join(".claude/plans")).unwrap();
    symlink(&outside, home.join(".claude/plans/clash.md")).unwrap();
    fs::create_dir(profile.join("plans")).unwrap();
    fs::write(profile.join("plans/clash.md"), b"data").unwrap();
    assert_refused_zero_mutation(&profile, &fd, &home);

    let (home, profile, fd) = setup_case(&root, "dangling-claude-symlink");
    symlink(root.join("missing-claude"), home.join(".claude")).unwrap();
    assert_refused_zero_mutation(&profile, &fd, &home);
    assert!(!root.join("missing-claude").exists());

    let (home, profile, fd) = setup_case(&root, "cycle-claude-symlink");
    symlink("loop-b", home.join("loop-a")).unwrap();
    symlink("loop-a", home.join("loop-b")).unwrap();
    symlink("loop-a", home.join(".claude")).unwrap();
    assert_refused_zero_mutation(&profile, &fd, &home);

    let (home, profile, fd) = setup_case(&root, "symlink-config-dir");
    symlink(&outside, profile.join(".duolane-config")).unwrap();
    assert_refused_zero_mutation(&profile, &fd, &home);

    let (home, profile, fd) = setup_case(&root, "loose-config-dir");
    fs::create_dir(profile.join(".duolane-config")).unwrap();
    fs::set_permissions(
        profile.join(".duolane-config"),
        fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    assert_refused_zero_mutation(&profile, &fd, &home);

    let (home, profile, fd) = setup_case(&root, "symlink-backups-dir");
    fs::create_dir(profile.join(".duolane-config")).unwrap();
    fs::set_permissions(
        profile.join(".duolane-config"),
        fs::Permissions::from_mode(0o700),
    )
    .unwrap();
    symlink(&outside, profile.join(".duolane-config/backups")).unwrap();
    assert_refused_zero_mutation(&profile, &fd, &home);

    let (home, profile, fd) = setup_case(&root, "loose-backups-dir");
    fs::create_dir(profile.join(".duolane-config")).unwrap();
    fs::set_permissions(
        profile.join(".duolane-config"),
        fs::Permissions::from_mode(0o700),
    )
    .unwrap();
    fs::create_dir(profile.join(".duolane-config/backups")).unwrap();
    fs::set_permissions(
        profile.join(".duolane-config/backups"),
        fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    assert_refused_zero_mutation(&profile, &fd, &home);

    let (home, profile, fd) = setup_case(&root, "legacy-meta-symlink");
    fs::create_dir(profile.join(".duolane-projects")).unwrap();
    symlink(&outside, profile.join(".duolane-projects/rec")).unwrap();
    assert_refused_zero_mutation(&profile, &fd, &home);

    let (home, profile, fd) = setup_case(&root, "legacy-meta-subdir");
    fs::create_dir_all(profile.join(".duolane-projects/sub")).unwrap();
    assert_refused_zero_mutation(&profile, &fd, &home);

    let (home, profile, fd) = setup_case(&root, "legacy-meta-hardlink");
    fs::create_dir(profile.join(".duolane-projects")).unwrap();
    let rec = profile.join(".duolane-projects/rec");
    fs::write(&rec, b"/work").unwrap();
    fs::set_permissions(&rec, fs::Permissions::from_mode(0o600)).unwrap();
    fs::hard_link(&rec, root.join("legacy-meta-hardlink-peer")).unwrap();
    assert_refused_zero_mutation(&profile, &fd, &home);

    let (home, profile, fd) = setup_case(&root, "regular-file-item");
    fs::write(profile.join("plans"), b"not-a-dir").unwrap();
    assert_refused_zero_mutation(&profile, &fd, &home);

    let (home, profile, fd) = setup_case(&root, "fifo-inside-item");
    fs::create_dir(profile.join("plans")).unwrap();
    let fifo = profile.join("plans/pipe");
    let c_fifo = CString::new(fifo.as_os_str().as_bytes()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(c_fifo.as_ptr(), 0o600) }, 0);
    assert_refused_zero_mutation(&profile, &fd, &home);

    let (home, profile, fd) = setup_case(&root, "group-writable-profile-dir");
    fs::create_dir(profile.join("plans")).unwrap();
    fs::set_permissions(profile.join("plans"), fs::Permissions::from_mode(0o775)).unwrap();
    assert_refused_zero_mutation(&profile, &fd, &home);

    let (home, profile, fd) = setup_case(&root, "other-writable-profile-file");
    fs::create_dir(profile.join("plans")).unwrap();
    fs::write(profile.join("plans/open.md"), b"x").unwrap();
    fs::set_permissions(
        profile.join("plans/open.md"),
        fs::Permissions::from_mode(0o646),
    )
    .unwrap();
    assert_refused_zero_mutation(&profile, &fd, &home);

    let (home, profile, fd) = setup_case(&root, "group-writable-target-file");
    fs::create_dir_all(home.join(".claude/plans")).unwrap();
    fs::write(home.join(".claude/plans/open.md"), b"x").unwrap();
    fs::set_permissions(
        home.join(".claude/plans/open.md"),
        fs::Permissions::from_mode(0o664),
    )
    .unwrap();
    fs::create_dir(profile.join("plans")).unwrap();
    fs::write(profile.join("plans/open.md"), b"x").unwrap();
    assert_refused_zero_mutation(&profile, &fd, &home);
}

#[test]
fn reduced_limit_bounds_allow_at_limit_and_refuse_over_limit_with_zero_mutation() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();

    let depth_limits = Limits {
        max_depth: 2,
        ..Limits::PRODUCTION
    };
    let (home, profile, fd) = setup_case(&root, "depth-over");
    fs::create_dir_all(profile.join("plans/d1/d2/d3")).unwrap();
    assert!(check_with(&fd, &home, depth_limits).is_err());
    assert!(prepare_with(&fd, &home, depth_limits, &mut RealOps, &mut |_| {}).is_err());
    assert!(!home.join(".claude").exists());
    assert_eq!(
        fs::read(profile.join("projects/untouched.jsonl")).unwrap(),
        b"untouched"
    );

    fs::remove_dir(profile.join("plans/d1/d2/d3")).unwrap();
    fs::write(profile.join("plans/d1/d2/ok.md"), b"at-depth-2").unwrap();
    check_with(&fd, &home, depth_limits).unwrap();
    prepare_with(&fd, &home, depth_limits, &mut RealOps, &mut |_| {}).unwrap();
    assert_eq!(
        fs::read(home.join(".claude/plans/d1/d2/ok.md")).unwrap(),
        b"at-depth-2"
    );

    let entry_limits = Limits {
        max_entries: 3,
        ..Limits::PRODUCTION
    };
    let (home, profile, fd) = setup_case(&root, "entries-over");
    fs::write(profile.join("projects/second.jsonl"), b"2").unwrap();
    fs::create_dir(profile.join("plans")).unwrap();
    fs::write(profile.join("plans/third.md"), b"3").unwrap();
    fs::create_dir(profile.join(".duolane-projects")).unwrap();
    let rec = profile.join(".duolane-projects/fourth");
    fs::write(&rec, b"/work").unwrap();
    fs::set_permissions(&rec, fs::Permissions::from_mode(0o600)).unwrap();
    assert!(check_with(&fd, &home, entry_limits).is_err());
    assert!(prepare_with(&fd, &home, entry_limits, &mut RealOps, &mut |_| {}).is_err());
    assert!(!home.join(".claude").exists());
    assert_eq!(
        fs::read(profile.join("projects/untouched.jsonl")).unwrap(),
        b"untouched"
    );

    fs::remove_file(profile.join("plans/third.md")).unwrap();
    check_with(&fd, &home, entry_limits).unwrap();
    prepare_with(&fd, &home, entry_limits, &mut RealOps, &mut |_| {}).unwrap();
    assert!(!profile.join(".duolane-projects").exists());
    assert_eq!(
        fs::read(home.join(".claude/projects/second.jsonl")).unwrap(),
        b"2"
    );

    let size_limits = Limits {
        max_file_bytes: 16,
        ..Limits::PRODUCTION
    };
    let (home, profile, fd) = setup_case(&root, "size-over");
    fs::create_dir(profile.join("plans")).unwrap();
    fs::write(profile.join("plans/big.md"), [b'a'; 17]).unwrap();
    assert!(check_with(&fd, &home, size_limits).is_err());
    assert!(prepare_with(&fd, &home, size_limits, &mut RealOps, &mut |_| {}).is_err());
    assert!(!home.join(".claude").exists());
    assert_eq!(
        fs::read(profile.join("projects/untouched.jsonl")).unwrap(),
        b"untouched"
    );

    fs::write(profile.join("plans/big.md"), [b'a'; 16]).unwrap();
    check_with(&fd, &home, size_limits).unwrap();
    prepare_with(&fd, &home, size_limits, &mut RealOps, &mut |_| {}).unwrap();
    assert_eq!(
        fs::read(home.join(".claude/plans/big.md")).unwrap(),
        [b'a'; 16]
    );
}
