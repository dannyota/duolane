use std::ffi::OsString;
use std::fs::File;
use std::os::unix::ffi::OsStringExt;
use std::path::Path;

use anyhow::{Context, Result, ensure};
use rustix::fs::{self, FileType, Mode, OFlags};
use rustix::io::Errno;

use super::shared_config::paths::{file_id, resolve_checked_dir};
use super::store;

pub(super) fn check(profile_path: &Path, profile: &File, home: &Path) -> Result<()> {
    walk(profile, 0).context("profile cannot be removed safely; nothing changed")?;
    check_default_dir(profile_path, profile, home)
        .context("profile cannot be removed safely; nothing changed")
}

pub(super) const MAX_REMOVAL_DEPTH: usize = 128;

pub(super) fn list_entries_nofollow(dir: &File) -> Result<Vec<OsString>> {
    let dup = File::from(fs::openat(
        dir,
        ".",
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
    )?);
    let mut entries = Vec::new();
    let mut reader = fs::Dir::new(dup)?;
    while let Some(entry) = reader.read() {
        let entry = entry?;
        let bytes = entry.file_name().to_bytes();
        if bytes != b"." && bytes != b".." {
            entries.push(OsString::from_vec(bytes.to_vec()));
        }
    }
    Ok(entries)
}

pub(super) fn open_owned_subdir_nofollow(dir: &File, entry: &OsString) -> Result<(File, fs::Stat)> {
    let sub = File::from(fs::openat(
        dir,
        entry,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )?);
    let stat = fs::fstat(&sub)?;
    ensure!(
        FileType::from_raw_mode(stat.st_mode) == FileType::Directory
            && stat.st_uid == rustix::process::getuid().as_raw(),
        "unsafe directory inside profile during removal"
    );
    Ok((sub, stat))
}

fn walk(dir: &File, depth: usize) -> Result<()> {
    ensure!(
        depth <= MAX_REMOVAL_DEPTH,
        "profile directory nesting exceeds removal limit"
    );
    for entry in list_entries_nofollow(dir)? {
        let stat = match fs::statat(dir, &entry, fs::AtFlags::SYMLINK_NOFOLLOW) {
            Ok(stat) => stat,
            Err(Errno::NOENT) => continue,
            Err(err) => return Err(err.into()),
        };
        if FileType::from_raw_mode(stat.st_mode) == FileType::Directory {
            let (sub, _) = open_owned_subdir_nofollow(dir, &entry)?;
            walk(&sub, depth + 1)?;
        }
    }
    Ok(())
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
