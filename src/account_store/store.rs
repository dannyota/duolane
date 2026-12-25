use super::access_hint;
use super::tree::{MAX_REMOVAL_DEPTH, list_entries_nofollow, open_owned_subdir_nofollow};
use anyhow::{Context, Result, bail, ensure};
use rustix::fs::{self, FileType, Mode, OFlags};
use rustix::io::Errno;
use std::collections::VecDeque;
use std::ffi::OsString;
use std::fs::File;
use std::io::{Read, Write};
use std::os::unix::ffi::OsStringExt;
use std::path::{Component, Path, PathBuf};

mod acl;
pub(crate) use acl::{check_acl, snapshot_acl};
mod lock;
#[cfg(test)]
pub(crate) use lock::{LOCK_POLLS, lock_profile_for_test};
pub(crate) use lock::{lock, lock_profile, open_private_lock, try_lock};
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) use lock::{lock_until, lock_until_with, try_lock_shared};
pub(crate) mod safe_mode;

fn check_directory(file: &File, leaf: bool, strict_hint: bool) -> Result<()> {
    let stat = fs::fstat(file)?;
    ensure!(
        FileType::from_raw_mode(stat.st_mode) == FileType::Directory,
        "unsafe directory type"
    );
    let uid = rustix::process::getuid().as_raw();
    ensure!(
        stat.st_uid == uid || (!leaf && stat.st_uid == 0),
        "directory has wrong owner"
    );
    ensure!(
        safe_mode::stat_is_safe(&stat, safe_mode::Kind::Directory { ancestor: !leaf }),
        "unsafe directory permissions (mode {:04o}); if this is your private directory, use `{}`, otherwise use a private config path",
        stat.st_mode & 0o7777,
        if strict_hint {
            "chmod -- 700 <directory>"
        } else {
            "chmod -- go-w <directory>"
        }
    );
    check_acl(file)?;
    Ok(())
}

fn components(path: &Path) -> VecDeque<OsString> {
    path.components()
        .filter_map(|part| match part {
            Component::Normal(name) => Some(name.to_os_string()),
            Component::ParentDir => Some("..".into()),
            _ => None,
        })
        .collect()
}

pub(crate) fn checked_dir(path: &Path, create: bool) -> Result<Option<File>> {
    Ok(walk(path, create, false, false)?.0)
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) fn checked_strict_dir(path: &Path, create: bool) -> Result<Option<File>> {
    let (dir, canonical) = walk(path, create, false, true)?;
    if let Some(dir) = &dir {
        ensure!(
            fs::fstat(dir)?.st_mode & 0o7777 == 0o700,
            "unsafe directory permissions for {:?} (mode {:04o}); if this is your private directory, use `chmod -- 700 <directory>`, otherwise use a private config path",
            canonical,
            fs::fstat(dir)?.st_mode & 0o7777
        );
    }
    Ok(dir)
}

pub(crate) fn checked_config_dir(path: &Path) -> Result<File> {
    walk(path, true, true, false)?
        .0
        .context("missing config directory")
}

pub(crate) fn checked_canonical_dir(path: &Path, create: bool) -> Result<Option<PathBuf>> {
    let (dir, canonical) = walk(path, create, true, false)?;
    Ok(dir.map(|_| canonical))
}

pub(crate) fn canonical_missing(path: &Path) -> Result<PathBuf> {
    Ok(walk(path, false, false, false)?.1)
}

#[cfg(target_os = "macos")]
fn checked_path(file: &File, canonical: PathBuf) -> Result<PathBuf> {
    resolved_path(file).with_context(|| format!("cannot resolve directory {canonical:?}"))
}

#[cfg(target_os = "macos")]
fn resolved_path(file: &File) -> Result<PathBuf> {
    let path = PathBuf::from(OsString::from_vec(fs::getpath(file)?.into_bytes()));
    let reopened = File::from(fs::open(
        &path,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )?);
    let a = fs::fstat(file)?;
    let b = fs::fstat(&reopened)?;
    ensure!(
        a.st_dev == b.st_dev && a.st_ino == b.st_ino,
        "directory changed during path resolution"
    );
    Ok(path)
}

#[cfg(not(target_os = "macos"))]
fn checked_path(_: &File, path: PathBuf) -> Result<PathBuf> {
    Ok(path)
}

