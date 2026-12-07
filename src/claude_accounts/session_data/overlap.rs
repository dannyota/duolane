use std::fs::File;

use anyhow::{Result, ensure};
use rustix::fs::{self, Mode, OFlags};

use super::SHARED_SESSION_DIRS;
use crate::claude_accounts::shared_config::paths::{FileId, file_id};

const MAX_ANCESTORS: usize = 4096;

fn ancestor_ids(dir: &File) -> Result<Vec<FileId>> {
    let mut current = File::from(fs::openat(
        dir,
        ".",
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
    )?);
    let mut ids = vec![file_id(&fs::fstat(&current)?)];
    while ids.len() < MAX_ANCESTORS {
        let parent = File::from(fs::openat(
            &current,
            "..",
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
            Mode::empty(),
        )?);
        let id = file_id(&fs::fstat(&parent)?);
        if ids.last() == Some(&id) {
            return Ok(ids);
        }
        ids.push(id);
        current = parent;
    }
    anyhow::bail!("directory nesting exceeds {MAX_ANCESTORS} levels")
}

pub(super) fn ensure_no_overlap(
    profile_dir: &File,
    profile_id: FileId,
    base_dir: &File,
    target_ids: &[Option<FileId>; 5],
) -> Result<()> {
    let profile_chain = ancestor_ids(profile_dir)?;
    let account_store = profile_chain.get(1).copied();
    ensure!(
        !ancestor_ids(base_dir)?
            .iter()
            .any(|id| *id == profile_id || Some(*id) == account_store),
        "default Claude directory overlaps the profile directory or the duolane account store"
    );
    for (idx, item) in SHARED_SESSION_DIRS.iter().enumerate() {
        ensure!(
            target_ids[idx].is_none_or(|id| !profile_chain.contains(&id)),
            "profile directory lies inside the default Claude directory item {item}"
        );
    }
    Ok(())
}
