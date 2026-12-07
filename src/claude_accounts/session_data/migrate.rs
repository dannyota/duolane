use std::ffi::OsStr;
use std::fs::File;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use rustix::fs::{self, AtFlags, FileType, Mode, OFlags};
use rustix::io::Errno;

use super::backup::BackupRun;
use super::files::{PendingExdevUnlink, migrate_regular_file, tighten_file};
use super::ops::{
    DirRole, FileFingerprint, MkdirKind, Ops, RenameKind, UnlinkVerifyPoint, ensure_dir,
    open_dir_nofollow, open_reg_nofollow, safe_path,
};
use super::validate::{CheckedContext, validate_phase1, verify_profile_link, verify_target_item};
use super::{LEGACY_PROJECTS_DIR, Limits, SHARED_SESSION_DIRS};
use crate::claude_accounts::shared_config::paths::{
    FileId, check_dir_fd, check_profile_root, check_single_name, cleanup_created_dir, file_id,
    list_dir_entries_bounded, resolve_checked_dir,
};

pub(super) struct MigrationCtx<'a> {
    profile_dir: &'a File,
    checked: &'a CheckedContext,
    pub(super) limits: Limits,
    pub(super) ops: &'a mut dyn Ops,
    pub(super) warn: &'a mut dyn FnMut(&str),
    backup: Option<BackupRun>,
    entries_migrated: usize,
    profile_dir_touched: bool,
}

impl MigrationCtx<'_> {
    pub(super) fn move_to_backup(
        &mut self,
        src_dir: &File,
        name: &OsStr,
        rel_dir: &Path,
        rel_entry: &Path,
    ) -> Result<PathBuf> {
        if self.backup.is_none() {
            self.backup = Some(BackupRun::create(self.profile_dir)?);
            self.profile_dir_touched = true;
        }
        let backup = self.backup.as_mut().context("backup run unavailable")?;
        backup.move_entry(src_dir, name, rel_dir, rel_entry, self.ops)
    }
}

pub(super) fn run_prepare(
    profile_dir: &File,
    home: &Path,
    limits: Limits,
    ops: &mut dyn Ops,
    warn: &mut dyn FnMut(&str),
) -> Result<()> {
    let checked = validate_phase1(profile_dir, home, limits)?;

    let (claude_dir, claude_id) = ensure_claude_root(&checked, ops)?;
    let (target_dirs, target_ids) = ensure_target_items(&claude_dir, &checked.logical_claude, ops)?;

    let mut ctx = MigrationCtx {
        profile_dir,
        checked: &checked,
        limits,
        ops,
        warn,
        backup: None,
        entries_migrated: 0,
        profile_dir_touched: false,
    };

    for (idx, item) in SHARED_SESSION_DIRS.iter().enumerate() {
        let item_rel = PathBuf::from(item);
        let expected_target = checked.logical_claude.join(item);
        let expected_item_id = target_ids[idx];
        let stat = match fs::statat(profile_dir, *item, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(stat) => stat,
            Err(Errno::NOENT) => {
                install_item_link(
                    profile_dir,
                    checked.profile_id,
                    &checked.logical_claude,
                    claude_id,
                    item,
                    &expected_target,
                    expected_item_id,
                )?;
                ctx.profile_dir_touched = true;
                continue;
            }
            Err(err) => bail!("cannot inspect {}: {err}", safe_path(&item_rel)),
        };
        match FileType::from_raw_mode(stat.st_mode) {
            FileType::Symlink => {
                verify_profile_link(profile_dir, checked.profile_id, item, &expected_target)?;
                verify_target_item(&checked.logical_claude, claude_id, item, expected_item_id)?;
            }
            FileType::Directory => {
                let src_dir = open_dir_nofollow(profile_dir, OsStr::new(item), &item_rel)?;
                migrate_dir(
                    &src_dir,
                    &target_dirs[idx],
                    &item_rel,
                    &expected_target,
                    0,
                    *item == "projects",
                    &mut ctx,
                )?;
                drop(src_dir);
                ctx.ops
                    .unlinkat(&item_rel, profile_dir, OsStr::new(item), AtFlags::REMOVEDIR)?;
                install_item_link(
                    profile_dir,
                    checked.profile_id,
                    &checked.logical_claude,
                    claude_id,
                    item,
                    &expected_target,
                    expected_item_id,
                )?;
                ctx.profile_dir_touched = true;
            }
            _ => bail!("unexpected file type at {}", safe_path(&item_rel)),
        }
    }

    if remove_legacy_projects_meta(profile_dir, limits, ctx.ops)? {
        ctx.profile_dir_touched = true;
    }

    if let Some(backup) = ctx.backup.take() {
        backup.fsync_all(ctx.ops)?;
        ctx.profile_dir_touched = true;
    }

    if ctx.profile_dir_touched {
        ctx.ops
            .fsync_dir(DirRole::Profile, Path::new("."), profile_dir)?;
    }

    Ok(())
}