fn walk(
    path: &Path,
    create: bool,
    allow_final_symlink: bool,
    strict: bool,
) -> Result<(Option<File>, PathBuf)> {
    let absolute = std::path::absolute(path).with_context(|| format!("cannot resolve {path:?}"))?;
    let mut queue: VecDeque<Option<OsString>> =
        components(&absolute).into_iter().map(Some).collect();
    let mut resolving = 0;
    let root = File::from(
        fs::open(
            "/",
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(|err| access_hint::syscall(err, "open", Path::new("/"), None))?,
    );
    check_directory(&root, false, false).context("directory \"/\"")?;
    let mut stack = vec![root];
    let mut canonical = PathBuf::from("/");
    let mut links = 0;
    while let Some(part) = queue.pop_front() {
        let Some(name) = part else {
            resolving -= 1;
            continue;
        };
        if name == ".." {
            if stack.len() > 1 {
                stack.pop();
                canonical.pop();
            }
            continue;
        }
        let parent = stack.last().context("missing root")?;
        let mut created = false;
        let at = canonical.join(&name);
        let stat = match fs::statat(parent, &name, fs::AtFlags::SYMLINK_NOFOLLOW) {
            Ok(stat) => stat,
            Err(Errno::NOENT) if resolving > 0 => {
                bail!("directory alias target {at:?} does not exist")
            }
            Err(Errno::NOENT) if !create => {
                canonical = checked_path(parent, canonical)?;
                canonical.push(&name);
                for part in queue {
                    let part =
                        part.with_context(|| format!("invalid missing directory path {path:?}"))?;
                    ensure!(part != "..", "invalid missing directory path {path:?}");
                    canonical.push(part);
                }
                return Ok((None, canonical));
            }
            Err(Errno::NOENT) => {
                match fs::mkdirat(parent, &name, Mode::RWXU) {
                    Ok(()) => created = true,
                    Err(Errno::EXIST) => {}
                    Err(err) => {
                        return Err(access_hint::child(err, "create", parent, &canonical, &name));
                    }
                }
                fs::statat(parent, &name, fs::AtFlags::SYMLINK_NOFOLLOW)
                    .map_err(|err| access_hint::child(err, "stat", parent, &canonical, &name))?
            }
            Err(err) => return Err(access_hint::child(err, "stat", parent, &canonical, &name)),
        };
        if FileType::from_raw_mode(stat.st_mode) == FileType::Symlink {
            ensure!(!strict, "unsafe directory symlink {at:?}");
            ensure!(
                allow_final_symlink || queue.iter().any(Option::is_some),
                "unsafe final directory symlink {at:?}"
            );
            ensure!(
                stat.st_uid == 0 || stat.st_uid == rustix::process::getuid().as_raw(),
                "symlink {at:?} has wrong owner"
            );
            links += 1;
            ensure!(links <= 40, "too many directory symlinks at {at:?}");
            let mut buf = [0u8; 4096];
            let len = fs::readlinkat_raw(parent, &name, &mut buf[..])
                .map_err(|err| access_hint::child(err, "read link", parent, &canonical, &name))?;
            ensure!(len < buf.len(), "directory symlink {at:?} too long");
            let target = PathBuf::from(OsString::from_vec(buf[..len].to_vec()));
            if target.is_absolute() {
                stack.truncate(1);
                canonical = PathBuf::from("/");
            }
            resolving += 1;
            queue.push_front(None);
            for part in components(&target).into_iter().rev() {
                queue.push_front(Some(part));
            }
            continue;
        }
        let child = match fs::openat(
            parent,
            &name,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        ) {
            Ok(fd) => File::from(fd),
            Err(err) => {
                if created {
                    cleanup_new_directory(parent, &name, &stat).with_context(|| {
                        format!("cannot clean up new directory {at:?} after open failed")
                    })?;
                    return Err(access_hint::syscall(err, "open new directory", &at, None));
                }
                return Err(access_hint::open_child(
                    err, "open", &canonical, &name, &stat,
                ));
            }
        };
        canonical.push(&name);
        check_directory(&child, false, strict && queue.is_empty())
            .map_err(|err| anyhow::anyhow!("directory {:?}: {err:#}", canonical))?;
        if created {
            fs::fchmod(&child, Mode::RWXU)
                .map_err(|err| access_hint::syscall(err, "chmod", &canonical, None))?;
        }
        stack.push(child);
    }
    let dir = stack.pop().context("missing root")?;
    check_directory(&dir, true, strict)
        .map_err(|err| anyhow::anyhow!("directory {:?}: {err:#}", canonical))?;
    if create && !strict {
        access_hint::ensure_owner_rwx(&dir, &canonical)?;
    }
    let canonical = checked_path(&dir, canonical)?;
    Ok((Some(dir), canonical))
}

fn cleanup_new_directory(dir: &File, name: &std::ffi::OsStr, stat: &fs::Stat) -> Result<()> {
    let current = fs::statat(dir, name, fs::AtFlags::SYMLINK_NOFOLLOW);
    if current.is_ok_and(|current| {
        current.st_dev == stat.st_dev
            && current.st_ino == stat.st_ino
            && FileType::from_raw_mode(current.st_mode) == FileType::Directory
    }) {
        fs::unlinkat(dir, name, fs::AtFlags::REMOVEDIR)
            .context("cannot clean up inaccessible new directory")?;
    }
    Ok(())
}

fn check_owned_directory(file: &File) -> Result<fs::Stat> {
    let stat = fs::fstat(file)?;
    ensure!(
        FileType::from_raw_mode(stat.st_mode) == FileType::Directory,
        "unsafe directory type"
    );
    ensure!(
        stat.st_uid == rustix::process::getuid().as_raw(),
        "directory has wrong owner"
    );
    Ok(stat)
}

fn check_private_directory(file: &File) -> Result<()> {
    let stat = check_owned_directory(file)?;
    ensure!(
        stat.st_mode & 0o7777 == 0o700,
        "unsafe directory permissions (mode {:04o})",
        stat.st_mode & 0o7777
    );
    check_acl(file)?;
    Ok(())
}

pub(crate) fn checked_private_child(dir: &File, name: &str, create: bool) -> Result<Option<File>> {
    access_hint::named(dir, name, "use private directory", || {
        private_child(dir, name, create)
    })
}

fn private_child(dir: &File, name: &str, create: bool) -> Result<Option<File>> {
    check_name(name)?;
    check_directory(dir, true, false)?;
    let created = if create {
        match fs::mkdirat(dir, name, Mode::RWXU) {
            Ok(()) => Some(fs::statat(dir, name, fs::AtFlags::SYMLINK_NOFOLLOW)?),
            Err(Errno::EXIST) => None,
            Err(err) => return Err(err.into()),
        }
    } else {
        None
    };
    let child = match fs::openat(
        dir,
        name,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    ) {
        Ok(fd) => File::from(fd),
        Err(Errno::NOENT) if created.is_none() => return Ok(None),
        Err(err) => {
            if let Some(stat) = &created {
                cleanup_new_directory(dir, name.as_ref(), stat)?;
            }
            return Err(err.into());
        }
    };
    if created.is_some()
        && let Err(err) = fs::fchmod(&child, Mode::RWXU)
    {
        if let Some(stat) = &created {
            let _ = cleanup_new_directory(dir, name.as_ref(), stat);
        }
        return Err(err.into());
    }
    if let Err(err) = check_private_directory(&child) {
        if let Some(stat) = &created {
            let _ = cleanup_new_directory(dir, name.as_ref(), stat);
        }
        return Err(err);
    }
    Ok(Some(child))
}

fn clear_dir_nofollow(dir: &File, depth: usize) -> Result<()> {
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
            let (sub, sub_stat) = open_owned_subdir_nofollow(dir, &entry)?;
            if (sub_stat.st_mode & 0o700) != 0o700 {
                fs::fchmod(&sub, Mode::RWXU)?;
            }
            clear_dir_nofollow(&sub, depth + 1)?;
            drop(sub);
            fs::unlinkat(dir, &entry, fs::AtFlags::REMOVEDIR)?;
        } else {
            fs::unlinkat(dir, &entry, fs::AtFlags::empty())?;
        }
    }
    Ok(())
}

