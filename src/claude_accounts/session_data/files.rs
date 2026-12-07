use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{ErrorKind, Read, Write};
use std::path::Path;

use anyhow::{Context, Result, bail, ensure};
use rustix::fs::{self, AtFlags, FileType, Mode, OFlags};
use rustix::io::Errno;

use super::Limits;
use super::migrate::MigrationCtx;
use super::ops::{
    FileFingerprint, ReadVerifyPoint, RenameKind, UnlinkVerifyPoint, check_file_size,
    open_dir_nofollow, open_reg_nofollow, safe_path,
};
use super::temps::TEMP_PREFIX;
use crate::claude_accounts::shared_config::paths::{check_reg_fd, private_file_mode};

pub(super) struct PendingExdevUnlink {
    pub(super) name: OsString,
    pub(super) fp: FileFingerprint,
}

enum ExdevOutcome {
    Published(FileFingerprint),
    Collision,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn migrate_regular_file(
    src_dir: &File,
    dst_dir: &File,
    name: &OsStr,
    rel_dir: &Path,
    rel_entry: &Path,
    dst_label: &Path,
    ctx: &mut MigrationCtx<'_>,
    src_touched: &mut bool,
    dst_touched: &mut bool,
    pending_exdev_unlinks: &mut Vec<PendingExdevUnlink>,
) -> Result<()> {
    match fs::statat(dst_dir, name, AtFlags::SYMLINK_NOFOLLOW) {
        Err(Errno::NOENT) => {
            tighten_file(src_dir, name, rel_entry, ctx.limits)?;
            match ctx.ops.rename_noreplace(
                RenameKind::MoveToTarget,
                rel_entry,
                src_dir,
                name,
                dst_dir,
                name,
            ) {
                Ok(()) => {
                    *src_touched = true;
                    *dst_touched = true;
                    Ok(())
                }
                Err(Errno::EXIST) => {
                    handle_file_collision(
                        src_dir, dst_dir, name, rel_dir, rel_entry, dst_label, ctx,
                    )?;
                    *src_touched = true;
                    Ok(())
                }
                Err(Errno::XDEV) => {
                    match exdev_copy_file(src_dir, dst_dir, name, rel_entry, ctx)? {
                        ExdevOutcome::Published(fp) => {
                            *dst_touched = true;
                            pending_exdev_unlinks.push(PendingExdevUnlink {
                                name: name.to_os_string(),
                                fp,
                            });
                            Ok(())
                        }
                        ExdevOutcome::Collision => {
                            *dst_touched = true;
                            handle_file_collision(
                                src_dir, dst_dir, name, rel_dir, rel_entry, dst_label, ctx,
                            )?;
                            *src_touched = true;
                            Ok(())
                        }
                    }
                }
                Err(err) => bail!("cannot move {}: {err}", safe_path(rel_entry)),
            }
        }
        Ok(_) => {
            handle_file_collision(src_dir, dst_dir, name, rel_dir, rel_entry, dst_label, ctx)?;
            *src_touched = true;
            Ok(())
        }
        Err(err) => bail!("cannot inspect {}: {err}", safe_path(dst_label)),
    }
}

pub(super) fn tighten_file(
    dir: &File,
    name: &OsStr,
    rel_entry: &Path,
    limits: Limits,
) -> Result<()> {
    let (file, stat) = open_reg_nofollow(dir, name, false, rel_entry)?;
    check_file_size(&stat, limits.max_file_bytes, rel_entry)?;
    fs::fchmod(&file, private_file_mode((stat.st_mode & 0o100) != 0))
        .with_context(|| format!("cannot tighten permissions on {}", safe_path(rel_entry)))?;
    Ok(())
}

fn exdev_copy_file(
    src_dir: &File,
    dst_dir: &File,
    name: &OsStr,
    rel_entry: &Path,
    ctx: &mut MigrationCtx<'_>,
) -> Result<ExdevOutcome> {
    let (mut src_file, before_stat) = open_reg_nofollow(src_dir, name, false, rel_entry)?;
    let expected_size = check_file_size(&before_stat, ctx.limits.max_file_bytes, rel_entry)?;
    let fp_before = FileFingerprint::from_stat(&before_stat);
    let executable = (before_stat.st_mode & 0o100) != 0;
    let mode = private_file_mode(executable);

    let (tmp_name, mut tmp_file) = create_exdev_temp(dst_dir, mode, rel_entry)?;
    let mut published = false;
    let outcome = (|| -> Result<ExdevOutcome> {
        copy_stream_bounded(
            &mut src_file,
            &mut tmp_file,
            expected_size,
            rel_entry,
            ctx.limits,
        )?;
        ctx.ops
            .after_read_before_verify(ReadVerifyPoint::ExdevCopy, rel_entry)?;
        let after_stat = fs::fstat(&src_file)?;
        ensure!(
            FileFingerprint::from_stat(&after_stat) == fp_before,
            "session file {} changed during migration; retry launch",
            safe_path(rel_entry)
        );
        ctx.ops.fsync_file(rel_entry, &tmp_file)?;
        drop(tmp_file);
        match ctx.ops.rename_noreplace(
            RenameKind::PublishExdev,
            rel_entry,
            dst_dir,
            OsStr::new(&tmp_name),
            dst_dir,
            name,
        ) {
            Ok(()) => {
                published = true;
                Ok(ExdevOutcome::Published(fp_before))
            }
            Err(Errno::EXIST) => Ok(ExdevOutcome::Collision),
            Err(err) => bail!(
                "cannot publish migrated file {}: {err}",
                safe_path(rel_entry)
            ),
        }
    })();

    if !published {
        let _ = fs::unlinkat(dst_dir, tmp_name.as_str(), AtFlags::empty());
    }
    outcome
}

fn create_exdev_temp(dst_dir: &File, mode: Mode, rel_entry: &Path) -> Result<(String, File)> {
    for _ in 0..8 {
        let tmp_name = format!("{TEMP_PREFIX}{}", uuid::Uuid::new_v4());
        let fd = match fs::openat(
            dst_dir,
            tmp_name.as_str(),
            OFlags::WRONLY
                | OFlags::CREATE
                | OFlags::EXCL
                | OFlags::NOFOLLOW
                | OFlags::NONBLOCK
                | OFlags::CLOEXEC,
            Mode::RUSR | Mode::WUSR,
        ) {
            Ok(fd) => fd,
            Err(Errno::EXIST) => continue,
            Err(err) => {
                bail!(
                    "cannot create migration temp file for {}: {err}",
                    safe_path(rel_entry)
                );
            }
        };
        let file = File::from(fd);
        let check = (|| -> Result<()> {
            fs::fchmod(&file, mode)?;
            let stat = check_reg_fd(&file)?;
            let expected_bits = if mode == Mode::RWXU { 0o700 } else { 0o600 };
            ensure!(
                stat.st_mode & 0o7777 == expected_bits,
                "unsafe temporary file permissions for {}",
                safe_path(rel_entry)
            );
            Ok(())
        })();
        if let Err(err) = check {
            let _ = fs::unlinkat(dst_dir, tmp_name.as_str(), AtFlags::empty());
            return Err(err);
        }
        return Ok((tmp_name, file));
    }
    bail!(
        "cannot allocate unique migration temp file for {}",
        safe_path(rel_entry)
    )
}

fn copy_stream_bounded(
    src: &mut File,
    dst: &mut File,
    expected_size: u64,
    rel_entry: &Path,
    limits: Limits,
) -> Result<()> {
    let mut buf = vec![0u8; limits.buffer_bytes.max(1)];
    let mut total: u64 = 0;
    loop {
        let n = read_chunk(src, &mut buf)?;
        if n == 0 {
            break;
        }
        total = total.saturating_add(n as u64);
        ensure!(
            total <= limits.max_file_bytes,
            "session file {} exceeds size limit ({} bytes)",
            safe_path(rel_entry),
            limits.max_file_bytes
        );
        dst.write_all(&buf[..n])?;
    }
    ensure!(
        total == expected_size,
        "session file {} changed during migration; retry launch",
        safe_path(rel_entry)
    );
    Ok(())
}

fn handle_file_collision(
    src_dir: &File,
    dst_dir: &File,
    name: &OsStr,
    rel_dir: &Path,
    rel_entry: &Path,
    dst_label: &Path,
    ctx: &mut MigrationCtx<'_>,
) -> Result<()> {
    let dst_stat = fs::statat(dst_dir, name, AtFlags::SYMLINK_NOFOLLOW)
        .with_context(|| format!("cannot inspect {}", safe_path(dst_label)))?;
    match FileType::from_raw_mode(dst_stat.st_mode) {
        FileType::RegularFile => {
            let (mut src_file, src_stat) = open_reg_nofollow(src_dir, name, false, rel_entry)?;
            let src_size = check_file_size(&src_stat, ctx.limits.max_file_bytes, rel_entry)?;
            let (mut dst_file, dst_fstat) = open_reg_nofollow(dst_dir, name, false, dst_label)?;
            let fp_before = FileFingerprint::from_stat(&src_stat);
            let dst_size = u64::try_from(dst_fstat.st_size)
                .with_context(|| format!("invalid file size for {}", safe_path(dst_label)))?;
            let equal = if src_size == dst_size {
                stream_files_equal(&mut src_file, &mut dst_file, rel_entry, ctx.limits)?
            } else {
                false
            };
            ctx.ops
                .after_read_before_verify(ReadVerifyPoint::DedupCompare, rel_entry)?;
            let after_stat = fs::fstat(&src_file)?;
            ensure!(
                FileFingerprint::from_stat(&after_stat) == fp_before,
                "session file {} changed during comparison; retry launch",
                safe_path(rel_entry)
            );
            if equal {
                drop(src_file);
                drop(dst_file);
                ctx.ops
                    .before_pre_unlink_verify(UnlinkVerifyPoint::Dedup, rel_entry)?;
                let pre_stat = fs::statat(src_dir, name, AtFlags::SYMLINK_NOFOLLOW)
                    .with_context(|| format!("cannot re-verify {}", safe_path(rel_entry)))?;
                ensure!(
                    FileType::from_raw_mode(pre_stat.st_mode) == FileType::RegularFile
                        && FileFingerprint::from_stat(&pre_stat) == fp_before,
                    "session file {} changed before deduplication; retry launch",
                    safe_path(rel_entry)
                );
                ctx.ops
                    .unlinkat(rel_entry, src_dir, name, AtFlags::empty())?;
            } else {
                fs::fchmod(
                    &src_file,
                    private_file_mode((src_stat.st_mode & 0o100) != 0),
                )
                .with_context(|| {
                    format!("cannot tighten permissions on {}", safe_path(rel_entry))
                })?;
                drop(src_file);
                drop(dst_file);
                let backup_rel = ctx.move_to_backup(src_dir, name, rel_dir, rel_entry)?;
                (ctx.warn)(&format!(
                    "warning: session file {} differs from ~/.claude; backed up to {}",
                    safe_path(rel_entry),
                    safe_path(&backup_rel)
                ));
            }
            Ok(())
        }
        FileType::Directory => {
            let _ = open_dir_nofollow(dst_dir, name, dst_label)?;
            tighten_file(src_dir, name, rel_entry, ctx.limits)?;
            let backup_rel = ctx.move_to_backup(src_dir, name, rel_dir, rel_entry)?;
            (ctx.warn)(&format!(
                "warning: session entry {} has a different type from ~/.claude; backed up to {}",
                safe_path(rel_entry),
                safe_path(&backup_rel)
            ));
            Ok(())
        }
        FileType::Symlink => bail!("unexpected symlink at {}", safe_path(dst_label)),
        _ => bail!("unsafe file type at {}", safe_path(dst_label)),
    }
}

fn stream_files_equal(
    a: &mut File,
    b: &mut File,
    rel_entry: &Path,
    limits: Limits,
) -> Result<bool> {
    let chunk = limits.buffer_bytes.max(1);
    let mut buf_a = vec![0u8; chunk];
    let mut buf_b = vec![0u8; chunk];
    let mut total: u64 = 0;
    loop {
        let na = read_chunk(a, &mut buf_a)?;
        let nb = read_chunk(b, &mut buf_b)?;
        total = total.saturating_add(na as u64);
        ensure!(
            total <= limits.max_file_bytes,
            "session file {} exceeds size limit ({} bytes)",
            safe_path(rel_entry),
            limits.max_file_bytes
        );
        if na != nb || buf_a[..na] != buf_b[..nb] {
            return Ok(false);
        }
        if na == 0 {
            return Ok(true);
        }
    }
}

fn read_chunk(file: &mut File, buf: &mut [u8]) -> std::io::Result<usize> {
    let mut filled = 0;
    while filled < buf.len() {
        match file.read(&mut buf[filled..]) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(err) if err.kind() == ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        }
    }
    Ok(filled)
}
