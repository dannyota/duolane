use std::fs::File;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use rustix::io::Errno;

use super::auth_overrides::reject_auth_overrides;
use super::default_login;
use super::identity::default_identity;
use super::session_data;
use super::shared_config;
use super::unix::{
    Profile, checked_target, current_selection, profile_expected, profile_names, registered,
    selector_dir,
};
use super::{LaunchEnvironment, valid_name};
use crate::account_store::{identity::identity, store};
use crate::paths;

const SELECTOR_LOCK_WAIT: Duration = Duration::from_secs(5);
const SELECTOR_LOCK_RETRY: Duration = Duration::from_millis(25);

pub(super) fn recheck_cwd(expected: &Path) -> Result<()> {
    ensure!(
        std::env::current_dir()?.canonicalize()? == expected,
        "working directory changed during launch"
    );
    Ok(())
}

fn acquire_selector_lock(
    dir: &File,
    timeout: Duration,
    retry: Duration,
    interrupted: &dyn Fn() -> bool,
) -> Result<File> {
    let file = store::open_private_lock(dir, ".selector.lock")?;
    let deadline = Instant::now() + timeout;
    loop {
        ensure!(!interrupted(), "switch interrupted");
        match rustix::fs::flock(&file, rustix::fs::FlockOperation::NonBlockingLockExclusive) {
            Ok(()) => return Ok(file),
            Err(Errno::INTR) => continue,
            Err(Errno::WOULDBLOCK) => {}
            Err(err) => return Err(err.into()),
        }
        let now = Instant::now();
        if now >= deadline {
            anyhow::bail!("selector lock is busy");
        }
        std::thread::sleep(retry.min(deadline.saturating_duration_since(now)));
    }
}

enum TargetKind {
    Default { _lock: File },
    Named(Profile),
}

pub(crate) struct PreparedTargetConfig {
    pub(crate) environment: LaunchEnvironment,
    pub(crate) disables_switching: bool,
    pub(crate) cleanup_note: Option<String>,
}

pub(crate) struct PreparedTarget {
    target: String,
    cwd: PathBuf,
    home: PathBuf,
    expected_identity: Option<String>,
    initial_identity: Option<String>,
    kind: TargetKind,
}

impl PreparedTarget {
    pub(crate) fn prepare_before_stop(
        target: &str,
        current: &str,
        expected_identity: Option<&str>,
        cwd: &Path,
        intercept_port: u16,
        intercept_password: &str,
    ) -> Result<Self> {
        ensure!(
            !std::env::var_os("CLAUDE_CONFIG_DIR").is_some_and(|v| !v.is_empty()),
            "CLAUDE_CONFIG_DIR overrides selection"
        );
        recheck_cwd(cwd)?;
        let profiles = registered()?;
        checked_target(target, &profile_names(&profiles))?;
        ensure!(
            target != current,
            "{target} is already in use by this session"
        );
        let home = paths::home_dir()?;
        if target == "default" {
            let lock = default_login::lock_default(true)?.context("selector unavailable")?;
            let actual = default_identity();
            if let Some(expected) = expected_identity {
                ensure!(
                    actual.as_deref() == Some(expected),
                    "profile changed or identity unknown; reload and retry"
                );
            }
            let _ = crate::intercept::settings_env::check_effective_user_settings_file(
                &home.join(".claude/settings.json"),
                intercept_port,
                intercept_password,
                false,
            )?;
            return Ok(Self {
                target: target.to_owned(),
                cwd: cwd.to_path_buf(),
                home,
                expected_identity: expected_identity.map(str::to_owned),
                initial_identity: actual,
                kind: TargetKind::Default { _lock: lock },
            });
        }
        reject_auth_overrides()?;
        let mut profile = profile_expected(target, false, expected_identity, false, false)?
            .context("unknown profile")?;
        let initial_identity = identity(&profile.dir)?;
        profile.recheck()?;
        session_data::check(&profile.dir, profile.path(), &home)?;
        shared_config::check_before_stop(
            &profile.dir,
            profile.path(),
            target,
            &home,
            intercept_port,
            intercept_password,
        )?;
        profile.set_cwd(cwd.to_path_buf());
        Ok(Self {
            target: target.to_owned(),
            cwd: cwd.to_path_buf(),
            home,
            expected_identity: expected_identity.map(str::to_owned),
            initial_identity,
            kind: TargetKind::Named(profile),
        })
    }

