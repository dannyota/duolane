use super::store::AUTH_LIMIT;
use rustix::fs::{AtFlags, Dir, Mode, OFlags};
use rustix::io::Errno;
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{self, Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

static TEMP_FILE_SEQUENCE: AtomicU64 = AtomicU64::new(0);

#[cfg(target_os = "linux")]
const SEARCH: OFlags = OFlags::PATH;
#[cfg(target_os = "macos")]
const SEARCH: OFlags = OFlags::from_bits_retain(libc::O_SEARCH as u32);

pub(super) enum ReadError {
    Unusable(&'static str),
    Io(io::Error),
}

pub(super) fn open_dir(path: &Path) -> io::Result<File> {
    let flags = OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let opened = match rustix::fs::open(path, OFlags::RDONLY | flags, Mode::empty()) {
        Err(Errno::ACCESS) => rustix::fs::open(path, SEARCH | flags, Mode::empty()),
        opened => opened,
    };
    Ok(File::from(opened?))
}

pub(super) fn read(dir: &File, name: &OsStr) -> Result<Option<Vec<u8>>, ReadError> {
    let opened = rustix::fs::openat(
        dir,
        name,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC | OFlags::NOCTTY,
        Mode::empty(),
    );
    let file = match opened {
        Ok(file) => File::from(file),
        Err(Errno::NOENT) => return Ok(None),
        Err(error) => return Err(ReadError::Io(error.into())),
    };
    if !file.metadata().map_err(ReadError::Io)?.is_file() {
        return Err(ReadError::Unusable("not a regular file"));
    }
    let mut bytes = Vec::new();
    file.take(AUTH_LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(ReadError::Io)?;
    if bytes.len() as u64 > AUTH_LIMIT {
        return Err(ReadError::Unusable("larger than 256 KiB"));
    }
    Ok(Some(bytes))
}

fn temp_prefix(name: &OsStr) -> OsString {
    let mut prefix = OsString::from(".");
    prefix.push(name);
    prefix.push(".duolane-tmp.");
    prefix
}

pub(super) fn replace(dir: &File, name: &OsStr, bytes: &[u8]) -> io::Result<()> {
    let mut temp = temp_prefix(name);
    temp.push(format!(
        "{}.{}",
        std::process::id(),
        TEMP_FILE_SEQUENCE.fetch_add(1, Ordering::Relaxed)
    ));
    let written = write_new(dir, &temp, bytes)
        .and_then(|()| Ok(rustix::fs::renameat(dir, &temp, dir, name)?));
    if written.is_err() {
        let _ = rustix::fs::unlinkat(dir, &temp, AtFlags::empty());
    }
    written
}

fn write_new(dir: &File, name: &OsStr, bytes: &[u8]) -> io::Result<()> {
    let mode = Mode::RUSR | Mode::WUSR;
    let mut file = File::from(rustix::fs::openat(
        dir,
        name,
        OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        mode,
    )?);
    rustix::fs::fchmod(&file, mode)?;
    file.write_all(bytes)?;
    file.sync_all()
}

pub(super) fn lock_name(name: &OsStr) -> OsString {
    let mut lock = name.to_owned();
    lock.push(".duolane.lock");
    lock
}

pub(super) fn create_lock(dir: &File, name: &OsStr) -> io::Result<Option<File>> {
    match rustix::fs::openat(
        dir,
        name,
        OFlags::RDWR | OFlags::CREATE | OFlags::CLOEXEC,
        Mode::RUSR | Mode::WUSR,
    ) {
        Ok(file) => Ok(Some(File::from(file))),
        Err(Errno::NOENT) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

pub(super) fn remove_stale_temp_files(dir: &File, name: &OsStr) {
    use std::os::unix::ffi::OsStrExt;
    let prefix = temp_prefix(name);
    let Ok(entries) = Dir::read_from(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if entry.file_name().to_bytes().starts_with(prefix.as_bytes()) {
            let _ = rustix::fs::unlinkat(dir, entry.file_name(), AtFlags::empty());
        }
    }
}
