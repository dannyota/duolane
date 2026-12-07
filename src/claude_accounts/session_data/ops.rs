use std::ffi::OsStr;
use std::fs::File;
use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use rustix::fs::{self, AtFlags, FileType, Mode, OFlags};
use rustix::io::Errno;

use crate::claude_accounts::shared_config::paths::{
    check_dir_fd, check_profile_root, check_reg_fd_nlink, check_single_name, cleanup_created_dir,
    file_id, rename_noreplace_errno, stat_dev,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RenameKind {
    MoveToTarget,
    PublishExdev,
    MoveToBackup,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum MkdirKind {
    TargetRoot,
    TargetItem,
    ExdevDir,
    BackupDir,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ReadVerifyPoint {
    ExdevCopy,
    DedupCompare,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum UnlinkVerifyPoint {
    ExdevSource,
    Dedup,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DirRole {
    Home,
    ClaudeRoot,
    Target,
    Source,
    Backup,
    Profile,
}

pub(super) trait Ops {
    fn rename_noreplace(
        &mut self,
        kind: RenameKind,
        rel: &Path,
        from_dir: &File,
        from: &OsStr,
        to_dir: &File,
        to: &OsStr,
    ) -> std::result::Result<(), Errno>;

    fn mkdirat(
        &mut self,
        kind: MkdirKind,
        rel: &Path,
        parent: &File,
        name: &OsStr,
        mode: Mode,
    ) -> std::result::Result<(), Errno>;

    fn after_read_before_verify(&mut self, point: ReadVerifyPoint, rel: &Path) -> Result<()>;

    fn before_pre_unlink_verify(&mut self, point: UnlinkVerifyPoint, rel: &Path) -> Result<()>;

    fn fsync_file(&mut self, rel: &Path, file: &File) -> Result<()>;

    fn fsync_dir(&mut self, role: DirRole, rel: &Path, dir: &File) -> Result<()>;

    fn unlinkat(&mut self, rel: &Path, dir: &File, name: &OsStr, flags: AtFlags) -> Result<()>;

    fn after_phase1(&mut self) -> Result<()> {
        Ok(())
    }

    fn sleep(&mut self, duration: Duration) {
        std::thread::sleep(duration);
    }
}

pub(super) struct RealOps;

impl Ops for RealOps {
    fn rename_noreplace(
        &mut self,
        _: RenameKind,
        _: &Path,
        from_dir: &File,
        from: &OsStr,
        to_dir: &File,
        to: &OsStr,
    ) -> std::result::Result<(), Errno> {
        rename_noreplace_errno(from_dir, from, to_dir, to)
    }

    fn mkdirat(
        &mut self,
        _: MkdirKind,
        _: &Path,
        parent: &File,
        name: &OsStr,
        mode: Mode,
    ) -> std::result::Result<(), Errno> {
        fs::mkdirat(parent, name, mode)
    }

    fn after_read_before_verify(&mut self, _: ReadVerifyPoint, _: &Path) -> Result<()> {
        Ok(())
    }

    fn before_pre_unlink_verify(&mut self, _: UnlinkVerifyPoint, _: &Path) -> Result<()> {
        Ok(())
    }

    fn fsync_file(&mut self, _: &Path, file: &File) -> Result<()> {
        file.sync_all()?;
        Ok(())
    }

    fn fsync_dir(&mut self, _: DirRole, _: &Path, dir: &File) -> Result<()> {
        fs::fsync(dir)?;
        Ok(())
    }

    fn unlinkat(&mut self, _: &Path, dir: &File, name: &OsStr, flags: AtFlags) -> Result<()> {
        fs::unlinkat(dir, name, flags)?;
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct FileFingerprint {
    dev: u64,
    ino: u64,
    size: i64,
    mtime: i64,
    mtime_nsec: i64,
}

impl FileFingerprint {
    #[allow(clippy::unnecessary_cast)]
    pub(super) fn from_stat(stat: &fs::Stat) -> Self {
        Self {
            dev: stat_dev(stat),
            ino: stat.st_ino,
            size: stat.st_size as i64,
            mtime: stat.st_mtime as i64,
            mtime_nsec: stat.st_mtime_nsec as i64,
        }
    }
}

pub(super) fn safe_path(path: &Path) -> String {
    crate::text::filter_terminal_text(&path.to_string_lossy())
}

pub(crate) fn open_dir_nofollow(parent: &File, name: &OsStr, label: &Path) -> Result<File> {
    check_single_name(name).with_context(|| format!("invalid name {}", safe_path(label)))?;
    let dir = File::from(
        fs::openat(
            parent,
            name,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .with_context(|| format!("cannot safely open directory {}", safe_path(label)))?,
    );
    check_dir_fd(&dir, true).with_context(|| format!("unsafe directory {}", safe_path(label)))?;
    Ok(dir)
}

pub(super) fn open_reg_nofollow(
    parent: &File,
    name: &OsStr,
    require_single_link: bool,
    label: &Path,
) -> Result<(File, fs::Stat)> {
    check_single_name(name).with_context(|| format!("invalid name {}", safe_path(label)))?;
    let file = File::from(
        fs::openat(
            parent,
            name,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC | OFlags::NOCTTY,
            Mode::empty(),
        )
        .with_context(|| format!("cannot safely open file {}", safe_path(label)))?,
    );
    let stat = check_reg_fd_nlink(&file, require_single_link)
        .with_context(|| format!("unsafe file {}", safe_path(label)))?;
    Ok((file, stat))
}

pub(super) fn check_file_size(stat: &fs::Stat, max_file_bytes: u64, label: &Path) -> Result<u64> {
    let size = u64::try_from(stat.st_size)
        .with_context(|| format!("invalid file size for {}", safe_path(label)))?;
    ensure!(
        size <= max_file_bytes,
        "session file {} exceeds size limit ({} bytes)",
        safe_path(label),
        max_file_bytes
    );
    Ok(size)
}

pub(super) fn create_private_dir(
    kind: MkdirKind,
    rel: &Path,
    parent: &File,
    name: &OsStr,
    ops: &mut dyn Ops,
) -> Result<Option<(File, fs::Stat)>> {
    check_single_name(name).with_context(|| format!("invalid name {}", safe_path(rel)))?;
    check_dir_fd(parent, true)?;
    match ops.mkdirat(kind, rel, parent, name, Mode::RWXU) {
        Ok(()) => {}
        Err(Errno::EXIST) => return Ok(None),
        Err(err) => bail!("cannot create directory {}: {err}", safe_path(rel)),
    }
    let created = fs::statat(parent, name, AtFlags::SYMLINK_NOFOLLOW)
        .with_context(|| format!("cannot inspect created directory {}", safe_path(rel)))?;
    let child = match fs::openat(
        parent,
        name,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    ) {
        Ok(fd) => File::from(fd),
        Err(err) => {
            cleanup_created_dir(parent, name, &created);
            bail!("cannot safely open directory {}: {err}", safe_path(rel));
        }
    };
    let validated = fs::fchmod(&child, Mode::RWXU)
        .map_err(anyhow::Error::from)
        .and_then(|()| check_profile_root(&child));
    match validated {
        Ok(stat) => Ok(Some((child, stat))),
        Err(err) => {
            cleanup_created_dir(parent, name, &created);
            Err(err).with_context(|| format!("unsafe directory {}", safe_path(rel)))
        }
    }
}

pub(super) fn ensure_dir(
    parent: &File,
    name: &OsStr,
    strict_mode: bool,
    kind: MkdirKind,
    rel: &Path,
    ops: &mut dyn Ops,
) -> Result<(File, fs::Stat, bool)> {
    if let Some((child, stat)) = create_private_dir(kind, rel, parent, name, ops)? {
        return Ok((child, stat, true));
    }
    let child = File::from(
        fs::openat(
            parent,
            name,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .with_context(|| format!("cannot safely open directory {}", safe_path(rel)))?,
    );
    let validated = if strict_mode {
        check_profile_root(&child)
    } else {
        check_dir_fd(&child, true)
    };
    let stat = validated.with_context(|| format!("unsafe directory {}", safe_path(rel)))?;
    ensure!(
        FileType::from_raw_mode(stat.st_mode) == FileType::Directory,
        "unsafe directory type for {}",
        safe_path(rel)
    );
    Ok((child, stat, false))
}

pub(super) fn ensure_distinct_dirs(source: &File, target: &File, label: &Path) -> Result<()> {
    ensure!(
        file_id(&fs::fstat(source)?) != file_id(&fs::fstat(target)?),
        "session directory {} is the same directory as its migration target",
        safe_path(label)
    );
    Ok(())
}