pub(crate) fn remove_dir_tree_nofollow(parent: &File, name: &str, expected: &File) -> Result<()> {
    access_hint::named(parent, name, "remove", || {
        remove_tree(parent, name, expected)
    })
}

fn remove_tree(parent: &File, name: &str, expected: &File) -> Result<()> {
    check_name(name)?;
    check_directory(parent, true, false)?;
    let target = File::from(fs::openat(
        parent,
        name,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )?);
    check_owned_directory(&target)?;
    check_acl(&target)?;
    let a = fs::fstat(expected)?;
    let b = fs::fstat(&target)?;
    ensure!(
        a.st_dev == b.st_dev && a.st_ino == b.st_ino,
        "profile changed during removal"
    );
    fs::fchmod(&target, Mode::RWXU)?;
    clear_dir_nofollow(&target, 0)?;
    drop(target);
    let after = fs::statat(parent, name, fs::AtFlags::SYMLINK_NOFOLLOW)?;
    ensure!(
        FileType::from_raw_mode(after.st_mode) == FileType::Directory
            && after.st_dev == a.st_dev
            && after.st_ino == a.st_ino,
        "profile changed during removal"
    );
    fs::unlinkat(parent, name, fs::AtFlags::REMOVEDIR)?;
    fs::fsync(parent)?;
    Ok(())
}