    pub(crate) fn target(&self) -> &str {
        &self.target
    }

    pub(crate) fn profile(&self) -> Option<&Profile> {
        match &self.kind {
            TargetKind::Default { .. } => None,
            TargetKind::Named(profile) => Some(profile),
        }
    }

    fn verify_identity(&self, actual: Option<&str>) -> Result<()> {
        if let Some(expected) = self.expected_identity.as_deref() {
            ensure!(
                actual == Some(expected),
                "profile changed or identity unknown; reload and retry"
            );
        } else if let Some(initial) = self.initial_identity.as_deref() {
            ensure!(actual == Some(initial), "profile changed during switch");
        }
        Ok(())
    }

    pub(crate) fn prepare_after_stop(
        &self,
        intercept_port: u16,
        intercept_password: &str,
        interrupted: &dyn Fn() -> bool,
    ) -> Result<PreparedTargetConfig> {
        ensure!(!interrupted(), "switch interrupted");
        recheck_cwd(&self.cwd)?;
        match &self.kind {
            TargetKind::Default { .. } => {
                let actual = default_identity();
                self.verify_identity(actual.as_deref())?;
                let check = crate::intercept::settings_env::check_effective_user_settings_file(
                    &self.home.join(".claude/settings.json"),
                    intercept_port,
                    intercept_password,
                    false,
                )?;
                Ok(PreparedTargetConfig {
                    environment: LaunchEnvironment::default(),
                    disables_switching: check.disables_switching,
                    cleanup_note: check.cleanup_note,
                })
            }
            TargetKind::Named(profile) => {
                profile.recheck()?;
                ensure!(
                    store::private_read(&profile.dir, ".duolane-ready", 64)?.is_some(),
                    "unknown profile"
                );
                let before = identity(&profile.dir)?;
                self.verify_identity(before.as_deref())?;
                let environment = shared_config::prepare_for_switch(
                    &profile.dir,
                    profile.path(),
                    &self.target,
                    &self.home,
                    intercept_port,
                )?;
                session_data::prepare(&profile.dir, profile.path(), &self.home, &mut |msg| {
                    eprintln!("{msg}")
                })?;
                let check = match profile.settings()? {
                    Some(bytes) => {
                        crate::intercept::settings_env::check_effective_user_settings_bytes(
                            &bytes,
                            &profile.path().join("settings.json").display().to_string(),
                            intercept_port,
                            intercept_password,
                            false,
                        )?
                    }
                    None => crate::intercept::settings_env::EffectiveUserCheck {
                        disables_switching: false,
                        cleanup_note: None,
                    },
                };
                ensure!(!interrupted(), "switch interrupted");
                recheck_cwd(&self.cwd)?;
                profile.recheck()?;
                ensure!(
                    store::private_read(&profile.dir, ".duolane-ready", 64)?.is_some(),
                    "unknown profile"
                );
                let after = identity(&profile.dir)?;
                self.verify_identity(after.as_deref())?;
                Ok(PreparedTargetConfig {
                    environment,
                    disables_switching: check.disables_switching,
                    cleanup_note: check.cleanup_note,
                })
            }
        }
    }

    pub(crate) fn save_selection_while_locked(self, interrupted: &dyn Fn() -> bool) -> Result<()> {
        self.save_selection_while_locked_with(SELECTOR_LOCK_WAIT, SELECTOR_LOCK_RETRY, interrupted)
    }