fn ensure_claude_root(checked: &CheckedContext, ops: &mut dyn Ops) -> Result<(File, FileId)> {
    if checked.claude_was_symlink {
        let resolved = resolve_checked_dir(&checked.logical_claude, true)
            .with_context(|| {
                format!(
                    "unsafe default Claude directory {}",
                    safe_path(&checked.logical_claude)
                )
            })?
            .with_context(|| {
                format!(
                    "default Claude directory {} disappeared",
                    safe_path(&checked.logical_claude)
                )
            })?;
        return Ok((resolved.dir, resolved.id));
    }
    let (dir, stat, created) = ensure_dir(
        &checked.home_fd,
        OsStr::new(".claude"),
        false,
        MkdirKind::TargetRoot,
        &checked.logical_claude,
        ops,
    )?;
    if created {
        ops.fsync_dir(DirRole::Home, Path::new("."), &checked.home_fd)?;
    }
    Ok((dir, file_id(&stat)))
}

fn ensure_target_items(
    claude_dir: &File,
    logical_claude: &Path,
    ops: &mut dyn Ops,
) -> Result<(Vec<File>, [FileId; 5])> {
    let mut dirs = Vec::with_capacity(SHARED_SESSION_DIRS.len());
    let mut ids = [FileId { dev: 0, ino: 0 }; 5];
    let mut claude_touched = false;
    for (idx, item) in SHARED_SESSION_DIRS.iter().enumerate() {
        let target_label = logical_claude.join(item);
        let (dir, stat, created) = ensure_dir(
            claude_dir,
            OsStr::new(item),
            false,
            MkdirKind::TargetItem,
            &target_label,
            ops,
        )?;
        if created {
            claude_touched = true;
        }
        ids[idx] = file_id(&stat);
        dirs.push(dir);
    }
    if claude_touched {
        ops.fsync_dir(DirRole::ClaudeRoot, logical_claude, claude_dir)?;
    }
    Ok((dirs, ids))
}

fn install_item_link(
    profile_dir: &File,
    profile_id: FileId,
    logical_claude: &Path,
    claude_id: FileId,
    item: &str,
    expected_target: &Path,
    expected_item_id: FileId,
) -> Result<()> {
    verify_target_item(logical_claude, claude_id, item, expected_item_id)?;
    fs::symlinkat(expected_target, profile_dir, item)
        .with_context(|| format!("cannot create link {}", safe_path(Path::new(item))))?;
    verify_target_item(logical_claude, claude_id, item, expected_item_id)?;
    verify_profile_link(profile_dir, profile_id, item, expected_target)?;
    Ok(())
}

