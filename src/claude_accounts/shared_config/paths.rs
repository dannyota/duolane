use std::collections::BTreeSet;
use std::collections::VecDeque;
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use rustix::fs::{self, AtFlags, FileType, Mode, OFlags};
use rustix::io::Errno;

use crate::claude_accounts::store;

pub(crate) const LINKED_DIRS: [&str; 8] = [
    "agents",
    "commands",
    "rules",
    "output-styles",
    "themes",
    "workflows",
    "hooks",
    "local-marketplace",
];

pub(crate) const COPIED_FILES: [&str; 4] = [
    "settings.json",
    "CLAUDE.md",
    "keybindings.json",
    "statusline.sh",
];

const MAX_SYMLINKS: usize = 40;
const MAX_LINK_BYTES: usize = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct FileId {
    pub(super) dev: u64,
    pub(super) ino: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ExpectKind {
    Directory,
    RegularFile,
    FileOrDirectory,
}

pub(super) enum OpenedSource {
    Directory(File, FileId),
    RegularFile(File, FileId, bool),
}

impl OpenedSource {
    pub(super) fn id(&self) -> FileId {
        match self {
            Self::Directory(_, id) | Self::RegularFile(_, id, _) => *id,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum LinkDestState {
    Absent,
    MatchingLink(FileId),
    ExistingReal,
}

#[cfg(target_os = "macos")]
fn stat_dev(stat: &fs::Stat) -> u64 {
    stat.st_dev as u64
}

#[cfg(not(target_os = "macos"))]
fn stat_dev(stat: &fs::Stat) -> u64 {
    stat.st_dev
}

pub(super) fn file_id(stat: &fs::Stat) -> FileId {
    FileId {
        dev: stat_dev(stat),
        ino: stat.st_ino,
    }
}

pub(super) fn current_uid() -> u32 {
    rustix::process::getuid().as_raw()
}

pub(super) fn check_dir_fd(file: &File, leaf: bool) -> Result<fs::Stat> {
    let stat = fs::fstat(file)?;
    ensure!(
        FileType::from_raw_mode(stat.st_mode) == FileType::Directory,
        "unsafe directory type"
    );
    let uid = current_uid();
    ensure!(
        stat.st_uid == uid || (!leaf && stat.st_uid == 0),
        "directory has wrong owner"
    );
    let mode = Mode::from_raw_mode(stat.st_mode);
    ensure!(
        !mode.intersects(Mode::WGRP | Mode::WOTH)
            || (!leaf && mode.contains(Mode::SVTX) && (stat.st_uid == 0 || stat.st_uid == uid)),
        "unsafe directory permissions (mode {:04o})",
        stat.st_mode & 0o7777
    );
    store::check_acl(file)?;
    Ok(stat)
}

pub(super) fn check_profile_root(file: &File) -> Result<fs::Stat> {
    let stat = fs::fstat(file)?;
    ensure!(
        FileType::from_raw_mode(stat.st_mode) == FileType::Directory,
        "unsafe profile directory type"
    );
    ensure!(
        stat.st_uid == current_uid(),
        "profile directory has wrong owner"
    );
    ensure!(
        stat.st_mode & 0o7777 == 0o700,
        "unsafe profile permissions (mode {:04o})",
        stat.st_mode & 0o7777
    );
    store::check_acl(file)?;
    Ok(stat)
}

pub(super) fn check_reg_fd(file: &File) -> Result<fs::Stat> {
    let stat = fs::fstat(file)?;
    ensure!(
        FileType::from_raw_mode(stat.st_mode) == FileType::RegularFile,
        "unsafe file type"
    );
    ensure!(stat.st_uid == current_uid(), "file has wrong owner");
    ensure!(
        stat.st_mode & 0o7022 == 0,
        "unsafe file permissions (mode {:04o})",
        stat.st_mode & 0o7777
    );
    ensure!(stat.st_nlink == 1, "unsafe file links");
    store::check_acl(file)?;
    Ok(stat)
}

pub(super) fn is_shared_skill_name(name: &OsStr) -> bool {
    let bytes = name.as_bytes();
    !bytes.is_empty()
        && !bytes.starts_with(b".")
        && !bytes.eq_ignore_ascii_case(b"synced")
        && !bytes.contains(&b'/')
        && !bytes.contains(&0)
}

pub(super) fn check_single_name(name: &OsStr) -> Result<()> {
    let bytes = name.as_bytes();
    ensure!(
        !bytes.is_empty()
            && bytes != b"."
            && bytes != b".."
            && !bytes.contains(&b'/')
            && !bytes.contains(&0),
        "invalid entry name"
    );
    Ok(())
}

pub(super) fn resolve_checked_home(home: &Path) -> Result<PathBuf> {
    match store::checked_canonical_dir(home, false)? {
        Some(canonical) => Ok(canonical),
        None => store::canonical_missing(home),
    }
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

pub(super) fn resolve_source(path: &Path, expect: ExpectKind) -> Result<Option<OpenedSource>> {
    let abs = std::path::absolute(path)?;
    let mut queue: VecDeque<Option<OsString>> = components(&abs).into_iter().map(Some).collect();
    let root = File::from(fs::open(
        "/",
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )?);
    check_dir_fd(&root, false)?;
    let mut stack = vec![root];
    let mut resolving: usize = 0;
    let mut links: usize = 0;
    let mut active_symlinks: Vec<FileId> = Vec::new();
    let uid = current_uid();

    while let Some(part) = queue.pop_front() {
        let Some(name) = part else {
            resolving -= 1;
            active_symlinks.pop();
            continue;
        };
        if name == ".." {
            if stack.len() > 1 {
                stack.pop();
            }
            continue;
        }
        let parent = stack.last().context("missing root directory")?;
        let is_final = !queue.iter().any(Option::is_some);
        let stat = match fs::statat(parent, &name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(stat) => stat,
            Err(Errno::NOENT) if resolving > 0 => bail!("source symlink target does not exist"),
            Err(Errno::NOENT) => return Ok(None),
            Err(err) => return Err(err.into()),
        };
        let file_type = FileType::from_raw_mode(stat.st_mode);
        if file_type == FileType::Symlink {
            let parent_stat = fs::fstat(parent)?;
            let allowed_owner = if parent_stat.st_uid == 0 {
                stat.st_uid == 0 || stat.st_uid == uid
            } else {
                stat.st_uid == uid
            };
            ensure!(allowed_owner, "source symlink has wrong owner");
            let id = file_id(&stat);
            ensure!(
                !active_symlinks.contains(&id),
                "source symlink cycle detected"
            );
            links += 1;
            ensure!(links <= MAX_SYMLINKS, "too many source symlinks");
            let mut buf = [0u8; MAX_LINK_BYTES];
            let len = fs::readlinkat_raw(parent, &name, &mut buf[..])?;
            ensure!(len < buf.len(), "source symlink target too long");
            let target = PathBuf::from(OsString::from_vec(buf[..len].to_vec()));
            if target.is_absolute() {
                stack.truncate(1);
            }
            resolving += 1;
            active_symlinks.push(id);
            queue.push_front(None);
            for component in components(&target).into_iter().rev() {
                queue.push_front(Some(component));
            }
            continue;
        }
        if !is_final {
            let child = File::from(fs::openat(
                parent,
                &name,
                OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::empty(),
            )?);
            check_dir_fd(&child, false)?;
            stack.push(child);
            continue;
        }
        match file_type {
            FileType::Directory => {
                ensure!(
                    expect != ExpectKind::RegularFile,
                    "expected regular source file, found directory"
                );
                let child = File::from(fs::openat(
                    parent,
                    &name,
                    OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                    Mode::empty(),
                )?);
                let fstat = check_dir_fd(&child, true)?;
                return Ok(Some(OpenedSource::Directory(child, file_id(&fstat))));
            }
            FileType::RegularFile => {
                ensure!(
                    expect != ExpectKind::Directory,
                    "expected source directory, found regular file"
                );
                let child = File::from(fs::openat(
                    parent,
                    &name,
                    OFlags::RDONLY
                        | OFlags::NOFOLLOW
                        | OFlags::NONBLOCK
                        | OFlags::CLOEXEC
                        | OFlags::NOCTTY,
                    Mode::empty(),
                )?);
                let fstat = check_reg_fd(&child)?;
                let executable = (fstat.st_mode & 0o100) != 0;
                return Ok(Some(OpenedSource::RegularFile(
                    child,
                    file_id(&fstat),
                    executable,
                )));
            }
            _ => bail!("unsafe source file type"),
        }
    }

    ensure!(
        expect != ExpectKind::RegularFile,
        "expected regular source file, found directory"
    );
    let dir = stack.pop().context("missing resolved directory")?;
    let fstat = check_dir_fd(&dir, true)?;
    Ok(Some(OpenedSource::Directory(dir, file_id(&fstat))))
}

pub(super) fn list_dir_entries(dir: &File) -> Result<Vec<OsString>> {
    check_dir_fd(dir, true)?;
    let dup = File::from(fs::openat(
        dir,
        ".",
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
    )?);
    let mut reader = fs::Dir::new(dup)?;
    let mut names = BTreeSet::new();
    while let Some(entry) = reader.read() {
        let entry = entry?;
        let bytes = entry.file_name().to_bytes();
        if bytes == b"." || bytes == b".." {
            continue;
        }
        names.insert(OsString::from_vec(bytes.to_vec()));
    }
    Ok(names.into_iter().collect())
}

pub(super) fn read_link_raw(parent: &File, name: &OsStr) -> Result<Vec<u8>> {
    let mut buf = [0u8; MAX_LINK_BYTES];
    let len = fs::readlinkat_raw(parent, name, &mut buf[..])?;
    ensure!(len < buf.len(), "symlink target too long");
    Ok(buf[..len].to_vec())
}

pub(super) fn inspect_link_dest(
    parent_dir: &File,
    name: &OsStr,
    expected_target: &Path,
    allow_real_file: bool,
) -> Result<LinkDestState> {
    check_single_name(name)?;
    check_dir_fd(parent_dir, true)?;
    let stat = match fs::statat(parent_dir, name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(stat) => stat,
        Err(Errno::NOENT) => return Ok(LinkDestState::Absent),
        Err(err) => return Err(err.into()),
    };
    match FileType::from_raw_mode(stat.st_mode) {
        FileType::Symlink => {
            ensure!(stat.st_uid == current_uid(), "profile link has wrong owner");
            let raw = read_link_raw(parent_dir, name)?;
            ensure!(
                raw.as_slice() == expected_target.as_os_str().as_bytes(),
                "profile link target mismatch"
            );
            Ok(LinkDestState::MatchingLink(file_id(&stat)))
        }
        FileType::Directory => {
            let child = File::from(fs::openat(
                parent_dir,
                name,
                OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::empty(),
            )?);
            check_dir_fd(&child, true)?;
            Ok(LinkDestState::ExistingReal)
        }
        FileType::RegularFile if allow_real_file => {
            let child = File::from(fs::openat(
                parent_dir,
                name,
                OFlags::RDONLY
                    | OFlags::NOFOLLOW
                    | OFlags::NONBLOCK
                    | OFlags::CLOEXEC
                    | OFlags::NOCTTY,
                Mode::empty(),
            )?);
            check_reg_fd(&child)?;
            Ok(LinkDestState::ExistingReal)
        }
        _ => bail!("unsafe profile destination type"),
    }
}

pub(super) fn open_profile_skills(profile_dir: &File, create: bool) -> Result<Option<File>> {
    check_profile_root(profile_dir)?;
    let created = if create {
        match fs::mkdirat(profile_dir, "skills", Mode::RWXU) {
            Ok(()) => Some(fs::statat(
                profile_dir,
                "skills",
                AtFlags::SYMLINK_NOFOLLOW,
            )?),
            Err(Errno::EXIST) => None,
            Err(err) => return Err(err.into()),
        }
    } else {
        None
    };
    let child = match fs::openat(
        profile_dir,
        "skills",
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    ) {
        Ok(fd) => File::from(fd),
        Err(Errno::NOENT) if created.is_none() => return Ok(None),
        Err(err) => {
            if let Some(stat) = &created {
                cleanup_created_dir(profile_dir, "skills", stat);
            }
            return Err(err.into());
        }
    };
    if created.is_some() {
        if let Err(err) = fs::fchmod(&child, Mode::RWXU) {
            if let Some(stat) = &created {
                cleanup_created_dir(profile_dir, "skills", stat);
            }
            return Err(err.into());
        }
        fs::fsync(profile_dir)?;
    }
    if let Err(err) = check_dir_fd(&child, true) {
        if let Some(stat) = &created {
            cleanup_created_dir(profile_dir, "skills", stat);
        }
        return Err(err);
    }
    Ok(Some(child))
}

fn cleanup_created_dir(parent: &File, name: &str, stat: &fs::Stat) {
    if let Ok(current) = fs::statat(parent, name, AtFlags::SYMLINK_NOFOLLOW)
        && file_id(&current) == file_id(stat)
        && FileType::from_raw_mode(current.st_mode) == FileType::Directory
    {
        let _ = fs::unlinkat(parent, name, AtFlags::REMOVEDIR);
    }
}

pub(super) fn create_managed_link(
    parent_dir: &File,
    name: &OsStr,
    target: &Path,
    expect_kind: ExpectKind,
    expected_source_id: FileId,
) -> Result<()> {
    check_single_name(name)?;
    check_dir_fd(parent_dir, true)?;
    let before = resolve_source(target, expect_kind)?.context("source disappeared before link")?;
    ensure!(
        before.id() == expected_source_id,
        "source identity changed during preparation"
    );
    fs::symlinkat(target, parent_dir, name)?;
    fs::fsync(parent_dir)?;
    let after = resolve_source(target, expect_kind)?.context("source disappeared after link")?;
    ensure!(
        after.id() == expected_source_id,
        "source identity changed during preparation"
    );
    ensure!(
        matches!(
            inspect_link_dest(parent_dir, name, target, true)?,
            LinkDestState::MatchingLink(_)
        ),
        "created link verification failed"
    );
    Ok(())
}

pub(super) fn unlink_stale_link(
    parent_dir: &File,
    name: &OsStr,
    expected_target: &Path,
    expected_link_id: FileId,
    expect_kind: ExpectKind,
) -> Result<()> {
    check_single_name(name)?;
    check_dir_fd(parent_dir, true)?;
    ensure!(
        resolve_source(expected_target, expect_kind)?.is_none(),
        "source appeared during stale link cleanup"
    );
    let stat = fs::statat(parent_dir, name, AtFlags::SYMLINK_NOFOLLOW)?;
    ensure!(
        FileType::from_raw_mode(stat.st_mode) == FileType::Symlink,
        "profile link changed before unlink"
    );
    ensure!(
        stat.st_uid == current_uid(),
        "profile link owner changed before unlink"
    );
    ensure!(
        file_id(&stat) == expected_link_id,
        "profile link identity changed before unlink"
    );
    let raw = read_link_raw(parent_dir, name)?;
    ensure!(
        raw.as_slice() == expected_target.as_os_str().as_bytes(),
        "profile link target changed before unlink"
    );
    fs::unlinkat(parent_dir, name, AtFlags::empty())?;
    fs::fsync(parent_dir)?;
    Ok(())
}

#[cfg(any(target_vendor = "apple", target_os = "linux", target_os = "android"))]
pub(super) fn rename_noreplace(
    from_dir: &File,
    from: &OsStr,
    to_dir: &File,
    to: &OsStr,
) -> Result<()> {
    fs::renameat_with(from_dir, from, to_dir, to, fs::RenameFlags::NOREPLACE)?;
    Ok(())
}

#[cfg(not(any(target_vendor = "apple", target_os = "linux", target_os = "android")))]
pub(super) fn rename_noreplace(_: &File, _: &OsStr, _: &File, _: &OsStr) -> Result<()> {
    bail!("atomic no-replace move unavailable on this platform")
}
