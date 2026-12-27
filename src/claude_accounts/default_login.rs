use super::identity::default_identity;
use super::roster::{PROFILE_CHANGED, check_login};
use super::unix::{claude_command, read_selection, selector_dir};
use crate::account_store::process::{STOP_GRACE, inherit_login_lock, run_in_terminal};
use crate::account_store::{recorded_login::Confirmed, signals::Signals, store};
use anyhow::{Context, Result, ensure};
use std::fs::File;
use std::process::{Command, ExitStatus};

pub(super) fn lock_default(create: bool) -> Result<Option<File>> {
    let Some(parent) = selector_dir(create)? else {
        return Ok(None);
    };
    store::lock(&parent, ".profile-default.lock", false).map(Some)
}

pub(super) fn lock_default_identity_with(
    expected: Option<&str>,
    require_identity: bool,
    mut read_identity: impl FnMut() -> Option<String>,
) -> Result<(File, Option<String>)> {
    let lock = lock_default(true)?.context("selector unavailable")?;
    let id = (expected.is_some() || require_identity)
        .then(&mut read_identity)
        .flatten();
    if let Some(value) = expected {
        ensure!(id.as_deref() == Some(value), PROFILE_CHANGED);
    }
    Ok((lock, require_identity.then_some(id).flatten()))
}

pub(super) fn resolve_default(expected_identity: Option<&str>) -> Result<Option<File>> {
    resolve_default_with(expected_identity, read_selection)
}

fn resolve_default_with(
    expected_identity: Option<&str>,
    mut read_selection: impl FnMut() -> Result<Option<String>>,
) -> Result<Option<File>> {
    let mut lock = lock_default(false)?;
    let mut selection = read_selection()?;
    if lock.is_none() {
        lock = lock_default(false)?;
        if lock.is_some() {
            selection = read_selection()?;
        }
    }
    ensure!(
        selection.as_deref().unwrap_or("default") == "default",
        "selection changed; expected default, nothing was launched"
    );
    if let Some(expected_id) = expected_identity {
        ensure!(
            default_identity().as_deref() == Some(expected_id),
            PROFILE_CHANGED
        );
    }
    Ok(lock)
}

pub(super) fn login(expected: Option<&Confirmed>, absent: bool) -> Result<()> {
    ensure!(!absent, "profile already exists; reload and retry");
    let lock = lock_default(true)?.context("profile unavailable")?;
    if let Some(expected) = expected {
        ensure!(
            default_identity().as_ref() == Some(&expected.identity),
            PROFILE_CHANGED
        );
        check_login(None, &expected.login)?;
    }
    let mut command = claude_command(None);
    command.args(["auth", "login", "--claudeai"]);
    inherit_login_lock(&mut command, &lock)?;
    let result = start_claude(&mut command);
    drop(command);
    let unlock = rustix::fs::flock(&lock, rustix::fs::FlockOperation::Unlock);
    let status = result?;
    unlock?;
    ensure!(status.success(), "Claude login failed");
    super::limits::record_sign_in("default");
    Ok(())
}