fn migrate_dir(
    src_dir: &File,
    dst_dir: &File,
    rel_dir: &Path,
    dst_label: &Path,
    depth: usize,
    is_projects: bool,
    ctx: &mut MigrationCtx<'_>,
) -> Result<()> {
    let remaining = ctx.limits.max_entries.saturating_sub(ctx.entries_migrated);
    let entries = list_dir_entries_bounded(src_dir, remaining).with_context(|| {
        format!(
            "session-data entry count exceeds limit ({}) at {}",
            ctx.limits.max_entries,
            safe_path(rel_dir)
        )
    })?;
    ctx.entries_migrated += entries.len();

    let mut src_touched = false;
    let mut dst_touched = false;
    let mut pending_exdev_unlinks: Vec<PendingExdevUnlink> = Vec::new();

    for name in entries {
        let rel_entry = rel_dir.join(&name);
        let child_dst_label = dst_label.join(&name);
        check_single_name(&name)
            .with_context(|| format!("invalid entry name {}", safe_path(&rel_entry)))?;
        let src_stat = fs::statat(src_dir, &name, AtFlags::SYMLINK_NOFOLLOW)
            .with_context(|| format!("cannot inspect {}", safe_path(&rel_entry)))?;
        match FileType::from_raw_mode(src_stat.st_mode) {
            FileType::Symlink => {
                ensure!(
                    is_projects
                        && depth == 0
                        && ctx
                            .checked
                            .legacy_roots
                            .matches_link(src_dir, &name, &src_stat)?,
                    "unexpected symlink at {}",
                    safe_path(&rel_entry)
                );
                ctx.ops
                    .unlinkat(&rel_entry, src_dir, &name, AtFlags::empty())?;
                src_touched = true;
            }
            FileType::RegularFile => {
                migrate_regular_file(
                    src_dir,
                    dst_dir,
                    &name,
                    rel_dir,
                    &rel_entry,
                    &child_dst_label,
                    ctx,
                    &mut src_touched,
                    &mut dst_touched,
                    &mut pending_exdev_unlinks,
                )?;
            }
            FileType::Directory => {
                migrate_subdirectory(
                    src_dir,
                    dst_dir,
                    &name,
                    rel_dir,
                    &rel_entry,
                    &child_dst_label,
                    depth,
                    ctx,
                    &mut src_touched,
                    &mut dst_touched,
                )?;
            }
            _ => bail!("unsafe file type at {}", safe_path(&rel_entry)),
        }
    }

    if dst_touched || !pending_exdev_unlinks.is_empty() {
        ctx.ops.fsync_dir(DirRole::Target, rel_dir, dst_dir)?;
    }

    for pending in pending_exdev_unlinks {
        let rel_entry = rel_dir.join(&pending.name);
        ctx.ops
            .before_pre_unlink_verify(UnlinkVerifyPoint::ExdevSource, &rel_entry)?;
        let stat = fs::statat(src_dir, &pending.name, AtFlags::SYMLINK_NOFOLLOW)
            .with_context(|| format!("cannot re-verify {}", safe_path(&rel_entry)))?;
        ensure!(
            FileType::from_raw_mode(stat.st_mode) == FileType::RegularFile
                && FileFingerprint::from_stat(&stat) == pending.fp,
            "session file {} changed before cleanup; retry launch",
            safe_path(&rel_entry)
        );
        ctx.ops
            .unlinkat(&rel_entry, src_dir, &pending.name, AtFlags::empty())?;
        src_touched = true;
    }

    if src_touched {
        ctx.ops.fsync_dir(DirRole::Source, rel_dir, src_dir)?;
    }

    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn migrate_subdirectory(
    src_dir: &File,
    dst_dir: &File,
    name: &OsStr,
    rel_dir: &Path,
    rel_entry: &Path,
    dst_label: &Path,
    depth: usize,
    ctx: &mut MigrationCtx<'_>,
    src_touched: &mut bool,
    dst_touched: &mut bool,
) -> Result<()> {
    let next_depth = depth + 1;
    ensure!(
        next_depth <= ctx.limits.max_depth,
        "session-data directory depth exceeds limit ({}) at {}",
        ctx.limits.max_depth,
        safe_path(rel_entry)
    );
    let src_child = open_dir_nofollow(src_dir, name, rel_entry)?;
    match fs::statat(dst_dir, name, AtFlags::SYMLINK_NOFOLLOW) {
        Err(Errno::NOENT) => {
            let mut tightened_count = 0;
            tighten_tree(
                &src_child,
                next_depth,
                rel_entry,
                ctx.limits,
                &mut tightened_count,
            )?;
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
                    handle_dir_collision(
                        src_dir, src_child, dst_dir, name, rel_dir, rel_entry, dst_label,
                        next_depth, true, ctx,
                    )?;
                    *src_touched = true;
                    Ok(())
                }
                Err(Errno::XDEV) => {
                    match ctx
                        .ops
                        .mkdirat(MkdirKind::ExdevDir, rel_entry, dst_dir, name, Mode::RWXU)
                    {
                        Ok(()) => {
                            let created_stat =
                                fs::statat(dst_dir, name, AtFlags::SYMLINK_NOFOLLOW)?;
                            let dst_child = match fs::openat(
                                dst_dir,
                                name,
                                OFlags::RDONLY
                                    | OFlags::DIRECTORY
                                    | OFlags::NOFOLLOW
                                    | OFlags::CLOEXEC,
                                Mode::empty(),
                            ) {
                                Ok(fd) => File::from(fd),
                                Err(err) => {
                                    cleanup_created_dir(dst_dir, name, &created_stat);
                                    bail!("cannot safely open {}: {err}", safe_path(dst_label));
                                }
                            };
                            if let Err(err) = fs::fchmod(&dst_child, Mode::RWXU)
                                .map_err(anyhow::Error::from)
                                .and_then(|()| check_profile_root(&dst_child).map(|_| ()))
                            {
                                cleanup_created_dir(dst_dir, name, &created_stat);
                                return Err(err).with_context(|| {
                                    format!("unsafe directory {}", safe_path(dst_label))
                                });
                            }
                            *dst_touched = true;
                            migrate_dir(
                                &src_child, &dst_child, rel_entry, dst_label, next_depth, false,
                                ctx,
                            )?;
                            drop(src_child);
                            ctx.ops
                                .unlinkat(rel_entry, src_dir, name, AtFlags::REMOVEDIR)?;
                            *src_touched = true;
                            Ok(())
                        }
                        Err(Errno::EXIST) => {
                            handle_dir_collision(
                                src_dir, src_child, dst_dir, name, rel_dir, rel_entry, dst_label,
                                next_depth, true, ctx,
                            )?;
                            *src_touched = true;
                            Ok(())
                        }
                        Err(err) => {
                            bail!("cannot create directory {}: {err}", safe_path(dst_label))
                        }
                    }
                }
                Err(err) => bail!("cannot move directory {}: {err}", safe_path(rel_entry)),
            }
        }
        Ok(_) => {
            handle_dir_collision(
                src_dir, src_child, dst_dir, name, rel_dir, rel_entry, dst_label, next_depth,
                false, ctx,
            )?;
            *src_touched = true;
            Ok(())
        }
        Err(err) => bail!("cannot inspect {}: {err}", safe_path(dst_label)),
    }
}

