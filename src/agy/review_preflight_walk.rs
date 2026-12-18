use super::{Failure, Gate, Step};
use rustix::fs::{self, Mode, OFlags};
use std::{ffi::OsString, fs::File, os::unix::fs::MetadataExt};

fn search_flags() -> OFlags {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        OFlags::PATH | OFlags::DIRECTORY
    }
    #[cfg(target_os = "macos")]
    {
        OFlags::from_bits_retain(libc::O_SEARCH as _) | OFlags::DIRECTORY
    }
    #[cfg(not(any(target_os = "linux", target_os = "android", target_os = "macos")))]
    {
        OFlags::RDONLY | OFlags::DIRECTORY
    }
}

pub(super) fn open_search(root: &std::path::Path) -> Result<File, Failure> {
    fs::open(
        root,
        search_flags() | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map(File::from)
    .map_err(|_| Failure::WorkspacePath)
}

fn open_level(parent: &File, name: &OsString) -> Result<File, Failure> {
    fs::openat(
        parent,
        name,
        search_flags() | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map(File::from)
    .map_err(|_| Failure::WorkspacePath)
}

pub(super) fn handles(
    root: &File,
    components: &[OsString],
    dev: u64,
    ino: u64,
    gate: &Gate,
) -> Result<Vec<File>, Failure> {
    let mut handles = vec![root.try_clone().map_err(|_| Failure::WorkspacePath)?];
    for (index, name) in components.iter().enumerate() {
        if !gate(Step::Open(index)) {
            return Err(Failure::WorkspacePath);
        }
        let parent = handles.last().ok_or(Failure::WorkspacePath)?;
        let next = open_level(parent, name)?;
        handles.push(next);
    }
    let last = handles.last().ok_or(Failure::WorkspacePath)?;
    let meta = last.metadata().map_err(|_| Failure::WorkspacePath)?;
    if !meta.is_dir() || meta.dev() != dev || meta.ino() != ino {
        return Err(Failure::WorkspacePath);
    }
    fs::accessat(last, ".", fs::Access::EXEC_OK, fs::AtFlags::EACCESS)
        .map_err(|_| Failure::WorkspacePath)?;
    Ok(handles)
}