pub(crate) fn list_private_child(parent: &File, name: &str) -> Result<Option<Vec<OsString>>> {
    let Some(dir) = checked_private_child(parent, name, false)? else {
        return Ok(None);
    };
    access_hint::named(parent, name, "list", || list_entries_nofollow(&dir)).map(Some)
}

pub(crate) fn private_create(dir: &File, name: &str, contents: &[u8]) -> Result<()> {
    private_create_with(dir, name, |file| {
        file.write_all(contents)?;
        Ok(())
    })
}

fn private_create_with(
    dir: &File,
    name: &str,
    write: impl FnOnce(&mut File) -> Result<()>,
) -> Result<()> {
    access_hint::named(dir, name, "create", || create_file(dir, name, write))
}

fn create_file(dir: &File, name: &str, write: impl FnOnce(&mut File) -> Result<()>) -> Result<()> {
    check_name(name)?;
    let temp = format!(".duolane-{}", uuid::Uuid::new_v4());
    let mut file = File::from(fs::openat(
        dir,
        temp.as_str(),
        OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::RUSR | Mode::WUSR,
    )?);
    let mut published = false;
    let result = (|| -> Result<()> {
        fs::fchmod(&file, Mode::RUSR | Mode::WUSR)?;
        check_private(&file)?;
        write(&mut file)?;
        file.sync_all()?;
        publish_new(dir, &temp, name)?;
        published = true;
        fs::fsync(dir)?;
        Ok(())
    })();
    if !published {
        let _ = fs::unlinkat(dir, temp.as_str(), fs::AtFlags::empty());
    }
    result
}

#[cfg(any(target_vendor = "apple", target_os = "linux", target_os = "android"))]
fn publish_new(dir: &File, temp: &str, name: &str) -> Result<()> {
    fs::renameat_with(dir, temp, dir, name, fs::RenameFlags::NOREPLACE)?;
    Ok(())
}

#[cfg(not(any(target_vendor = "apple", target_os = "linux", target_os = "android")))]
fn publish_new(_: &File, _: &str, _: &str) -> Result<()> {
    bail!("atomic no-replace publication unavailable on this platform")
}

fn check_name(name: &str) -> Result<()> {
    let mut parts = Path::new(name).components();
    ensure!(
        matches!(parts.next(), Some(Component::Normal(part)) if part == name)
            && parts.next().is_none(),
        "invalid file name"
    );
    Ok(())
}

fn check_private_mode(file: &File, exact: bool) -> Result<()> {
    let stat = fs::fstat(file)?;
    ensure!(
        FileType::from_raw_mode(stat.st_mode) == FileType::RegularFile,
        "unsafe file type"
    );
    ensure!(
        stat.st_uid == rustix::process::getuid().as_raw(),
        "file has wrong owner"
    );
    ensure!(
        if exact {
            stat.st_mode & 0o7777 == 0o600
        } else {
            stat.st_mode & 0o7077 == 0
        },
        "unsafe file permissions (mode {:04o})",
        stat.st_mode & 0o7777
    );
    ensure!(stat.st_nlink == 1, "unsafe file links");
    check_acl(file)?;
    Ok(())
}

pub(crate) fn check_private(file: &File) -> Result<()> {
    check_private_mode(file, true)
}

fn open_private_mode(dir: &File, name: &str, exact: bool) -> Result<Option<File>> {
    access_hint::named(dir, name, "use private file", || {
        open_private_raw(dir, name, exact)
    })
}

fn open_private_raw(dir: &File, name: &str, exact: bool) -> Result<Option<File>> {
    check_name(name)?;
    let file = match fs::openat(
        dir,
        name,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC | OFlags::NOCTTY,
        Mode::empty(),
    ) {
        Ok(fd) => File::from(fd),
        Err(Errno::NOENT) => return Ok(None),
        Err(err) => return Err(err.into()),
    };
    check_private_mode(&file, exact)?;
    Ok(Some(file))
}

fn open_private(dir: &File, name: &str) -> Result<Option<File>> {
    open_private_mode(dir, name, true)
}