#[allow(clippy::too_many_arguments)]
fn handle_dir_collision(
    src_dir: &File,
    src_child: File,
    dst_dir: &File,
    name: &OsStr,
    rel_dir: &Path,
    rel_entry: &Path,
    dst_label: &Path,
    next_depth: usize,
    already_tightened: bool,
    ctx: &mut MigrationCtx<'_>,
) -> Result<()> {
    let dst_stat = fs::statat(dst_dir, name, AtFlags::SYMLINK_NOFOLLOW)
        .with_context(|| format!("cannot inspect {}", safe_path(dst_label)))?;
    match FileType::from_raw_mode(dst_stat.st_mode) {
        FileType::Directory => {
            let dst_child = open_dir_nofollow(dst_dir, name, dst_label)?;
            migrate_dir(
                &src_child, &dst_child, rel_entry, dst_label, next_depth, false, ctx,
            )?;
            drop(src_child);
            ctx.ops
                .unlinkat(rel_entry, src_dir, name, AtFlags::REMOVEDIR)?;
            Ok(())
        }
        FileType::RegularFile => {
            let _ = open_reg_nofollow(dst_dir, name, false, dst_label)?;
            if !already_tightened {
                let mut tightened_count = 0;
                tighten_tree(
                    &src_child,
                    next_depth,
                    rel_entry,
                    ctx.limits,
                    &mut tightened_count,
                )?;
            }
            drop(src_child);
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

fn tighten_tree(
    dir: &File,
    depth: usize,
    rel_dir: &Path,
    limits: Limits,
    entries_counted: &mut usize,
) -> Result<()> {
    check_dir_fd(dir, true).with_context(|| format!("unsafe directory {}", safe_path(rel_dir)))?;
    fs::fchmod(dir, Mode::RWXU)
        .with_context(|| format!("cannot tighten permissions on {}", safe_path(rel_dir)))?;
    let remaining = limits.max_entries.saturating_sub(*entries_counted);
    let entries = list_dir_entries_bounded(dir, remaining).with_context(|| {
        format!(
            "session-data entry count exceeds limit ({}) at {}",
            limits.max_entries,
            safe_path(rel_dir)
        )
    })?;
    *entries_counted += entries.len();
    for name in entries {
        let child_rel = rel_dir.join(&name);
        check_single_name(&name)
            .with_context(|| format!("invalid entry name {}", safe_path(&child_rel)))?;
        let stat = fs::statat(dir, &name, AtFlags::SYMLINK_NOFOLLOW)
            .with_context(|| format!("cannot inspect {}", safe_path(&child_rel)))?;
        match FileType::from_raw_mode(stat.st_mode) {
            FileType::RegularFile => {
                tighten_file(dir, &name, &child_rel, limits)?;
            }
            FileType::Directory => {
                let next_depth = depth + 1;
                ensure!(
                    next_depth <= limits.max_depth,
                    "session-data directory depth exceeds limit ({}) at {}",
                    limits.max_depth,
                    safe_path(&child_rel)
                );
                let child = open_dir_nofollow(dir, &name, &child_rel)?;
                tighten_tree(&child, next_depth, &child_rel, limits, entries_counted)?;
            }
            FileType::Symlink => bail!("unexpected symlink at {}", safe_path(&child_rel)),
            _ => bail!("unsafe file type at {}", safe_path(&child_rel)),
        }
    }
    Ok(())
}

fn remove_legacy_projects_meta(
    profile_dir: &File,
    limits: Limits,
    ops: &mut dyn Ops,
) -> Result<bool> {
    let rel = Path::new(LEGACY_PROJECTS_DIR);
    let stat = match fs::statat(profile_dir, LEGACY_PROJECTS_DIR, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(stat) => stat,
        Err(Errno::NOENT) => return Ok(false),
        Err(err) => bail!("cannot inspect {}: {err}", safe_path(rel)),
    };
    ensure!(
        FileType::from_raw_mode(stat.st_mode) == FileType::Directory,
        "unsafe entry type at {}",
        safe_path(rel)
    );
    let dir = open_dir_nofollow(profile_dir, OsStr::new(LEGACY_PROJECTS_DIR), rel)?;
    let entries = list_dir_entries_bounded(&dir, limits.max_entries).with_context(|| {
        format!(
            "session-data entry count exceeds limit ({}) at {}",
            limits.max_entries,
            safe_path(rel)
        )
    })?;
    for name in entries {
        let entry_rel = rel.join(&name);
        let (file, fstat) = open_reg_nofollow(&dir, &name, true, &entry_rel)?;
        let expected_id = file_id(&fstat);
        drop(file);
        let pre_stat = fs::statat(&dir, &name, AtFlags::SYMLINK_NOFOLLOW)
            .with_context(|| format!("cannot re-verify {}", safe_path(&entry_rel)))?;
        ensure!(
            FileType::from_raw_mode(pre_stat.st_mode) == FileType::RegularFile
                && file_id(&pre_stat) == expected_id,
            "legacy project record {} changed before removal",
            safe_path(&entry_rel)
        );
        ops.unlinkat(&entry_rel, &dir, &name, AtFlags::empty())?;
    }
    drop(dir);
    ops.unlinkat(
        rel,
        profile_dir,
        OsStr::new(LEGACY_PROJECTS_DIR),
        AtFlags::REMOVEDIR,
    )?;
    Ok(true)
}
