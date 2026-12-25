use super::commands::Held;
use crate::account_store::process::{inherit_login_lock, run_bounded, run_in_terminal};
use crate::account_store::store;
use crate::account_store::tree::list_entries_nofollow;
use anyhow::{Context, Result, bail};
use rustix::fs::{AtFlags, FileType};
use rustix::io::Errno;
use std::fs::File;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

pub(super) const RUN_LIMIT: Duration = Duration::from_secs(30);
const STOP_GRACE: Duration = Duration::from_secs(5);
const CONFIG: &[u8] = b"cli_auth_credentials_store = \"file\"\n";
const KEPT_VARIABLE: &str = "CODEX_CA_CERTIFICATE";
const DROPPED_PREFIXES: [&str; 3] = ["CODEX_", "OPENAI_", "DUOLANE_"];

pub(super) fn find() -> Result<PathBuf> {
    let found = std::env::var_os("PATH").and_then(|paths| {
        std::env::split_paths(&paths)
            .map(|dir| dir.join("codex"))
            .find(|path| {
                path.metadata()
                    .is_ok_and(|stat| stat.is_file() && stat.permissions().mode() & 0o111 != 0)
            })
    });
    let found = found.context("cannot find codex; install Codex CLI or put it on PATH")?;
    Ok(std::path::absolute(found)?)
}

pub(super) fn unsafe_entry(home: &File) -> Result<Option<std::ffi::OsString>> {
    for entry in list_entries_nofollow(home)? {
        let stat = match rustix::fs::statat(home, &entry, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(stat) => stat,
            Err(Errno::NOENT) => continue,
            Err(err) => return Err(err.into()),
        };
        let kind = FileType::from_raw_mode(stat.st_mode);
        let single_file = kind == FileType::RegularFile && stat.st_nlink == 1;
        if stat.st_uid != rustix::process::getuid().as_raw()
            || !(single_file || kind == FileType::Directory)
        {
            return Ok(Some(entry));
        }
    }
    Ok(None)
}

pub(super) struct Codex<'a> {
    pub(super) program: &'a Path,
    pub(super) home: &'a File,
    pub(super) path: &'a Path,
    pub(super) locks: &'a [&'a Held],
}

impl Codex<'_> {
    pub(super) fn check_entries(&self) -> Result<()> {
        if let Some(entry) = unsafe_entry(self.home)? {
            bail!(
                "refusing to run codex: {:?} is not a private file or directory",
                self.path.join(entry)
            );
        }
        Ok(())
    }

    pub(super) fn command(&self, args: &[&str]) -> Result<Command> {
        self.check_entries()?;
        store::replace_unread(self.home, "config.toml", CONFIG)?;
        let mut command = Command::new(self.program);
        command.args(args);
        for (name, _) in std::env::vars_os() {
            let bytes = name.as_encoded_bytes();
            let dropped = DROPPED_PREFIXES
                .iter()
                .any(|prefix| bytes.starts_with(prefix.as_bytes()));
            if dropped && name != KEPT_VARIABLE {
                command.env_remove(name);
            }
        }
        command.env("CODEX_HOME", self.path).current_dir(self.path);
        unsafe {
            command.pre_exec(|| {
                libc::umask(0o077);
                Ok(())
            });
        }
        for lock in self.locks {
            inherit_login_lock(&mut command, lock)?;
        }
        Ok(command)
    }

    pub(super) fn quiet(&self, args: &[&str]) -> Result<Command> {
        let mut command = self.command(args)?;
        command.stdout(Stdio::null()).stderr(Stdio::null());
        Ok(command)
    }

    pub(super) fn run_bounded(
        &self,
        mut command: Command,
        limit: Duration,
        cancelled: &AtomicBool,
    ) -> Result<Option<ExitStatus>> {
        let status = run_bounded(&mut command, limit, cancelled);
        self.settle(status, cancelled)
    }

    pub(super) fn run_in_terminal(
        &self,
        mut command: Command,
        cancelled: &AtomicBool,
    ) -> Result<Option<ExitStatus>> {
        let status = run_in_terminal(&mut command, cancelled, STOP_GRACE);
        self.settle(status, cancelled)
    }

    fn settle(
        &self,
        status: Result<Option<ExitStatus>>,
        cancelled: &AtomicBool,
    ) -> Result<Option<ExitStatus>> {
        let finished = !cancelled.load(Ordering::Relaxed)
            && matches!(&status, Ok(Some(status)) if status.code().is_some());
        if !finished {
            self.locks.iter().for_each(|lock| lock.keep_locked());
        }
        status
    }
}
