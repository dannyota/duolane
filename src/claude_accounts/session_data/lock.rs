use std::fs::File;
use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use rustix::fs::{self, FlockOperation, Mode, OFlags, flock};
use rustix::io::Errno;

use super::ops::{Ops, safe_path};
use crate::claude_accounts::shared_config::paths::{check_dir_fd, file_id};
use crate::claude_accounts::store;

const POLL_INTERVAL: Duration = Duration::from_millis(50);
const LOCK_NAME: &str = ".session-migration.lock";

pub(super) struct MigrationLock {
    _file: File,
}

impl MigrationLock {
    pub(super) fn acquire(
        profile_dir: &File,
        profile_path: &Path,
        wait: Duration,
        ops: &mut dyn Ops,
    ) -> Result<Self> {
        let store_path = profile_path
            .parent()
            .context("profile path has no account store")?;
        let label = store_path.join(LOCK_NAME);
        let store_dir = File::from(
            fs::openat(
                profile_dir,
                "..",
                OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
                Mode::empty(),
            )
            .with_context(|| format!("cannot open account store {}", safe_path(store_path)))?,
        );
        check_dir_fd(&store_dir, true)
            .with_context(|| format!("unsafe account store {}", safe_path(store_path)))?;
        let named = fs::stat(store_path)
            .with_context(|| format!("cannot inspect account store {}", safe_path(store_path)))?;
        ensure!(
            file_id(&named) == file_id(&fs::fstat(&store_dir)?),
            "account store {} changed during launch",
            safe_path(store_path)
        );
        let file = store::open_private_lock(&store_dir, LOCK_NAME)
            .with_context(|| format!("cannot open {}", safe_path(&label)))?;
        let deadline = Instant::now() + wait;
        loop {
            match flock(&file, FlockOperation::NonBlockingLockExclusive) {
                Ok(()) => return Ok(Self { _file: file }),
                Err(Errno::WOULDBLOCK) => {}
                Err(Errno::INTR) => continue,
                Err(err) => bail!("cannot lock {}: {err}", safe_path(&label)),
            }
            let now = Instant::now();
            ensure!(
                now < deadline,
                "another session migration holds the lock on {}; retry the launch",
                safe_path(&label)
            );
            ops.sleep(POLL_INTERVAL.min(deadline - now));
        }
    }
}
