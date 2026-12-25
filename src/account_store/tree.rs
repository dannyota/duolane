use std::ffi::OsString;
use std::fs::File;
use std::os::unix::ffi::OsStringExt;

use anyhow::{Result, ensure};
use rustix::fs::{self, FileType, Mode, OFlags};
use rustix::io::Errno;

pub(super) const MAX_REMOVAL_DEPTH: usize = 128;

pub(crate) fn list_entries_nofollow(dir: &File) -> Result<Vec<OsString>> {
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

pub(crate) fn walk(dir: &File, depth: usize) -> Result<()> {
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

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) fn open_owned_child(parent: &File, name: &str) -> Result<Option<File>> {
    super::access_hint::named(parent, name, "use directory", || {
        let dir = match fs::openat(
            parent,
            name,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        ) {
            Ok(fd) => File::from(fd),
            Err(Errno::NOENT) => return Ok(None),
            Err(err) => return Err(err.into()),
        };
        ensure!(
            fs::fstat(&dir)?.st_uid == rustix::process::getuid().as_raw(),
            "directory has wrong owner"
        );
        super::store::check_acl(&dir)?;
        Ok(Some(dir))
    })
}

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
mod tests {
    use super::*;

    #[test]
    fn a_directory_of_another_user_is_refused() {
        if rustix::process::getuid().is_root() {
            return;
        }
        let root = File::open("/").unwrap();
        let refused = open_owned_child(&root, "usr").unwrap_err();
        assert!(format!("{refused:#}").ends_with("directory has wrong owner"));
    }
}
