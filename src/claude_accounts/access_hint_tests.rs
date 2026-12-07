use super::super::store::checked_dir;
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
    let message = format!("{:#}", checked_dir(&child, true).unwrap_err());
    chmod(&parent, 0o700);
    assert!(message.contains(parent.to_str().unwrap()), "{message}");
    assert!(message.contains("0555"), "{message}");
    assert!(message.contains("chmod -- u+rwx"), "{message}");
    assert!(message.contains("Permission denied"), "{message}");
    assert!(checked_dir(&child, true).unwrap().is_some());
}

#[test]
fn unwritable_leaf_is_refused_only_when_writing() {
    if is_root() {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let leaf = root.path().join("leaf");
    std::fs::create_dir(&leaf).unwrap();
    chmod(&leaf, 0o500);
    let message = format!("{:#}", checked_dir(&leaf, true).unwrap_err());
    let read_only = checked_dir(&leaf, false).map(|dir| dir.is_some());
    chmod(&leaf, 0o700);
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
    if is_root() {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("config");
    let accounts = config.join("claude-accounts");
    checked_dir(&accounts, true).unwrap().unwrap();
    for (mode, expected) in [(0o500, "err"), (0o700, "ok")] {
        chmod(&accounts, mode);
        let status = Command::new(std::env::current_exe().unwrap())
            .env_clear()
            .env("HOME", root.path())
            .env("TEST_CONFIG", &config)
            .env("EXPECTED", expected)
            .args([
                "--exact",
                "--ignored",
                "claude_accounts::access_hint::tests::selector_dir_probe",
            ])
            .status()
            .unwrap();
        chmod(&accounts, 0o700);
        assert!(status.success());
    }
}
