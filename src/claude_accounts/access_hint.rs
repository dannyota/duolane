use anyhow::{Error, Result, ensure};
use rustix::fs::{self, Mode};
use rustix::io::Errno;
use std::ffi::OsStr;
use std::fs::File;
use std::path::{Path, PathBuf};

fn owner_lacks_access(stat: &fs::Stat) -> Option<Mode> {
    let mode = Mode::from_raw_mode(stat.st_mode);
    let owned = stat.st_uid == rustix::process::getuid().as_raw();
    (owned && mode & Mode::RWXU != Mode::RWXU).then_some(mode)
}

fn owner_hint(dir: &Path, mode: Mode) -> String {
    let mode = mode.bits();
    format!(
        "directory {dir:?} does not grant its owner read, write and search (mode {mode:04o}); if this is your private directory, use `chmod -- u+rwx <directory>`"
    )
}

pub(super) fn syscall(
    err: Errno,
    action: &str,
    path: &Path,
    hint: Option<(fs::Stat, &Path)>,
) -> Error {
    let hint = hint
        .filter(|_| err == Errno::ACCESS)
        .and_then(|(stat, dir)| Some(owner_hint(dir, owner_lacks_access(&stat)?)));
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
    let hint = fs::fstat(parent).ok().map(|stat| (stat, parent_path));
    syscall(err, action, &parent_path.join(name), hint)
}

pub(super) fn open_child(
    err: Errno,
    action: &str,
    parent_path: &Path,
    name: &OsStr,
    stat: &fs::Stat,
) -> Error {
    let path = parent_path.join(name);
    syscall(err, action, &path, Some((*stat, &path)))
}

pub(super) fn check_symlink(
    stat: &fs::Stat,
    path: &Path,
    strict: bool,
    final_allowed: bool,
    links: usize,
) -> Result<()> {
    ensure!(!strict, "unsafe directory symlink {path:?}");
    ensure!(final_allowed, "unsafe final directory symlink {path:?}");
    ensure!(
        stat.st_uid == 0 || stat.st_uid == rustix::process::getuid().as_raw(),
        "symlink {path:?} has wrong owner"
    );
    ensure!(links <= 40, "too many directory symlinks at {path:?}");
    Ok(())
}

pub(super) fn ensure_owner_rwx(dir: &File, path: &Path) -> Result<()> {
    match owner_lacks_access(&fs::fstat(dir)?) {
        Some(mode) => Err(Error::msg(owner_hint(path, mode))),
        None => Ok(()),
    }
}

#[cfg(target_os = "macos")]
fn handle_path(dir: &File) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    let path = fs::getpath(dir).ok()?;
    Some(PathBuf::from(std::ffi::OsString::from_vec(
        path.into_bytes(),
    )))
}

#[cfg(target_os = "linux")]
fn handle_path(dir: &File) -> Option<PathBuf> {
    use std::os::fd::AsRawFd;
    std::fs::read_link(format!("/proc/self/fd/{}", dir.as_raw_fd())).ok()
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn handle_path(_: &File) -> Option<PathBuf> {
    None
}

pub(super) fn entry_path(dir: &File, name: &str) -> PathBuf {
    handle_path(dir).map_or_else(|| PathBuf::from(name), |path| path.join(name))
}

pub(super) fn file_error(dir: &File, name: &str, action: &str, err: Error) -> Error {
    err.context(format!("cannot {action} {:?}", entry_path(dir, name)))
}

#[cfg(test)]
#[path = "access_hint_tests.rs"]
mod tests;
