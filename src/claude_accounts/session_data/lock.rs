use std::fs::File;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Result, bail, ensure};
use rustix::fs::{FlockOperation, flock};
use rustix::io::Errno;

use super::ops::safe_path;

const POLL_INTERVAL: Duration = Duration::from_millis(50);

pub(super) struct ClaudeDirLock<'a> {
    dir: &'a File,
}

impl<'a> ClaudeDirLock<'a> {
    pub(super) fn acquire(dir: &'a File, label: &Path, wait: Duration) -> Result<Self> {
        let deadline = Instant::now() + wait;
        loop {
            match flock(dir, FlockOperation::NonBlockingLockExclusive) {
                Ok(()) => return Ok(Self { dir }),
                Err(Errno::WOULDBLOCK) => {}
                Err(Errno::INTR) => continue,
                Err(err) => bail!("cannot lock {}: {err}", safe_path(label)),
            }
            let now = Instant::now();
            ensure!(
                now < deadline,
                "another session migration holds the lock on {}; retry the launch",
                safe_path(label)
            );
            thread::sleep(POLL_INTERVAL.min(deadline - now));
        }
    }
}

impl Drop for ClaudeDirLock<'_> {
    fn drop(&mut self) {
        let _ = flock(self.dir, FlockOperation::Unlock);
    }
}
