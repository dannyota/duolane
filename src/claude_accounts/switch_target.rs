use std::ffi::OsString;
use std::fs::File;
use std::io::{IsTerminal, Write};
use std::os::fd::{AsFd, AsRawFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use rustix::io::Errno;

use super::auth_overrides::reject_auth_overrides;
use super::default_login;
use super::identity::{default_identity, identity};
use super::shared_config;
use super::store;
use super::transcripts;
use super::unix::{
    Profile, checked_target, current_selection, profile_expected, profile_names, registered,
    selector_dir,
};
use super::valid_name;
use crate::paths;

const CONFIRM_POLL_MS: libc::c_int = 50;
const SELECTOR_LOCK_WAIT: Duration = Duration::from_secs(5);
const SELECTOR_LOCK_RETRY: Duration = Duration::from_millis(25);

pub(super) fn resolve_default_dir(home: &Path) -> Result<PathBuf> {
    let default = home.join(".claude");
    match store::checked_canonical_dir(&default, false)? {
        Some(canonical) => Ok(canonical),
        None => store::canonical_missing(&default),
    }
}

pub(super) fn recheck_cwd(expected: &Path) -> Result<()> {
    ensure!(
        std::env::current_dir()?.canonicalize()? == expected,
        "working directory changed during launch"
    );
    Ok(())
}

pub(super) fn check_worktree_args(args: &[OsString]) -> Result<()> {
    for arg in args.iter().take_while(|arg| *arg != "--") {
        let bytes = arg.as_os_str().as_bytes();
        ensure!(
            bytes != b"--worktree"
                && !bytes.starts_with(b"--worktree=")
                && !bytes.starts_with(b"-w"),
            "worktree arguments are unsupported"
        );
    }
    Ok(())
}

pub(super) fn link_launch(
    profile: &Profile,
    default: &Path,
    cwd: &Path,
    confirm: impl FnOnce(&Path) -> Result<bool>,
) -> Result<()> {
    transcripts::link_project(&profile.dir, default, cwd, |source| {
        let approved = confirm(source)?;
        recheck_cwd(cwd)?;
        Ok(approved)
    })?;
    recheck_cwd(cwd)
}

fn read_confirmation_line<F: AsRawFd + AsFd>(
    input: &F,
    interrupted: &dyn Fn() -> bool,
) -> Result<bool> {
    let mut bytes = Vec::with_capacity(65);
    let mut byte = [0u8; 1];
    while bytes.len() < 65 {
        if interrupted() {
            anyhow::bail!("switch interrupted");
        }
        let mut pfd = libc::pollfd {
            fd: input.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        let ready = unsafe { libc::poll(&mut pfd, 1, CONFIRM_POLL_MS) };
        if ready < 0 {
            let err = std::io::Error::last_os_error();
            if err.kind() == std::io::ErrorKind::Interrupted {
                if interrupted() {
                    anyhow::bail!("switch interrupted");
                }
                continue;
            }
            return Err(err.into());
        }
        if ready == 0 {
            continue;
        }
        if interrupted() {
            anyhow::bail!("switch interrupted");
        }
        if pfd.revents & libc::POLLNVAL != 0 {
            anyhow::bail!("confirmation input unavailable");
        }
        match rustix::io::read(input, &mut byte) {
            Ok(0) => break,
            Ok(_) => {
                bytes.push(byte[0]);
                if byte[0] == b'\n' {
                    break;
                }
            }
            Err(Errno::INTR) => {
                if interrupted() {
                    anyhow::bail!("switch interrupted");
                }
            }
            Err(err) => return Err(err.into()),
        }
    }
    Ok(bytes == b"yes\n" || bytes == b"yes\r\n")
}

fn confirm_project_share(
    source: &Path,
    name: &str,
    interrupted: &dyn Fn() -> bool,
) -> Result<bool> {
    ensure!(!interrupted(), "switch interrupted");
    ensure!(
        std::io::stdin().is_terminal(),
        "project sharing requires terminal confirmation"
    );
    eprint!(
        "Share the whole folder {:?} with profile {:?}, including auto memory? History may be sent to this profile. Type yes to confirm: ",
        source, name
    );
    std::io::stderr().flush()?;
    let stdin = std::io::stdin();
    read_confirmation_line(&stdin, interrupted)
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
    pub(crate) extra_no_proxy: Vec<String>,
    pub(crate) disables_switching: bool,
    pub(crate) cleanup_note: Option<String>,
}

pub(crate) struct PreparedTarget {
    target: String,
    cwd: PathBuf,
    home: PathBuf,
    default_dir: PathBuf,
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
        args: &[OsString],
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
        let default_dir = resolve_default_dir(&home)?;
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
                default_dir,
                expected_identity: expected_identity.map(str::to_owned),
                initial_identity: actual,
                kind: TargetKind::Default { _lock: lock },
            });
        }
        reject_auth_overrides()?;
        ensure!(
            !std::env::var_os("CLAUDE_CODE_PROJECT_DIR_NAME").is_some_and(|v| !v.is_empty()),
            "CLAUDE_CODE_PROJECT_DIR_NAME is unsupported"
        );
        check_worktree_args(args)?;
        let mut profile = profile_expected(target, false, expected_identity, false, false)?
            .context("unknown profile")?;
        let initial_identity = identity(&profile.dir)?;
        profile.recheck()?;
        transcripts::check_project_before_stop(&profile.dir, &default_dir, cwd)?;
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
            default_dir,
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

    pub(crate) fn finish_after_stop(&mut self, interrupted: &dyn Fn() -> bool) -> Result<()> {
        ensure!(!interrupted(), "switch interrupted");
        recheck_cwd(&self.cwd)?;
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
                let before = identity(&profile.dir)?;
                self.verify_identity(before.as_deref())?;
                let target = self.target.clone();
                link_launch(profile, &self.default_dir, &self.cwd, |source| {
                    confirm_project_share(source, &target, interrupted)
                })?;
                ensure!(!interrupted(), "switch interrupted");
                recheck_cwd(&self.cwd)?;
                profile.recheck()?;
                ensure!(
                    store::private_read(&profile.dir, ".duolane-ready", 64)?.is_some(),
                    "unknown profile"
                );
                let after = identity(&profile.dir)?;
                self.verify_identity(after.as_deref())?;
            }
        }
        Ok(())
    }

    pub(crate) fn prepare_config_after_stop(
        &self,
        intercept_port: u16,
        intercept_password: &str,
    ) -> Result<PreparedTargetConfig> {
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
                    extra_no_proxy: Vec::new(),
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
                let extra_no_proxy = shared_config::prepare_for_switch(
                    &profile.dir,
                    profile.path(),
                    &self.target,
                    &self.home,
                    intercept_port,
                )?;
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
                profile.recheck()?;
                ensure!(
                    store::private_read(&profile.dir, ".duolane-ready", 64)?.is_some(),
                    "unknown profile"
                );
                let after = identity(&profile.dir)?;
                self.verify_identity(after.as_deref())?;
                Ok(PreparedTargetConfig {
                    extra_no_proxy,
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

        let mut prepared = PreparedTarget::prepare_before_stop(
            "backup",
            "default",
            None,
            &project,
            &[],
            18766,
            "toy",
        )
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

        prepared.finish_after_stop(&|| false).unwrap();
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

        let timed_out_target = PreparedTarget::prepare_before_stop(
            "default",
            "backup",
            None,
            &project,
            &[],
            18766,
            "toy",
        )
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

        let interrupted_target = PreparedTarget::prepare_before_stop(
            "default",
            "backup",
            None,
            &project,
            &[],
            18766,
            "toy",
        )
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

        let mut back = PreparedTarget::prepare_before_stop(
            "default",
            "backup",
            None,
            &project,
            &[],
            18766,
            "toy",
        )
        .unwrap();
        assert_eq!(
            default_login::lock_default(false)
                .err()
                .map(|e| e.to_string())
                .as_deref(),
            Some("private store lock is busy")
        );
        back.finish_after_stop(&|| false).unwrap();
        back.save_selection_while_locked(&|| false).unwrap();
        assert_eq!(
            std::fs::read_to_string(accounts.join(".selected")).unwrap(),
            "default\n"
        );
        assert!(default_login::lock_default(false).unwrap().is_some());
    }

    #[test]
    fn confirmation_read_wakes_on_shutdown_without_input() {
        use std::os::fd::FromRawFd;
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};

        let pipe = || -> (File, File) {
            let mut fds = [-1; 2];
            assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
            unsafe { (File::from_raw_fd(fds[0]), File::from_raw_fd(fds[1])) }
        };

        let (read_end, _write_end) = pipe();
        let stop = Arc::new(AtomicBool::new(false));
        let trigger = stop.clone();
        let stopper = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(30));
            trigger.store(true, Ordering::Release);
        });
        let started = Instant::now();
        let err = read_confirmation_line(&read_end, &|| stop.load(Ordering::Acquire)).unwrap_err();
        stopper.join().unwrap();
        assert!(started.elapsed() < Duration::from_secs(2));
        assert!(err.to_string().contains("switch interrupted"));

        let (read_yes, mut write_yes) = pipe();
        write_yes.write_all(b"yes\n").unwrap();
        assert!(read_confirmation_line(&read_yes, &|| false).unwrap());

        let (read_no, mut write_no) = pipe();
        write_no.write_all(b"no\n").unwrap();
        assert!(!read_confirmation_line(&read_no, &|| false).unwrap());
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
