use std::fs::File;
use std::path::Path;

use anyhow::{Context, Result, ensure};
use rustix::fs;

use super::shared_config::paths::{file_id, resolve_checked_dir};
use crate::account_store::{store, tree::walk};

pub(super) fn check(profile_path: &Path, profile: &File, home: &Path) -> Result<()> {
    walk(profile, 0).context("profile cannot be removed safely; nothing changed")?;
    check_default_dir(profile_path, profile, home)
        .context("profile cannot be removed safely; nothing changed")
}

fn check_default_dir(profile_path: &Path, profile: &File, home: &Path) -> Result<()> {
    let home = resolve_checked_dir(home, false)
        .context("unsafe home directory")?
        .context("home directory does not exist")?;
    let Some(default_dir) = resolve_checked_dir(&home.canonical.join(".claude"), true)
        .context("unsafe default Claude directory")?
    else {
        return Ok(());
    };
    let profile_id = file_id(&fs::fstat(profile)?);
    let profile_canonical =
        store::checked_canonical_dir(profile_path, false)?.context("profile missing")?;
    ensure!(
        default_dir.id != profile_id && !default_dir.canonical.starts_with(&profile_canonical),
        "default Claude directory lies inside the profile"
    );
    Ok(())
}
