use anyhow::Result;
use std::fs::File;
use std::process::Command;

pub(crate) fn inherit_login_lock(command: &mut Command, lock: &File) -> Result<()> {
    use std::os::unix::process::CommandExt;
    let fd = rustix::io::fcntl_dupfd_cloexec(lock, 3)?;
    unsafe {
        command.pre_exec(move || {
            rustix::io::fcntl_setfd(&fd, rustix::io::FdFlags::empty()).map_err(Into::into)
        });
    }
    Ok(())
}
