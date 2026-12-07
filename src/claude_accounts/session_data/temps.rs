use std::ffi::OsString;
use std::fs::File;
use std::os::unix::ffi::OsStringExt;
use std::path::Path;

use anyhow::Result;
use rustix::fs::{self, AtFlags, FileType, Mode, OFlags};
use rustix::io::Errno;

use super::ops::Ops;
use crate::claude_accounts::shared_config::paths::current_uid;

pub(super) const TEMP_PREFIX: &str = ".duolane-migrate-";

pub(super) fn is_migrate_temp_name(name: &[u8]) -> bool {
    let Some(rest) = name.strip_prefix(TEMP_PREFIX.as_bytes()) else {
        return false;
    };
    std::str::from_utf8(rest)
        .ok()
        .and_then(|text| {
            uuid::Uuid::parse_str(text)
                .ok()
                .filter(|id| id.hyphenated().to_string() == text)
        })
        .is_some()
}

fn is_not_found(err: &anyhow::Error) -> bool {
    err.chain().any(|cause| {
        cause.downcast_ref::<Errno>() == Some(&Errno::NOENT)
            || cause
                .downcast_ref::<std::io::Error>()
                .is_some_and(|io| io.kind() == std::io::ErrorKind::NotFound)
    })
}

pub(super) fn remove_leftover_temps(
    dir: &File,
    rel_dir: &Path,
    max_entries: usize,
    ops: &mut dyn Ops,
) -> Result<bool> {
    let dup = File::from(fs::openat(
        dir,
        ".",
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
    )?);
    let mut reader = fs::Dir::new(dup)?;
    let mut leftovers: Vec<OsString> = Vec::new();
    let mut scanned = 0;
    while scanned < max_entries {
        let Some(entry) = reader.read() else {
            break;
        };
        let bytes = entry?.file_name().to_bytes().to_vec();
        if bytes == b"." || bytes == b".." {
            continue;
        }
        scanned += 1;
        if is_migrate_temp_name(&bytes) {
            leftovers.push(OsString::from_vec(bytes));
        }
    }
    let mut removed = false;
    for name in leftovers {
        let stat = match fs::statat(dir, &name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(stat) => stat,
            Err(Errno::NOENT) => {
                removed = true;
                continue;
            }
            Err(err) => return Err(err.into()),
        };
        if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile
            || stat.st_uid != current_uid()
        {
            continue;
        }
        match ops.unlinkat(&rel_dir.join(&name), dir, &name, AtFlags::empty()) {
            Ok(()) => removed = true,
            Err(err) if is_not_found(&err) => removed = true,
            Err(err) => return Err(err),
        }
    }
    Ok(removed)
}