pub(super) fn start_claude(command: &mut Command) -> Result<ExitStatus> {
    let signals = Signals::install()?;
    run_in_terminal(command, signals.cancel_flag(), STOP_GRACE)
        .context("cannot start `claude`; install Claude Code or put it on PATH")?
        .context("interrupted")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::claude_accounts::identity::ABSENT_DEFAULT_IDENTITY;
    use crate::claude_accounts::unix::{
        monitor_roster, prepare_launch, save_selection_identity, save_selection_identity_with,
        selected_profile,
    };
    use std::os::unix::fs::PermissionsExt;

    fn unread(identity: &str) -> Confirmed {
        Confirmed {
            identity: identity.into(),
            login: "unreadable".into(),
        }
    }

    #[test]
    #[ignore]
    fn default_absent_and_empty_home_probe() {
        let mode = std::env::var("PROBE_MODE").unwrap();
        let config = std::env::var_os("TEST_CONFIG").unwrap();
        unsafe {
            std::env::set_var("DUOLANE_CONFIG_DIR", &config);
        }
        match mode.as_str() {
            "empty-home" => {
                unsafe {
                    std::env::set_var("HOME", "");
                }
                assert_eq!(default_identity(), None);
                assert!(!monitor_roster().unwrap().identities.contains_key("default"));
            }
            "absent-login" => {
                let home = std::env::var_os("TEST_HOME").unwrap();
                unsafe {
                    std::env::set_var("HOME", &home);
                }
                let roster = monitor_roster().unwrap();
                assert_eq!(
                    roster.identities.get("default").map(String::as_str),
                    Some(ABSENT_DEFAULT_IDENTITY)
                );
                assert_eq!(
                    login(Some(&unread("unknown")), false)
                        .err()
                        .map(|e| e.to_string())
                        .as_deref(),
                    Some("profile changed or identity unknown; reload and retry")
                );
                login(Some(&unread(ABSENT_DEFAULT_IDENTITY)), false).unwrap();
                std::fs::create_dir(std::path::Path::new(&home).join(".claude")).unwrap();
                assert_eq!(
                    login(Some(&unread(ABSENT_DEFAULT_IDENTITY)), false)
                        .err()
                        .map(|e| e.to_string())
                        .as_deref(),
                    Some("profile changed or identity unknown; reload and retry")
                );
                let after = monitor_roster().unwrap();
                assert_ne!(
                    after.identities.get("default").map(String::as_str),
                    Some(ABSENT_DEFAULT_IDENTITY)
                );
                assert!(after.identities.contains_key("default"));
            }
            "lock-race" => {
                let home = std::env::var_os("TEST_HOME").unwrap();
                unsafe {
                    std::env::set_var("HOME", &home);
                }
                assert!(matches!(selected_profile().unwrap(), (None, None)));
                assert!(
                    !std::path::Path::new(&config)
                        .join("claude-accounts")
                        .exists()
                );
                let held = lock_default(true).unwrap().unwrap();
                assert_eq!(
                    save_selection_identity("default", None, None, false)
                        .err()
                        .map(|e| e.to_string())
                        .as_deref(),
                    Some("private store lock is busy")
                );
                assert_eq!(
                    selected_profile().err().map(|e| e.to_string()).as_deref(),
                    Some("private store lock is busy")
                );
                assert_eq!(
                    prepare_launch(Some(("default", None)), 18766)
                        .err()
                        .map(|e| e.to_string())
                        .as_deref(),
                    Some("private store lock is busy")
                );
                drop(held);
                save_selection_identity("default", None, None, false).unwrap();
                let (profile, guard) = selected_profile().unwrap();
                assert!(profile.is_none());
                let guard = guard.unwrap();
                assert!(
                    rustix::io::fcntl_getfd(&guard)
                        .unwrap()
                        .contains(rustix::io::FdFlags::CLOEXEC)
                );
                assert_eq!(
                    lock_default(false).err().map(|e| e.to_string()).as_deref(),
                    Some("private store lock is busy")
                );
                drop(guard);
                let (profile, guard, _) = prepare_launch(Some(("default", None)), 18766).unwrap();
                assert!(profile.is_none());
                let guard = guard.unwrap();
                assert!(
                    rustix::io::fcntl_getfd(&guard)
                        .unwrap()
                        .contains(rustix::io::FdFlags::CLOEXEC)
                );
                assert_eq!(
                    lock_default(false).err().map(|e| e.to_string()).as_deref(),
                    Some("private store lock is busy")
                );
                drop(guard);
                assert!(lock_default(false).unwrap().is_some());
            }
            "concurrent-store" => {
                let root = std::path::PathBuf::from(&config);
                let config_lock = root.join("lock");
                unsafe {
                    std::env::set_var("DUOLANE_CONFIG_DIR", &config_lock);
                }
                let mut held = None;
                let busy = resolve_default_with(None, || {
                    held = lock_default(true)?;
                    Ok(None)
                });
                assert_eq!(
                    busy.err().map(|e| e.to_string()).as_deref(),
                    Some("private store lock is busy")
                );
                drop(held);

                let config_changed = root.join("changed");
                unsafe {
                    std::env::set_var("DUOLANE_CONFIG_DIR", &config_changed);
                }
                let mut calls = 0;
                let changed = resolve_default_with(None, || {
                    calls += 1;
                    if calls == 1 {
                        let dir = selector_dir(true)?.unwrap();
                        store::private_replace(&dir, ".selected", b"backup\n")?;
                        Ok(None)
                    } else {
                        read_selection()
                    }
                });
                assert_eq!(calls, 2);
                assert_eq!(
                    changed.err().map(|e| e.to_string()).as_deref(),
                    Some("selection changed; expected default, nothing was launched")
                );

                let config_absent = root.join("absent");
                unsafe {
                    std::env::set_var("DUOLANE_CONFIG_DIR", &config_absent);
                }
                assert!(resolve_default(None).unwrap().is_none());
                assert!(!config_absent.join("claude-accounts").exists());
            }
            "single-identity-read" => {
                let home = std::env::var_os("TEST_HOME").unwrap();
                unsafe {
                    std::env::set_var("HOME", &home);
                }
                let mut calls = 0;
                let returned =
                    save_selection_identity_with("default", None, Some("id-before"), true, || {
                        calls += 1;
                        Some(if calls == 1 { "id-before" } else { "id-after" }.to_owned())
                    })
                    .unwrap();
                assert_eq!(returned.as_deref(), Some("id-before"));
                assert_eq!(calls, 1);

                let mut mismatch_calls = 0;
                let mismatch =
                    save_selection_identity_with("default", None, Some("id-before"), true, || {
                        mismatch_calls += 1;
                        Some("id-after".to_owned())
                    });
                assert_eq!(
                    mismatch.err().map(|e| e.to_string()).as_deref(),
                    Some("profile changed or identity unknown; reload and retry")
                );
                assert_eq!(mismatch_calls, 1);

                std::fs::create_dir(std::path::Path::new(&home).join(".claude")).unwrap();
                let real_id = default_identity().unwrap();
                let saved = save_selection_identity("default", None, Some(&real_id), true).unwrap();
                assert_eq!(saved.as_deref(), Some(real_id.as_str()));
            }
            other => panic!("unexpected probe mode {other}"),
        }
    }

    #[test]
    fn absent_default_identity_allows_first_login_and_empty_home_is_unknown() {
        let root = tempfile::tempdir().unwrap();
        let bin = root.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        let fake = bin.join("claude");
        let args_file = root.path().join("args");
        std::fs::write(
            &fake,
            "#!/bin/sh\nprintf '%s|%s' \"$*\" \"${CLAUDE_CONFIG_DIR-unset}\" > \"$ARGS_FILE\"\nexit 0\n",
        )
        .unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o700)).unwrap();

        let cwd_with_claude = root.path().join("cwd");
        std::fs::create_dir_all(cwd_with_claude.join(".claude")).unwrap();
        let config = root.path().join("config");
        assert!(
            Command::new(std::env::current_exe().unwrap())
                .current_dir(&cwd_with_claude)
                .env_clear()
                .env("HOME", "")
                .env("TEST_CONFIG", &config)
                .env("PROBE_MODE", "empty-home")
                .args([
                    "--exact",
                    "--ignored",
                    "claude_accounts::default_login::tests::default_absent_and_empty_home_probe",
                ])
                .status()
                .unwrap()
                .success()
        );

        let home = root.path().join("home");
        std::fs::create_dir(&home).unwrap();
        assert!(
            Command::new(std::env::current_exe().unwrap())
                .env_clear()
                .env("HOME", &home)
                .env("TEST_HOME", &home)
                .env("PATH", &bin)
                .env("TEST_CONFIG", &config)
                .env("ARGS_FILE", &args_file)
                .env("PROBE_MODE", "absent-login")
                .args([
                    "--exact",
                    "--ignored",
                    "claude_accounts::default_login::tests::default_absent_and_empty_home_probe",
                ])
                .status()
                .unwrap()
                .success()
        );
        assert_eq!(
            std::fs::read_to_string(&args_file).unwrap(),
            "auth login --claudeai|unset"
        );
    }

    #[test]
    fn default_lock_blocks_selection_save_and_resolve() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("home");
        let config = root.path().join("config");
        std::fs::create_dir(&home).unwrap();
        assert!(
            Command::new(std::env::current_exe().unwrap())
                .env_clear()
                .env("HOME", &home)
                .env("TEST_HOME", &home)
                .env("TEST_CONFIG", &config)
                .env("PROBE_MODE", "lock-race")
                .args([
                    "--exact",
                    "--ignored",
                    "claude_accounts::default_login::tests::default_absent_and_empty_home_probe",
                ])
                .status()
                .unwrap()
                .success()
        );
    }

    #[test]
    fn resolve_default_catches_concurrent_store_creation() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("home");
        let config = root.path().join("config");
        std::fs::create_dir(&home).unwrap();
        assert!(
            Command::new(std::env::current_exe().unwrap())
                .env_clear()
                .env("HOME", &home)
                .env("TEST_HOME", &home)
                .env("TEST_CONFIG", &config)
                .env("PROBE_MODE", "concurrent-store")
                .args([
                    "--exact",
                    "--ignored",
                    "claude_accounts::default_login::tests::default_absent_and_empty_home_probe",
                ])
                .status()
                .unwrap()
                .success()
        );
    }

    #[test]
    fn save_selection_default_reads_identity_once_under_lock() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("home");
        let config = root.path().join("config");
        std::fs::create_dir(&home).unwrap();
        assert!(
            Command::new(std::env::current_exe().unwrap())
                .env_clear()
                .env("HOME", &home)
                .env("TEST_HOME", &home)
                .env("TEST_CONFIG", &config)
                .env("PROBE_MODE", "single-identity-read")
                .args([
                    "--exact",
                    "--ignored",
                    "claude_accounts::default_login::tests::default_absent_and_empty_home_probe",
                ])
                .status()
                .unwrap()
                .success()
        );
    }

    #[test]
    #[ignore]
    fn start_claude_probe() {
        let result = start_claude(&mut Command::new("claude"));
        match std::env::var("EXPECTED").unwrap().as_str() {
            "ok" => assert!(result.unwrap().success()),
            _ => {
                let message = format!("{:#}", result.unwrap_err());
                assert!(message.contains("cannot start `claude`"), "{message}");
                assert!(message.contains("put it on PATH"), "{message}");
                assert!(message.contains("No such file or directory"), "{message}");
            }
        }
    }

    #[test]
    fn missing_claude_names_the_fix() {
        let bin = tempfile::tempdir().unwrap();
        let script = bin.path().join("claude");
        for expected in ["err", "ok"] {
            if expected == "ok" {
                std::fs::write(&script, "#!/bin/sh\nexit 0\n").unwrap();
                std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();
            }
            let output = Command::new(std::env::current_exe().unwrap())
                .env_clear()
                .env("PATH", bin.path())
                .env("EXPECTED", expected)
                .args([
                    "--exact",
                    "--ignored",
                    "claude_accounts::default_login::tests::start_claude_probe",
                ])
                .output()
                .unwrap();
            assert!(output.status.success());
            assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
        }
    }
}