    fn save_selection_while_locked_with(
        self,
        timeout: Duration,
        retry: Duration,
        interrupted: &dyn Fn() -> bool,
    ) -> Result<()> {
        ensure!(!interrupted(), "switch interrupted");
        ensure!(
            self.target == "default" || valid_name(&self.target),
            "invalid profile name"
        );
        ensure!(
            !std::env::var_os("CLAUDE_CONFIG_DIR").is_some_and(|v| !v.is_empty()),
            "CLAUDE_CONFIG_DIR overrides selection"
        );
        match &self.kind {
            TargetKind::Default { .. } => {
                let actual = default_identity();
                self.verify_identity(actual.as_deref())?;
            }
            TargetKind::Named(profile) => {
                profile.recheck()?;
                ensure!(
                    store::private_read(&profile.dir, ".duolane-ready", 64)?.is_some(),
                    "unknown profile"
                );
                let actual = identity(&profile.dir)?;
                self.verify_identity(actual.as_deref())?;
            }
        }
        let dir = selector_dir(true)?.context("selector unavailable")?;
        let _selector_lock = acquire_selector_lock(&dir, timeout, retry, interrupted)?;
        ensure!(!interrupted(), "switch interrupted");
        let _ = current_selection()?;
        store::private_replace(&dir, ".selected", format!("{}\n", self.target).as_bytes())?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::process::Command;

    #[test]
    #[ignore]
    fn selection_under_held_profile_lock_probe() {
        let config = PathBuf::from(std::env::var_os("DUOLANE_CONFIG_DIR").unwrap());
        let home = PathBuf::from(std::env::var_os("HOME").unwrap());
        let project = PathBuf::from(std::env::var_os("TEST_PROJECT").unwrap())
            .canonicalize()
            .unwrap();
        std::env::set_current_dir(&project).unwrap();

        let accounts = config.join("claude-accounts");
        let backup = accounts.join("backup");
        std::fs::create_dir_all(&backup).unwrap();
        std::fs::set_permissions(&config, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::set_permissions(&accounts, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::set_permissions(&backup, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::write(backup.join(".duolane-ready"), b"ready\n").unwrap();
        std::fs::set_permissions(
            backup.join(".duolane-ready"),
            std::fs::Permissions::from_mode(0o600),
        )
        .unwrap();

        let key: String = project
            .as_os_str()
            .as_bytes()
            .iter()
            .map(|b| {
                if b.is_ascii_alphanumeric() {
                    *b as char
                } else {
                    '-'
                }
            })
            .collect();
        let source = home.join(".claude/projects").join(&key);
        std::fs::create_dir_all(&source).unwrap();
        std::fs::create_dir_all(backup.join("projects")).unwrap();
        std::fs::create_dir_all(backup.join(".duolane-projects")).unwrap();
        std::fs::set_permissions(
            backup.join(".duolane-projects"),
            std::fs::Permissions::from_mode(0o700),
        )
        .unwrap();
        symlink(
            source.canonicalize().unwrap(),
            backup.join("projects").join(&key),
        )
        .unwrap();
        std::fs::write(
            backup.join(".duolane-projects").join(&key),
            project.as_os_str().as_bytes(),
        )
        .unwrap();
        std::fs::set_permissions(
            backup.join(".duolane-projects").join(&key),
            std::fs::Permissions::from_mode(0o600),
        )
        .unwrap();

        let prepared =
            PreparedTarget::prepare_before_stop("backup", "default", None, &project, 18766, "toy")
                .unwrap();
        let accounts_dir = selector_dir(false).unwrap().unwrap();
        assert_eq!(
            store::lock_profile(&accounts_dir, "backup", false)
                .err()
                .map(|e| e.to_string())
                .as_deref(),
            Some("private store lock is busy")
        );
        assert_eq!(
            store::lock_profile(&accounts_dir, "backup", true)
                .err()
                .map(|e| e.to_string())
                .as_deref(),
            Some("private store lock is busy")
        );

        prepared
            .prepare_after_stop(18766, "toy", &|| false)
            .unwrap();
        assert!(!backup.join(".duolane-projects").exists());
        assert!(
            std::fs::symlink_metadata(backup.join("projects"))
                .unwrap()
                .file_type()
                .is_symlink()
        );
        prepared.save_selection_while_locked(&|| false).unwrap();

        assert_eq!(
            std::fs::read_to_string(accounts.join(".selected")).unwrap(),
            "backup\n"
        );
        assert!(store::lock_profile(&accounts_dir, "backup", false).is_ok());

        let held_selector = store::open_private_lock(&accounts_dir, ".selector.lock").unwrap();
        rustix::fs::flock(
            &held_selector,
            rustix::fs::FlockOperation::NonBlockingLockExclusive,
        )
        .unwrap();

        let timed_out_target =
            PreparedTarget::prepare_before_stop("default", "backup", None, &project, 18766, "toy")
                .unwrap();
        let err = timed_out_target
            .save_selection_while_locked_with(
                Duration::from_millis(60),
                Duration::from_millis(10),
                &|| false,
            )
            .unwrap_err();
        assert!(err.to_string().contains("selector lock is busy"));
        assert_eq!(
            std::fs::read_to_string(accounts.join(".selected")).unwrap(),
            "backup\n"
        );
        assert!(default_login::lock_default(false).unwrap().is_some());

        let interrupted_target =
            PreparedTarget::prepare_before_stop("default", "backup", None, &project, 18766, "toy")
                .unwrap();
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let trigger = stop.clone();
        let stopper = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(25));
            trigger.store(true, std::sync::atomic::Ordering::Release);
        });
        let started = Instant::now();
        let err = interrupted_target
            .save_selection_while_locked_with(
                Duration::from_secs(5),
                Duration::from_millis(10),
                &|| stop.load(std::sync::atomic::Ordering::Acquire),
            )
            .unwrap_err();
        stopper.join().unwrap();
        assert!(started.elapsed() < Duration::from_secs(2));
        assert!(err.to_string().contains("switch interrupted"));
        assert_eq!(
            std::fs::read_to_string(accounts.join(".selected")).unwrap(),
            "backup\n"
        );
        assert!(default_login::lock_default(false).unwrap().is_some());
        drop(held_selector);

        let back =
            PreparedTarget::prepare_before_stop("default", "backup", None, &project, 18766, "toy")
                .unwrap();
        assert_eq!(
            default_login::lock_default(false)
                .err()
                .map(|e| e.to_string())
                .as_deref(),
            Some("private store lock is busy")
        );
        back.prepare_after_stop(18766, "toy", &|| false).unwrap();
        back.save_selection_while_locked(&|| false).unwrap();
        assert_eq!(
            std::fs::read_to_string(accounts.join(".selected")).unwrap(),
            "default\n"
        );
        assert!(default_login::lock_default(false).unwrap().is_some());
    }

    #[test]
    fn selection_saves_under_held_profile_lock_without_relocking() {
        let root = tempfile::tempdir().unwrap();
        let config = root.path().join("config");
        let home = root.path().join("home");
        let project = root.path().join("project");
        std::fs::create_dir(&config).unwrap();
        std::fs::create_dir(&home).unwrap();
        std::fs::create_dir(&project).unwrap();
        assert!(
            Command::new(std::env::current_exe().unwrap())
                .env_clear()
                .env("TEST_ENV_SCRUBBED", "1")
                .env("DUOLANE_CONFIG_DIR", &config)
                .env("HOME", &home)
                .env("TEST_PROJECT", &project)
                .args([
                    "--exact",
                    "--ignored",
                    "claude_accounts::switch_target::tests::selection_under_held_profile_lock_probe",
                ])
                .status()
                .unwrap()
                .success()
        );
    }
}
