use super::{check_name, check_private};
use crate::account_store::access_hint;
use anyhow::{Result, bail};
use rustix::fs::{self, Mode, OFlags};
use rustix::io::Errno;
use std::fs::File;

pub(crate) fn try_lock(dir: &File) -> Result<File> {
    lock(dir, ".duolane-lock", false)
}

pub(crate) fn lock(dir: &File, name: &str, blocking: bool) -> Result<File> {
    lock_mode(dir, name, blocking, false)
}

pub(crate) fn lock_profile(dir: &File, name: &str, shared: bool) -> Result<File> {
    lock_mode(dir, &format!(".profile-{name}.lock"), false, shared)
}

#[cfg(test)]
pub(crate) fn lock_profile_for_test(dir: &File, name: &str, shared: bool) -> Result<File> {
    lock_profile(dir, name, shared)
}

pub(crate) fn open_private_lock(dir: &File, name: &str) -> Result<File> {
    check_name(name)?;
    let flags =
        OFlags::RDWR | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC | OFlags::NOCTTY;
    let file = match fs::openat(
        dir,
        name,
        flags | OFlags::CREATE | OFlags::EXCL,
        Mode::RUSR | Mode::WUSR,
    ) {
        Ok(fd) => {
            let file = File::from(fd);
            fs::fchmod(&file, Mode::RUSR | Mode::WUSR)?;
            file
        }
        Err(Errno::EXIST) => File::from(
            fs::openat(dir, name, flags, Mode::empty())
                .map_err(|err| access_hint::file_error(dir, name, "open", err.into()))?,
        ),
        Err(err) => return Err(access_hint::file_error(dir, name, "create", err.into())),
    };
    check_private(&file)
        .map_err(|err| access_hint::file_error(dir, name, "use private file", err))?;
    Ok(file)
}

fn lock_mode(dir: &File, name: &str, blocking: bool, shared: bool) -> Result<File> {
    let file = open_private_lock(dir, name)?;
    loop {
        let operation = match (shared, blocking) {
            (true, false) => fs::FlockOperation::NonBlockingLockShared,
            (true, true) => fs::FlockOperation::LockShared,
            (false, true) => fs::FlockOperation::LockExclusive,
            (false, false) => fs::FlockOperation::NonBlockingLockExclusive,
        };
        match fs::flock(&file, operation) {
            Ok(()) => return Ok(file),
            Err(Errno::INTR) => continue,
            Err(Errno::WOULDBLOCK) => bail!("private store lock is busy"),
            Err(err) => return Err(err.into()),
        }
    }
}