pub(crate) fn open_existing_private_readonly(dir: &File, name: &str) -> Result<Option<File>> {
    open_private(dir, name)
}

pub(crate) fn private_remove(dir: &File, name: &str) -> Result<bool> {
    access_hint::named(dir, name, "remove", || {
        if open_private_raw(dir, name, true)?.is_none() {
            return Ok(false);
        }
        fs::unlinkat(dir, name, fs::AtFlags::empty())?;
        fs::fsync(dir)?;
        Ok(true)
    })
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) fn key_read(dir: &File, name: &str, limit: u64) -> Result<Option<Vec<u8>>> {
    read_private(dir, name, limit, false)
}

fn read_private(dir: &File, name: &str, limit: u64, exact: bool) -> Result<Option<Vec<u8>>> {
    access_hint::named(dir, name, "read", || {
        let Some(file) = open_private_raw(dir, name, exact)? else {
            return Ok(None);
        };
        let mut data = Vec::new();
        file.take(limit.checked_add(1).context("invalid size limit")?)
            .read_to_end(&mut data)?;
        ensure!(data.len() as u64 <= limit, "file exceeds size limit");
        Ok(Some(data))
    })
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) fn key_remove(dir: &File, name: &str) -> Result<bool> {
    access_hint::named(dir, name, "remove", || {
        if open_private_raw(dir, name, false)?.is_none() {
            return Ok(false);
        }
        fs::unlinkat(dir, name, fs::AtFlags::empty())?;
        fs::fsync(dir)?;
        Ok(true)
    })
}

pub(crate) fn settings_read(dir: &File, name: &str, limit: u64) -> Result<Option<Vec<u8>>> {
    access_hint::named(dir, name, "read", || read_settings(dir, name, limit))
}

fn read_settings(dir: &File, name: &str, limit: u64) -> Result<Option<Vec<u8>>> {
    check_name(name)?;
    let file = match fs::openat(
        dir,
        name,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC | OFlags::NOCTTY,
        Mode::empty(),
    ) {
        Ok(fd) => File::from(fd),
        Err(Errno::NOENT) => return Ok(None),
        Err(err) => return Err(err.into()),
    };
    let stat = fs::fstat(&file)?;
    ensure!(
        FileType::from_raw_mode(stat.st_mode) == FileType::RegularFile
            && stat.st_uid == rustix::process::getuid().as_raw()
            && stat.st_nlink == 1
            && safe_mode::stat_is_safe(&stat, safe_mode::Kind::RegularFile),
        "unsafe settings file"
    );
    check_acl(&file)?;
    let mut data = Vec::new();
    file.take(limit.checked_add(1).context("invalid size limit")?)
        .read_to_end(&mut data)?;
    ensure!(
        data.len() as u64 <= limit,
        "settings file exceeds size limit"
    );
    Ok(Some(data))
}

pub(crate) fn private_read(dir: &File, name: &str, limit: u64) -> Result<Option<Vec<u8>>> {
    read_private(dir, name, limit, true)
}

pub(crate) fn private_replace(dir: &File, name: &str, contents: &[u8]) -> Result<()> {
    private_replace_mode(dir, name, contents, Old::Private { exact: true })
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) fn key_replace(dir: &File, name: &str, contents: &[u8]) -> Result<()> {
    private_replace_mode(dir, name, contents, Old::Private { exact: false })
}

#[derive(Clone, Copy)]
enum Old {
    Private {
        exact: bool,
    },
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    Ignored,
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) fn replace_unread(dir: &File, name: &str, contents: &[u8]) -> Result<()> {
    private_replace_mode(dir, name, contents, Old::Ignored)
}

fn private_replace_mode(dir: &File, name: &str, contents: &[u8], old: Old) -> Result<()> {
    access_hint::named(dir, name, "replace", || {
        replace_file(dir, name, contents, old)
    })
}

