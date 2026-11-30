use super::store;
use super::unix::{claude_command, selector_dir};
use anyhow::{Context, Result, ensure};
use std::fs::File;
use std::process::Command;

pub(super) fn login(expected: Option<&str>, absent: bool) -> Result<()> {
    ensure!(!absent, "profile already exists; reload and retry");
    ensure!(
        expected.is_none_or(|value| value == "default"),
        "profile changed or identity unknown; reload and retry"
    );
    let parent = selector_dir(true)?.context("profile unavailable")?;
    let lock = store::lock(&parent, ".profile-default.lock", false)?;
    let mut command = claude_command(None);
    command.args(["auth", "login", "--claudeai"]);
    inherit_login_lock(&mut command, &lock)?;
    let result = command.status().map_err(anyhow::Error::from);
    drop(command);
    let unlock = rustix::fs::flock(&lock, rustix::fs::FlockOperation::Unlock);
    let status = result?;
    unlock?;
    ensure!(status.success(), "Claude login failed");
    Ok(())
}

pub(super) fn inherit_login_lock(command: &mut Command, lock: &File) -> Result<()> {
    use std::os::unix::process::CommandExt;
    let fd = rustix::io::fcntl_dupfd_cloexec(lock, 3)?;
    unsafe {
        command.pre_exec(move || {
            rustix::io::fcntl_setfd(&fd, rustix::io::FdFlags::empty()).map_err(Into::into)
        });
    }
    Ok(())
}
