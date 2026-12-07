use std::fs::File;
use std::path::Path;

use anyhow::{Context, Result, ensure};
use rustix::fs;

use super::SHARED_SESSION_DIRS;
use super::ops::safe_path;
use crate::claude_accounts::shared_config::paths::{FileId, file_id};

fn ensure_names(path: &Path, id: FileId, what: &str) -> Result<()> {
    let stat =
        fs::stat(path).with_context(|| format!("cannot inspect {what} {}", safe_path(path)))?;
    ensure!(
        file_id(&stat) == id,
        "{what} {} changed during launch",
        safe_path(path)
    );
    Ok(())
}

pub(super) fn ensure_no_overlap(
    profile_path: &Path,
    profile_id: FileId,
    base_path: &Path,
    base_dir: &File,
    target_ids: &[Option<FileId>; 5],
) -> Result<()> {
    let account_store = profile_path
        .parent()
        .context("profile path has no account store")?;
    ensure_names(profile_path, profile_id, "profile directory")?;
    ensure_names(
        base_path,
        file_id(&fs::fstat(base_dir)?),
        "default Claude directory",
    )?;
    ensure!(
        !base_path.starts_with(account_store),
        "default Claude directory {} overlaps the profile directory or the duolane account store",
        safe_path(base_path)
    );
    for (idx, item) in SHARED_SESSION_DIRS.iter().enumerate() {
        let Some(id) = target_ids[idx] else {
            continue;
        };
        let item_path = base_path.join(item);
        ensure_names(&item_path, id, "default Claude directory item")?;
        ensure!(
            !profile_path.starts_with(&item_path),
            "profile directory lies inside the default Claude directory item {}",
            safe_path(&item_path)
        );
    }
    Ok(())
}
