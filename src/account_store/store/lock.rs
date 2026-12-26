use super::{check_name, check_private};
use crate::account_store::access_hint;
use anyhow::{Result, bail};
use rustix::fs::{self, Mode, OFlags};
use rustix::io::Errno;
use std::fs::File;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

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

pub(crate) fn try_lock_shared(dir: &File, name: &str) -> Result<Option<File>> {
    let file = open_private_lock(dir, name)?;
    loop {
        match fs::flock(&file, fs::FlockOperation::NonBlockingLockShared) {
            Ok(()) => return Ok(Some(file)),
            Err(Errno::INTR) => {}
            Err(Errno::WOULDBLOCK) => return Ok(None),
            Err(err) => return Err(err.into()),
        }
    }
}

#[cfg(test)]
pub(crate) static LOCK_POLLS: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

pub(crate) fn lock_until(
    dir: &File,
    name: &str,
    deadline: Instant,
    cancelled: &AtomicBool,
) -> Result<Option<File>> {
    lock_until_with(dir, name, deadline, cancelled, || {
        #[cfg(test)]
        LOCK_POLLS.fetch_add(1, Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(10))
    })
}

pub(crate) fn lock_until_with(
    dir: &File,
    name: &str,
    deadline: Instant,
    cancelled: &AtomicBool,
    mut wait: impl FnMut(),
) -> Result<Option<File>> {
    let file = open_private_lock(dir, name)?;
    loop {
        if cancelled.load(Ordering::Relaxed) {
            bail!("interrupted");
        }
        match fs::flock(&file, fs::FlockOperation::NonBlockingLockExclusive) {
            Ok(()) => return Ok(Some(file)),
            Err(Errno::INTR) => {}
            Err(Errno::WOULDBLOCK) if Instant::now() < deadline => wait(),
            Err(Errno::WOULDBLOCK) => return Ok(None),
            Err(err) => return Err(err.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exclusive_lock_polls_until_the_deadline_or_a_cancel() {
        let root = tempfile::tempdir().unwrap();
        let dir = File::open(root.path()).unwrap();
        let far = Instant::now() + Duration::from_secs(60);
        let cancelled = AtomicBool::new(false);
        let mut held = lock_until_with(&dir, "lock", far, &cancelled, || {}).unwrap();
        assert!(held.is_some());
        let expired = lock_until_with(&dir, "lock", Instant::now(), &cancelled, || {
            panic!("waited after the deadline")
        });
        assert!(expired.unwrap().is_none());
        let mut waits = 0;
        let stopped = lock_until_with(&dir, "lock", far, &cancelled, || {
            waits += 1;
            assert!(waits == 1, "waited after the cancel");
            cancelled.store(true, Ordering::Relaxed);
        });
        assert!(stopped.is_err());
        cancelled.store(false, Ordering::Relaxed);
        let mut waits = 0;
        let taken = lock_until_with(&dir, "lock", far, &cancelled, || {
            waits += 1;
            drop(held.take());
        });
        assert!(taken.unwrap().is_some());
        assert!(waits == 1);
    }
}
