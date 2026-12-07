use anyhow::{Error, Result};
use rustix::fs::{self, Mode};
use rustix::io::Errno;
use std::ffi::OsStr;
use std::fs::File;
use std::path::Path;

fn owner_lacks_access(dir: &File) -> Option<Mode> {
    let stat = fs::fstat(dir).ok()?;
    let mode = Mode::from_raw_mode(stat.st_mode);
    let owned = stat.st_uid == rustix::process::getuid().as_raw();
    (owned && mode & Mode::RWXU != Mode::RWXU).then_some(mode)
}

fn owner_hint(dir: &Path, mode: Mode) -> String {
    let mode = mode.bits();
    format!(
        "directory {dir:?} is not accessible to its owner (mode {mode:04o}); if this is your private directory, use `chmod -- u+rwx <directory>`"
    )
}

pub(super) fn syscall(
    err: Errno,
    action: &str,
    path: &Path,
    parent: Option<(&File, &Path)>,
) -> Error {
    let hint = parent
        .filter(|_| err == Errno::ACCESS)
        .and_then(|(dir, dir_path)| Some(owner_hint(dir_path, owner_lacks_access(dir)?)));
    let context = match hint {
        Some(hint) => format!("cannot {action} {path:?}: {hint}"),
        None => format!("cannot {action} {path:?}"),
    };
    Error::new(std::io::Error::from(err)).context(context)
}

pub(super) fn child(
    err: Errno,
    action: &str,
    parent: &File,
    parent_path: &Path,
    name: &OsStr,
) -> Error {
    syscall(
        err,
        action,
        &parent_path.join(name),
        Some((parent, parent_path)),
    )
}

pub(super) fn ensure_owner_rwx(dir: &File, path: &Path) -> Result<()> {
    match owner_lacks_access(dir) {
        Some(mode) => Err(Error::msg(owner_hint(path, mode))),
        None => Ok(()),
    }
}

#[cfg(test)]
#[path = "access_hint_tests.rs"]
mod tests;
