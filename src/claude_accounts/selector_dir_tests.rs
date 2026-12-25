use super::unix::selector_dir;
use crate::account_store::store::checked_dir;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

fn chmod(path: &Path, mode: u32) {
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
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
                "claude_accounts::selector_dir_tests::selector_dir_probe",
            ])
            .output()
            .unwrap();
        chmod(&accounts, 0o700);
        assert!(output.status.success());
        assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
    }
}
