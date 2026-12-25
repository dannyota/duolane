use super::super::*;
use super::fake_claude_fixture;
use std::os::unix::fs::PermissionsExt;
use std::process::Command;

#[test]
#[ignore]
fn live_check_selection_contention_probe() {
    if !fake_claude_fixture() {
        return;
    }
    let config = std::path::PathBuf::from(std::env::var_os("TEST_CONFIG").unwrap());
    unsafe {
        std::env::set_var("HOME", std::env::var_os("TEST_HOME").unwrap());
        std::env::set_var("DUOLANE_CONFIG_DIR", &config);
    }
    let ready = std::path::PathBuf::from(std::env::var_os("READY_FILE").unwrap());
    let release = std::path::PathBuf::from(std::env::var_os("RELEASE_FILE").unwrap());
    let usage_ready = std::path::PathBuf::from(std::env::var_os("USAGE_READY_FILE").unwrap());
    let usage_release = std::path::PathBuf::from(std::env::var_os("USAGE_RELEASE_FILE").unwrap());
    let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let worker_cancel = cancel.clone();
    let checker = std::thread::spawn(move || {
        super::super::super::live_usage::check_profile("backup", &worker_cancel)
    });
    let deadline = std::time::Instant::now() + crate::test_watchdog::TEST_WATCHDOG;
    while !ready.exists() {
        assert!(
            std::time::Instant::now() < deadline,
            "live check did not start"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    save_selection("backup", Some("default")).unwrap();
    assert_eq!(current_selection().unwrap(), "backup");
    assert!(profile_expected("backup", false, None, false, false).is_err());
    std::fs::write(&release, b"go").unwrap();
    let account = checker.join().unwrap().unwrap();
    save_selection("default", Some("backup")).unwrap();
    let refresh_cancel = cancel.clone();
    let refresher = std::thread::spawn(move || {
        super::super::super::live_usage::refresh_profile_for("backup", &account, &refresh_cancel)
    });
    let deadline = std::time::Instant::now() + crate::test_watchdog::TEST_WATCHDOG;
    while !usage_ready.exists() {
        assert!(
            std::time::Instant::now() < deadline,
            "live usage refresh did not start"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    save_selection("backup", Some("default")).unwrap();
    assert_eq!(current_selection().unwrap(), "backup");
    assert!(remove("backup".into(), true, None).is_err());
    assert!(profile_dir("backup", false).unwrap().is_some());
    assert!(config.join("claude-accounts/backup/.duolane-ready").is_file());
    std::fs::write(&usage_release, b"go").unwrap();
    assert!(refresher.join().unwrap().is_ok());
    save_selection("default", Some("backup")).unwrap();
    let selector = selector_dir(false).unwrap().unwrap();
    let exclusive = store::lock_profile(&selector, "backup", false).unwrap();
    assert!(save_selection("backup", Some("default")).is_err());
    assert_eq!(current_selection().unwrap(), "default");
    drop(exclusive);
}

#[test]
fn selection_succeeds_during_live_usage_check_and_fails_during_exclusive_lock() {
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("config");
    let profile = store::checked_dir(&config.join("claude-accounts/backup"), true)
        .unwrap()
        .unwrap();
    store::private_replace(&profile, ".duolane-ready", b"ready\n").unwrap();
    let bin = root.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let fake = bin.join("claude");
    std::fs::write(
        &fake,
        r##"#!/bin/sh
if [ "$1" = auth ] && [ "$2" = status ]; then
  if [ ! -e "$RELEASE_FILE" ]; then
    : > "$READY_FILE"
    while [ ! -e "$RELEASE_FILE" ] && [ -d "${RELEASE_FILE%/*}" ]; do /bin/sleep 0.01; done
  fi
  printf '%s' '{"loggedIn":true,"email":"a@example.test","orgId":"org"}'
elif [ "$1" = auth ] && [ "$2" = logout ]; then
  exit 0
elif [ "$1" = -p ] && [ "$2" = /usage ]; then
  : > "$USAGE_READY_FILE"
  while [ ! -e "$USAGE_RELEASE_FILE" ] && [ -d "${USAGE_RELEASE_FILE%/*}" ]; do /bin/sleep 0.01; done
  printf '%s' '{"is_error":false,"num_turns":0,"result":"Current session: 42% used"}'
else
  exit 1
fi
"##,
    )
    .unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o700)).unwrap();
    let output = Command::new(std::env::current_exe().unwrap())
        .env_clear()
        .env("HOME", root.path())
        .env("PATH", &bin)
        .env("TEST_FAKE_CLAUDE_DIR", &bin)
        .env("TEST_HOME", root.path())
        .env("TEST_CONFIG", &config)
        .env("READY_FILE", root.path().join("ready"))
        .env("RELEASE_FILE", root.path().join("release"))
        .env("USAGE_READY_FILE", root.path().join("usage-ready"))
        .env("USAGE_RELEASE_FILE", root.path().join("usage-release"))
        .args([
            "--exact",
            "--ignored",
            "claude_accounts::unix::tests::lock_mode::live_check_selection_contention_probe",
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "probe failed ({:?})\nstdout:\n{}\nstderr:\n{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
}
