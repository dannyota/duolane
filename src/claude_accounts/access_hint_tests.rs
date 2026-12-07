use super::super::store::{
    checked_canonical_dir, checked_dir, checked_private_child, lock_profile,
};
use super::super::unix::selector_dir;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

fn chmod(path: &Path, mode: u32) {
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
}

fn is_root() -> bool {
    rustix::process::geteuid().is_root()
}

#[test]
fn unwritable_parent_error_names_path_mode_and_fix() {
    if is_root() {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let parent = root.path().join("parent");
    std::fs::create_dir(&parent).unwrap();
    chmod(&parent, 0o555);
    let child = parent.join("child");
    let result = checked_dir(&child, true);
    chmod(&parent, 0o700);
    let message = format!("{:#}", result.unwrap_err());
    assert!(message.contains(parent.to_str().unwrap()), "{message}");
    assert!(message.contains("0555"), "{message}");
    assert!(message.contains("chmod -- u+rwx"), "{message}");
    assert!(message.contains("Permission denied"), "{message}");
    assert!(checked_dir(&child, true).unwrap().is_some());
}

#[test]
fn unwritable_leaf_is_refused_only_when_writing() {
    let root = tempfile::tempdir().unwrap();
    let leaf = root.path().join("leaf");
    std::fs::create_dir(&leaf).unwrap();
    chmod(&leaf, 0o500);
    let refused = checked_dir(&leaf, true);
    let read_only = checked_dir(&leaf, false).map(|dir| dir.is_some());
    chmod(&leaf, 0o700);
    let message = format!("{:#}", refused.unwrap_err());
    assert!(message.contains(leaf.to_str().unwrap()), "{message}");
    assert!(message.contains("0500"), "{message}");
    assert!(message.contains("chmod -- u+rwx"), "{message}");
    assert!(read_only.unwrap());
    assert!(checked_dir(&leaf, true).unwrap().is_some());
}

#[test]
#[ignore]
fn selector_dir_probe() {
    unsafe {
        std::env::set_var(
            "DUOLANE_CONFIG_DIR",
            std::env::var_os("TEST_CONFIG").unwrap(),
        );
    }
    let result = selector_dir(false);
    match std::env::var("EXPECTED").unwrap().as_str() {
        "ok" => assert!(result.unwrap().is_some()),
        _ => {
            let message = format!("{:#}", result.unwrap_err());
            assert!(message.contains("0500"), "{message}");
            assert!(message.contains("chmod -- u+rwx"), "{message}");
        }
    }
}

#[test]
fn selector_dir_names_unwritable_directory() {
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("config");
    let accounts = config.join("claude-accounts");
    checked_dir(&accounts, true).unwrap().unwrap();
    for (mode, expected) in [(0o500, "err"), (0o700, "ok")] {
        chmod(&accounts, mode);
        let output = Command::new(std::env::current_exe().unwrap())
            .env_clear()
            .env("HOME", root.path())
            .env("TEST_CONFIG", &config)
            .env("EXPECTED", expected)
            .args([
                "--exact",
                "--ignored",
                "claude_accounts::access_hint::tests::selector_dir_probe",
            ])
            .output()
            .unwrap();
        chmod(&accounts, 0o700);
        assert!(output.status.success());
        assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
    }
}

#[test]
fn unreadable_child_hints_on_the_child() {
    if is_root() {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let child = root.path().canonicalize().unwrap().join("child");
    std::fs::create_dir(&child).unwrap();
    chmod(&child, 0o000);
    let result = checked_dir(&child, false);
    chmod(&child, 0o700);
    let message = format!("{:#}", result.unwrap_err());
    assert!(message.contains(child.to_str().unwrap()), "{message}");
    assert!(message.contains("mode 0000"), "{message}");
    assert!(message.contains("chmod -- u+rwx"), "{message}");
    assert!(checked_dir(&child, false).unwrap().is_some());
}

#[test]
fn walk_errors_without_a_syscall_name_the_path() {
    let root = tempfile::tempdir().unwrap();
    let base = root.path().canonicalize().unwrap();
    let real = base.join("real");
    std::fs::create_dir(&real).unwrap();
    let dangling = base.join("dangling");
    std::os::unix::fs::symlink(base.join("gone"), &dangling).unwrap();
    let alias = base.join("alias");
    std::os::unix::fs::symlink(&real, &alias).unwrap();
    let missing = format!("{:#}", checked_dir(&dangling.join("x"), false).unwrap_err());
    assert!(
        missing.contains(base.join("gone").to_str().unwrap()),
        "{missing}"
    );
    let final_link = format!("{:#}", checked_dir(&alias, false).unwrap_err());
    assert!(final_link.contains(alias.to_str().unwrap()), "{final_link}");
    assert!(checked_canonical_dir(&alias, false).unwrap().is_some());
}

#[test]
fn unsafe_lock_file_names_path_and_mode() {
    let root = tempfile::tempdir().unwrap();
    let dir_path = root.path().canonicalize().unwrap().join("store");
    let dir = checked_dir(&dir_path, true).unwrap().unwrap();
    drop(lock_profile(&dir, "backup", false).unwrap());
    let lock = dir_path.join(".profile-backup.lock");
    chmod(&lock, 0o644);
    let message = format!("{:#}", lock_profile(&dir, "backup", false).unwrap_err());
    assert!(message.contains(lock.to_str().unwrap()), "{message}");
    assert!(message.contains("0644"), "{message}");
    chmod(&lock, 0o600);
    assert!(lock_profile(&dir, "backup", false).is_ok());
}

#[test]
fn unsafe_private_child_names_path() {
    let root = tempfile::tempdir().unwrap();
    let dir_path = root.path().canonicalize().unwrap();
    let dir = checked_dir(&dir_path, false).unwrap().unwrap();
    let child = dir_path.join("child");
    std::fs::create_dir(&child).unwrap();
    chmod(&child, 0o755);
    let message = format!(
        "{:#}",
        checked_private_child(&dir, "child", false).unwrap_err()
    );
    assert!(message.contains(child.to_str().unwrap()), "{message}");
    assert!(message.contains("0755"), "{message}");
    chmod(&child, 0o700);
    assert!(
        checked_private_child(&dir, "child", false)
            .unwrap()
            .is_some()
    );
}