fn replace_file(dir: &File, name: &str, contents: &[u8], old: Old) -> Result<()> {
    check_name(name)?;
    ensure!(name != ".duolane-lock", "reserved lock file name");
    let check_old = || match old {
        Old::Private { exact } => open_private_raw(dir, name, exact).map(drop),
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        Old::Ignored => Ok(()),
    };
    check_old()?;
    let temp = format!(".duolane-{}", uuid::Uuid::new_v4());
    let mut file = File::from(fs::openat(
        dir,
        temp.as_str(),
        OFlags::WRONLY
            | OFlags::CREATE
            | OFlags::EXCL
            | OFlags::NOFOLLOW
            | OFlags::NONBLOCK
            | OFlags::CLOEXEC,
        Mode::RUSR | Mode::WUSR,
    )?);
    let mut renamed = false;
    let result = (|| -> Result<()> {
        fs::fchmod(&file, Mode::RUSR | Mode::WUSR)?;
        check_private(&file)?;
        file.write_all(contents)?;
        file.sync_all()?;
        check_old()?;
        fs::renameat(dir, temp.as_str(), dir, name)?;
        renamed = true;
        fs::fsync(dir)?;
        Ok(())
    })();
    if result.is_err() && !renamed {
        let _ = fs::unlinkat(dir, temp.as_str(), fs::AtFlags::empty());
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::File;
    use std::os::unix::fs::{PermissionsExt, symlink};

    #[cfg(target_os = "macos")]
    #[test]
    fn claude_accounts_case_alias_resolves_same_path() {
        let root = tempfile::tempdir().unwrap();
        let config = root.path().join("Config");
        let alias = root.path().join("config");
        std::fs::create_dir(&config).unwrap();
        if !alias.exists() {
            return;
        }
        assert_eq!(
            canonical_missing(&config).unwrap(),
            canonical_missing(&alias).unwrap()
        );
        assert_eq!(
            canonical_missing(&config.join("missing")).unwrap(),
            canonical_missing(&alias.join("missing")).unwrap()
        );
    }

    #[test]
    fn claude_accounts_bounded_read_and_unsafe_files() {
        let root = tempfile::tempdir().unwrap();
        let dir = File::open(root.path()).unwrap();
        private_replace(&dir, "state", b"hello").unwrap();
        assert!(private_read(&dir, "state", 5).unwrap().unwrap() == b"hello");
        assert!(private_read(&dir, "state", 4).is_err());
        symlink("state", root.path().join("link")).unwrap();
        assert!(private_read(&dir, "link", 10).is_err());
        assert!(private_replace(&dir, "link", b"other").is_err());
        std::fs::hard_link(root.path().join("state"), root.path().join("hard")).unwrap();
        assert!(private_read(&dir, "state", 10).is_err());
        assert!(private_replace(&dir, "state", b"other").is_err());
        assert!(private_read(&dir, "../state", 10).is_err());
    }

    #[test]
    fn claude_accounts_private_create_is_atomic_and_no_clobber() {
        let root = tempfile::tempdir().unwrap();
        let dir = File::open(root.path()).unwrap();
        let result = private_create_with(&dir, "record", |file| {
            file.write_all(b"partial")?;
            assert!(!root.path().join("record").exists());
            anyhow::bail!("simulated write failure")
        });
        assert!(result.is_err());
        assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 0);
        let result = private_create_with(&dir, "record", |file| {
            file.write_all(b"replacement")?;
            std::fs::write(root.path().join("record"), b"original")?;
            std::fs::set_permissions(
                root.path().join("record"),
                std::fs::Permissions::from_mode(0o600),
            )?;
            Ok(())
        });
        assert!(result.is_err());
        assert!(private_read(&dir, "record", 20).unwrap().unwrap() == b"original");
        assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 1);
        std::fs::remove_file(root.path().join("record")).unwrap();
        private_create(&dir, "record", b"original").unwrap();
        assert!(private_create(&dir, "record", b"replacement").is_err());
        assert!(private_read(&dir, "record", 20).unwrap().unwrap() == b"original");
        assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 1);
    }

    #[test]
    fn claude_accounts_lock_excludes_until_release() {
        let root = tempfile::tempdir().unwrap();
        let dir = File::open(root.path()).unwrap();
        let held = try_lock(&dir).unwrap();
        assert!(private_replace(&dir, ".duolane-lock", b"replacement").is_err());
        assert!(try_lock(&dir).is_err());
        drop(held);
        try_lock(&dir).unwrap();
    }

    #[test]
    fn claude_accounts_canonical_missing_suffix_checks_aliases() {
        let root = tempfile::tempdir().unwrap();
        let real = root.path().join("real");
        std::fs::create_dir(&real).unwrap();
        symlink("real", root.path().join("alias")).unwrap();
        assert_eq!(
            canonical_missing(&root.path().join("alias/missing/deeper")).unwrap(),
            real.canonicalize().unwrap().join("missing/deeper")
        );
        symlink("absent", root.path().join("dangling")).unwrap();
        assert!(canonical_missing(&root.path().join("dangling/missing")).is_err());
        assert!(canonical_missing(&root.path().join("missing/../other")).is_err());
    }

    #[test]
    fn claude_accounts_dangling_alias_does_not_create_target() {
        let root = tempfile::tempdir().unwrap();
        symlink("missing", root.path().join("alias")).unwrap();
        assert!(checked_dir(&root.path().join("alias/state"), true).is_err());
        assert!(!root.path().join("missing").exists());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn claude_accounts_acl_rejects_allow_and_accepts_deny() {
        use std::process::Command;
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("state");
        std::fs::create_dir(&path).unwrap();
        let chmod = |spec: &str, path: &Path| {
            assert!(
                Command::new("/bin/chmod")
                    .env_clear()
                    .args(["+a", spec])
                    .arg(path)
                    .status()
                    .unwrap()
                    .success()
            );
        };
        chmod("everyone deny delete", &path);
        assert!(checked_dir(&path, false).unwrap().is_some());
        chmod("everyone allow write", &path);
        assert!(checked_dir(&path, false).is_err());
        let file = root.path().join("file");
        std::fs::write(&file, b"data").unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
        chmod("everyone allow write", &file);
        let dir = File::open(root.path()).unwrap();
        assert!(private_read(&dir, "file", 10).is_err());
        let inheriting = root.path().join("inheriting");
        std::fs::create_dir(&inheriting).unwrap();
        chmod("everyone allow write,file_inherit", &inheriting);
        let dir = File::open(&inheriting).unwrap();
        assert!(private_replace(&dir, "state", b"data").is_err());
        assert!(!inheriting.join("state").exists());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn claude_accounts_restrictive_umask_cleans_new_directory() {
        use std::process::Command;
        let status = Command::new(std::env::current_exe().unwrap())
            .env_clear()
            .args([
                "--exact",
                "--ignored",
                "account_store::store::tests::claude_accounts_umask_probe",
            ])
            .status()
            .unwrap();
        assert!(status.success());
    }

    #[cfg(target_os = "macos")]
    #[test]
    #[ignore]
    fn claude_accounts_umask_probe() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("new");
        let dir = File::open(root.path()).unwrap();
        let previous = rustix::process::umask(Mode::from_raw_mode(0o777));
        let result = checked_dir(&path, true);
        let child_result = checked_private_child(&dir, "child", true);
        rustix::process::umask(previous);
        assert!(result.is_err());
        assert!(!path.exists());
        assert!(child_result.is_err());
        assert!(!root.path().join("child").exists());
        let previous = rustix::process::umask(Mode::from_raw_mode(0o200));
        let restricted = checked_private_child(&dir, "restricted", true);
        rustix::process::umask(previous);
        let restricted = restricted.unwrap().unwrap();
        assert_eq!(
            restricted.metadata().unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert!(
            checked_private_child(&dir, "child", true)
                .unwrap()
                .is_some()
        );
        std::fs::set_permissions(
            root.path().join("child"),
            std::fs::Permissions::from_mode(0o000),
        )
        .unwrap();
        assert!(checked_private_child(&dir, "child", true).is_err());
        assert!(root.path().join("child").exists());
        std::fs::set_permissions(
            root.path().join("child"),
            std::fs::Permissions::from_mode(0o700),
        )
        .unwrap();
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn strict_writable_leaf_suggests_exact_private_mode() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().canonicalize().unwrap().join("private");
        std::fs::create_dir(&path).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o775)).unwrap();
        let error = checked_strict_dir(&path, false).unwrap_err().to_string();
        assert!(error.contains("chmod -- 700 <directory>"), "{error}");
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o775
        );
    }

    #[test]
    fn checked_dir_accepts_group_write_by_own_group() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("own-group");
        std::fs::create_dir(&path).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o775)).unwrap();
        fs::chown(&path, None, Some(rustix::process::getgid())).unwrap();
        assert!(checked_dir(&path, false).unwrap().is_some());
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o757)).unwrap();
        assert!(checked_dir(&path, false).is_err());
    }

    #[test]
    fn settings_read_accepts_group_write_by_own_group() {
        let root = tempfile::tempdir().unwrap();
        let dir = File::open(root.path()).unwrap();
        let path = root.path().join("settings.json");
        std::fs::write(&path, b"{}").unwrap();
        fs::chown(&path, None, Some(rustix::process::getgid())).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o664)).unwrap();
        let read = |limit| settings_read(&dir, "settings.json", limit);
        assert!(read(2).unwrap().unwrap() == b"{}");
        assert!(read(1).is_err());
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o646)).unwrap();
        assert!(read(2).is_err());
    }

    #[test]
    fn claude_accounts_checked_directory() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("new");
        assert!(checked_dir(&path, false).unwrap().is_none());
        assert!(checked_dir(&path, true).unwrap().is_some());
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o777)).unwrap();
        assert!(checked_dir(&path, false).is_err());
        symlink(&path, root.path().join("link")).unwrap();
        assert!(checked_dir(&root.path().join("link"), false).is_err());
    }

    #[test]
    fn remove_dir_tree_nofollow_unlinks_nested_symlinks_without_following_targets() {
        let root = tempfile::tempdir().unwrap();
        let parent_fd = File::open(root.path()).unwrap();
        let shared = root.path().join("shared");
        std::fs::create_dir_all(shared.join("nested")).unwrap();
        std::fs::write(shared.join("nested/keep.jsonl"), b"keep").unwrap();

        let profile = root.path().join("profile");
        std::fs::create_dir(&profile).unwrap();
        std::fs::set_permissions(&profile, std::fs::Permissions::from_mode(0o700)).unwrap();
        symlink(&shared, profile.join("plans")).unwrap();
        std::fs::create_dir_all(profile.join("projects/deep")).unwrap();
        symlink(&shared, profile.join("projects/deep/legacy")).unwrap();
        std::fs::write(profile.join("projects/deep/local.txt"), b"local").unwrap();

        let other = root.path().join("other");
        std::fs::create_dir(&other).unwrap();
        std::fs::set_permissions(&other, std::fs::Permissions::from_mode(0o700)).unwrap();
        let wrong_expected = File::open(&other).unwrap();
        assert!(remove_dir_tree_nofollow(&parent_fd, "profile", &wrong_expected).is_err());
        assert!(profile.exists());

        let expected = File::open(&profile).unwrap();
        remove_dir_tree_nofollow(&parent_fd, "profile", &expected).unwrap();
        assert!(!profile.exists());
        assert_eq!(
            std::fs::read(shared.join("nested/keep.jsonl")).unwrap(),
            b"keep"
        );
    }

    #[test]
    fn remove_dir_tree_nofollow_removes_an_owned_target_of_any_mode() {
        let root = tempfile::tempdir().unwrap();
        let parent = File::open(root.path()).unwrap();
        let mode = |mode| std::fs::Permissions::from_mode(mode);
        for bits in [0o500, 0o755] {
            let target = root.path().join("target");
            std::fs::create_dir(&target).unwrap();
            std::fs::write(target.join("entry"), b"x").unwrap();
            std::fs::set_permissions(&target, mode(bits)).unwrap();
            let expected = File::open(&target).unwrap();
            let result = remove_dir_tree_nofollow(&parent, "target", &expected);
            if target.exists() {
                std::fs::set_permissions(&target, mode(0o700)).unwrap();
            }
            result.unwrap();
            assert!(!target.exists());
        }
    }

    #[test]
    fn list_private_child_lists_only_a_private_directory() {
        let root = tempfile::tempdir().unwrap();
        let parent = File::open(root.path()).unwrap();
        let child = root.path().join("child");
        std::fs::create_dir(&child).unwrap();
        std::fs::write(child.join("entry"), b"").unwrap();
        std::fs::set_permissions(&child, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(list_private_child(&parent, "child").is_err());
        std::fs::set_permissions(&child, std::fs::Permissions::from_mode(0o700)).unwrap();
        let names = list_private_child(&parent, "child").unwrap().unwrap();
        assert!(names == ["entry"]);
        assert!(list_private_child(&parent, "absent").unwrap().is_none());
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn replace_unread_renames_over_a_link_or_a_public_file() {
        let root = tempfile::tempdir().unwrap();
        let dir = File::open(root.path()).unwrap();
        let outside = root.path().join("outside");
        std::fs::write(&outside, b"keep").unwrap();
        symlink(&outside, root.path().join("link")).unwrap();
        let public = root.path().join("public");
        std::fs::write(&public, b"old").unwrap();
        std::fs::set_permissions(&public, std::fs::Permissions::from_mode(0o000)).unwrap();
        for name in ["link", "public"] {
            replace_unread(&dir, name, b"new").unwrap();
            assert!(private_read(&dir, name, 3).unwrap().unwrap() == b"new");
        }
        assert!(std::fs::read(&outside).unwrap() == b"keep");
    }
}
