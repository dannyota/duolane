use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use anyhow::{Context, Result, bail, ensure};
use rustix::fs::{self, AtFlags, FileType};

use crate::claude_accounts::session_data::open_dir_nofollow;
use crate::claude_accounts::shared_config::paths::{
    check_profile_root, current_uid, file_id, list_dir_entries_bounded, read_link_raw,
    resolve_checked_dir,
};
use crate::claude_accounts::store;

const MAX_FOLDER_BYTES: usize = 200;

pub(super) fn remove_probe_project(home: &Path, config: Option<&Path>, work: &Path) {
    let _ = try_remove(home, config, work);
}

fn folder_name(work: &Path) -> Option<OsString> {
    let bytes = work.as_os_str().as_bytes();
    if !bytes.is_ascii() || bytes.len() > MAX_FOLDER_BYTES {
        return None;
    }
    let name = bytes
        .iter()
        .map(|byte| {
            if byte.is_ascii_alphanumeric() {
                *byte
            } else {
                b'-'
            }
        })
        .collect::<Vec<_>>();
    Some(OsString::from(String::from_utf8(name).ok()?))
}

fn projects_dir(home: &Path, config: Option<&Path>) -> Result<File> {
    let home = resolve_checked_dir(&std::path::absolute(home)?, false)?
        .context("home missing")?
        .canonical;
    let claude = home.join(".claude");
    let projects = Path::new("projects");
    if let Some(config) = config {
        let profile = store::checked_dir(config, false)?.context("profile missing")?;
        check_profile_root(&profile)?;
        let stat = fs::statat(&profile, "projects", AtFlags::SYMLINK_NOFOLLOW)?;
        match FileType::from_raw_mode(stat.st_mode) {
            FileType::Directory => {
                return open_dir_nofollow(&profile, OsStr::new("projects"), projects);
            }
            FileType::Symlink => {
                ensure!(
                    stat.st_uid == current_uid(),
                    "projects link has wrong owner"
                );
                let raw = read_link_raw(&profile, OsStr::new("projects"))?;
                ensure!(
                    raw.as_slice() == claude.join("projects").as_os_str().as_bytes(),
                    "projects link target differs"
                );
            }
            _ => bail!("unexpected projects type"),
        }
    }
    let claude = resolve_checked_dir(&claude, true)?.context("default directory missing")?;
    open_dir_nofollow(&claude.dir, OsStr::new("projects"), projects)
}

fn try_remove(home: &Path, config: Option<&Path>, work: &Path) -> Result<()> {
    let name = folder_name(work).context("folder name not derivable")?;
    let projects = projects_dir(home, config)?;
    let label = Path::new("projects");
    let folder = open_dir_nofollow(&projects, &name, label)?;
    ensure!(
        list_dir_entries_bounded(&folder, 1)? == [OsString::from("memory")],
        "project folder holds other entries"
    );
    let memory = open_dir_nofollow(&folder, OsStr::new("memory"), label)?;
    ensure!(
        list_dir_entries_bounded(&memory, 0)?.is_empty(),
        "memory is not empty"
    );
    ensure!(
        same_entry(&folder, "memory", &memory)? && same_entry(&projects, &name, &folder)?,
        "project folder changed"
    );
    fs::unlinkat(&folder, "memory", AtFlags::REMOVEDIR)?;
    fs::unlinkat(&projects, &name, AtFlags::REMOVEDIR)?;
    Ok(())
}

fn same_entry(parent: &File, name: impl AsRef<OsStr>, opened: &File) -> Result<bool> {
    let current = fs::statat(parent, name.as_ref(), AtFlags::SYMLINK_NOFOLLOW)?;
    Ok(file_id(&current) == file_id(&fs::fstat(opened)?))
}

#[cfg(test)]
#[path = "live_usage_cleanup_tests.rs"]
mod tests;
