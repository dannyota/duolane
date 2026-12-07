use std::ffi::OsStr;
use std::fs::File;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use rustix::fs::{self, AtFlags, FileType};
use rustix::io::Errno;

use super::ops::{
    check_file_size, ensure_distinct_dirs, open_dir_nofollow, open_reg_nofollow, safe_path,
};
use super::overlap::ensure_no_overlap;
use super::{LEGACY_PROJECTS_DIR, Limits, SHARED_SESSION_DIRS};
use crate::claude_accounts::shared_config::copies::{BACKUPS_DIR, META_DIR};
use crate::claude_accounts::shared_config::paths::{
    FileId, ResolvedDir, check_profile_root, check_single_name, current_uid, file_id,
    list_dir_entries_bounded, read_link_raw, resolve_checked_dir,
};
use crate::claude_accounts::store;

pub(super) struct LegacyProjectRoots {
    pub(super) raw_checked_home: PathBuf,
    pub(super) canonical_home: PathBuf,
    pub(super) resolved_default: PathBuf,
}

impl LegacyProjectRoots {
    pub(super) fn matches_link(
        &self,
        parent: &File,
        name: &OsStr,
        stat: &fs::Stat,
    ) -> Result<bool> {
        check_single_name(name)?;
        if stat.st_uid != current_uid() {
            return Ok(false);
        }
        let raw = read_link_raw(parent, name)?;
        let accepted = [
            self.raw_checked_home
                .join(".claude")
                .join("projects")
                .join(name),
            self.canonical_home
                .join(".claude")
                .join("projects")
                .join(name),
            self.resolved_default.join("projects").join(name),
        ];
        Ok(accepted
            .iter()
            .any(|candidate| raw.as_slice() == candidate.as_os_str().as_bytes()))
    }
}

pub(super) struct CheckedContext {
    pub(super) profile_id: FileId,
    pub(super) home_fd: File,
    pub(super) logical_claude: PathBuf,
    pub(super) claude_was_symlink: bool,
    pub(super) legacy_roots: LegacyProjectRoots,
}

pub(super) fn validate_phase1(
    profile_dir: &File,
    profile_path: &Path,
    home: &Path,
    limits: Limits,
) -> Result<CheckedContext> {
    let profile_stat = check_profile_root(profile_dir).context("unsafe profile directory")?;
    let profile_id = file_id(&profile_stat);

    let raw_checked_home = std::path::absolute(home)
        .with_context(|| format!("invalid home directory {}", safe_path(home)))?;
    let home_resolved = resolve_checked_dir(&raw_checked_home, false)
        .with_context(|| format!("unsafe home directory {}", safe_path(home)))?
        .with_context(|| format!("home directory {} does not exist", safe_path(home)))?;
    let canonical_home = home_resolved.canonical;
    let logical_claude = canonical_home.join(".claude");

    validate_profile_config_dirs(profile_dir)?;

    let claude_resolved = resolve_checked_dir(&logical_claude, true).with_context(|| {
        format!(
            "unsafe default Claude directory {}",
            safe_path(&logical_claude)
        )
    })?;
    let claude_was_symlink = claude_resolved
        .as_ref()
        .is_some_and(|resolved| resolved.was_symlink);
    let resolved_default = claude_resolved
        .as_ref()
        .map_or_else(|| logical_claude.clone(), |r| r.canonical.clone());

    let base_dir = claude_resolved
        .as_ref()
        .map_or(&home_resolved.dir, |resolved| &resolved.dir);
    let base_path = claude_resolved.as_ref().map_or_else(
        || canonical_home.clone(),
        |resolved| resolved.canonical.clone(),
    );
    ensure_no_overlap(profile_path, profile_id, &base_path, base_dir, &[None; 5])?;
    let target_items = validate_target_items(claude_resolved.as_ref(), &logical_claude)?;
    let mut target_ids: [Option<FileId>; 5] = [None; 5];
    for (idx, dir) in target_items.iter().enumerate() {
        if let Some(dir) = dir {
            target_ids[idx] = Some(file_id(&fs::fstat(dir)?));
        }
    }
    ensure_no_overlap(profile_path, profile_id, &base_path, base_dir, &target_ids)?;

    let legacy_roots = LegacyProjectRoots {
        raw_checked_home,
        canonical_home,
        resolved_default,
    };

    let mut entries_counted: usize = 0;
    for (idx, item) in SHARED_SESSION_DIRS.iter().enumerate() {
        let item_rel = PathBuf::from(item);
        let expected_target = logical_claude.join(item);
        let stat = match fs::statat(profile_dir, *item, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(stat) => stat,
            Err(Errno::NOENT) => continue,
            Err(err) => bail!("cannot inspect {}: {err}", safe_path(&item_rel)),
        };
        match FileType::from_raw_mode(stat.st_mode) {
            FileType::Symlink => {
                ensure!(
                    stat.st_uid == current_uid(),
                    "profile link {} has wrong owner",
                    safe_path(&item_rel)
                );
                let raw = read_link_raw(profile_dir, OsStr::new(item))
                    .with_context(|| format!("cannot read link {}", safe_path(&item_rel)))?;
                ensure!(
                    raw.as_slice() == expected_target.as_os_str().as_bytes(),
                    "unexpected symlink target at {}",
                    safe_path(&item_rel)
                );
            }
            FileType::Directory => {
                let dir = open_dir_nofollow(profile_dir, OsStr::new(item), &item_rel)?;
                validate_profile_tree(
                    &dir,
                    target_items[idx].as_ref(),
                    &item_rel,
                    &expected_target,
                    0,
                    *item == "projects",
                    &legacy_roots,
                    limits,
                    &mut entries_counted,
                )?;
            }
            _ => bail!("unexpected file type at {}", safe_path(&item_rel)),
        }
    }

    validate_legacy_projects_meta(profile_dir, limits, &mut entries_counted)?;

    Ok(CheckedContext {
        profile_id,
        home_fd: home_resolved.dir,
        logical_claude,
        claude_was_symlink,
        legacy_roots,
    })
}

fn validate_profile_config_dirs(profile_dir: &File) -> Result<()> {
    let meta_rel = Path::new(META_DIR);
    if let Some(meta_dir) = store::checked_private_child(profile_dir, META_DIR, false)
        .with_context(|| format!("unsafe directory {}", safe_path(meta_rel)))?
    {
        let backups_rel = meta_rel.join(BACKUPS_DIR);
        let _ = store::checked_private_child(&meta_dir, BACKUPS_DIR, false)
            .with_context(|| format!("unsafe directory {}", safe_path(&backups_rel)))?;
    }
    Ok(())
}

fn validate_target_items(
    claude: Option<&ResolvedDir>,
    logical_claude: &Path,
) -> Result<[Option<File>; 5]> {
    let mut dirs: [Option<File>; 5] = Default::default();
    let Some(claude) = claude else {
        return Ok(dirs);
    };
    for (idx, item) in SHARED_SESSION_DIRS.iter().enumerate() {
        let target_label = logical_claude.join(item);
        let stat = match fs::statat(&claude.dir, *item, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(stat) => stat,
            Err(Errno::NOENT) => continue,
            Err(err) => bail!("cannot inspect {}: {err}", safe_path(&target_label)),
        };
        ensure!(
            FileType::from_raw_mode(stat.st_mode) == FileType::Directory,
            "shared session target {} must be a real directory",
            safe_path(&target_label)
        );
        dirs[idx] = Some(open_dir_nofollow(
            &claude.dir,
            OsStr::new(item),
            &target_label,
        )?);
    }
    Ok(dirs)
}

#[allow(clippy::too_many_arguments)]
fn validate_profile_tree(
    src_dir: &File,
    dst_dir: Option<&File>,
    src_rel: &Path,
    dst_label: &Path,
    depth: usize,
    is_projects: bool,
    legacy_roots: &LegacyProjectRoots,
    limits: Limits,
    entries_counted: &mut usize,
) -> Result<()> {
    if let Some(dst_dir) = dst_dir {
        ensure_distinct_dirs(src_dir, dst_dir, src_rel)?;
    }
    let remaining = limits.max_entries.saturating_sub(*entries_counted);
    let entries = list_dir_entries_bounded(src_dir, remaining).with_context(|| {
        format!(
            "session-data entry count exceeds limit ({}) at {}",
            limits.max_entries,
            safe_path(src_rel)
        )
    })?;
    *entries_counted += entries.len();

    for name in entries {
        let child_src_rel = src_rel.join(&name);
        let child_dst_label = dst_label.join(&name);
        check_single_name(&name)
            .with_context(|| format!("invalid entry name {}", safe_path(&child_src_rel)))?;
        let stat = fs::statat(src_dir, &name, AtFlags::SYMLINK_NOFOLLOW)
            .with_context(|| format!("cannot inspect {}", safe_path(&child_src_rel)))?;
        match FileType::from_raw_mode(stat.st_mode) {
            FileType::Symlink => {
                ensure!(
                    is_projects
                        && depth == 0
                        && legacy_roots.matches_link(src_dir, &name, &stat)?,
                    "unexpected symlink at {}",
                    safe_path(&child_src_rel)
                );
            }
            FileType::RegularFile => {
                let (_, fstat) = open_reg_nofollow(src_dir, &name, false, &child_src_rel)?;
                check_file_size(&fstat, limits.max_file_bytes, &child_src_rel)?;
                if let Some(dst_dir) = dst_dir {
                    validate_colliding_target(dst_dir, &name, &child_dst_label)?;
                }
            }
            FileType::Directory => {
                let next_depth = depth + 1;
                ensure!(
                    next_depth <= limits.max_depth,
                    "session-data directory depth exceeds limit ({}) at {}",
                    limits.max_depth,
                    safe_path(&child_src_rel)
                );
                let child_src = open_dir_nofollow(src_dir, &name, &child_src_rel)?;
                let child_dst = match dst_dir {
                    Some(dst_dir) => validate_colliding_target(dst_dir, &name, &child_dst_label)?,
                    None => None,
                };
                validate_profile_tree(
                    &child_src,
                    child_dst.as_ref(),
                    &child_src_rel,
                    &child_dst_label,
                    next_depth,
                    false,
                    legacy_roots,
                    limits,
                    entries_counted,
                )?;
            }
            _ => bail!("unsafe file type at {}", safe_path(&child_src_rel)),
        }
    }
    Ok(())
}

fn validate_colliding_target(
    dst_dir: &File,
    name: &OsStr,
    dst_label: &Path,
) -> Result<Option<File>> {
    let stat = match fs::statat(dst_dir, name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(stat) => stat,
        Err(Errno::NOENT) => return Ok(None),
        Err(err) => bail!("cannot inspect {}: {err}", safe_path(dst_label)),
    };
    match FileType::from_raw_mode(stat.st_mode) {
        FileType::RegularFile => {
            let _ = open_reg_nofollow(dst_dir, name, false, dst_label)?;
            Ok(None)
        }
        FileType::Directory => {
            let dir = open_dir_nofollow(dst_dir, name, dst_label)?;
            Ok(Some(dir))
        }
        FileType::Symlink => bail!("unexpected symlink at {}", safe_path(dst_label)),
        _ => bail!("unsafe file type at {}", safe_path(dst_label)),
    }
}

fn validate_legacy_projects_meta(
    profile_dir: &File,
    limits: Limits,
    entries_counted: &mut usize,
) -> Result<()> {
    let rel = Path::new(LEGACY_PROJECTS_DIR);
    let stat = match fs::statat(profile_dir, LEGACY_PROJECTS_DIR, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(stat) => stat,
        Err(Errno::NOENT) => return Ok(()),
        Err(err) => bail!("cannot inspect {}: {err}", safe_path(rel)),
    };
    ensure!(
        FileType::from_raw_mode(stat.st_mode) == FileType::Directory,
        "unsafe entry type at {}",
        safe_path(rel)
    );
    let dir = open_dir_nofollow(profile_dir, OsStr::new(LEGACY_PROJECTS_DIR), rel)?;
    let remaining = limits.max_entries.saturating_sub(*entries_counted);
    let entries = list_dir_entries_bounded(&dir, remaining).with_context(|| {
        format!(
            "session-data entry count exceeds limit ({}) at {}",
            limits.max_entries,
            safe_path(rel)
        )
    })?;
    *entries_counted += entries.len();
    for name in entries {
        let entry_rel = rel.join(&name);
        check_single_name(&name)
            .with_context(|| format!("invalid entry name {}", safe_path(&entry_rel)))?;
        let entry_stat = fs::statat(&dir, &name, AtFlags::SYMLINK_NOFOLLOW)
            .with_context(|| format!("cannot inspect {}", safe_path(&entry_rel)))?;
        ensure!(
            FileType::from_raw_mode(entry_stat.st_mode) == FileType::RegularFile,
            "unsafe entry type at {}",
            safe_path(&entry_rel)
        );
        let _ = open_reg_nofollow(&dir, &name, true, &entry_rel)?;
    }
    Ok(())
}

pub(super) fn ensure_claude_distinct(profile_id: FileId, claude_id: FileId) -> Result<()> {
    ensure!(
        claude_id != profile_id,
        "default Claude directory is the profile directory"
    );
    Ok(())
}

pub(super) fn ensure_no_self_merge(
    profile_dir: &File,
    profile_id: FileId,
    claude_id: FileId,
    target_ids: &[FileId; 5],
) -> Result<()> {
    ensure_claude_distinct(profile_id, claude_id)?;
    for (idx, item) in SHARED_SESSION_DIRS.iter().enumerate() {
        let stat = match fs::statat(profile_dir, *item, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(stat) => stat,
            Err(Errno::NOENT) => continue,
            Err(err) => bail!("cannot inspect {}: {err}", safe_path(Path::new(item))),
        };
        ensure!(
            FileType::from_raw_mode(stat.st_mode) != FileType::Directory
                || file_id(&stat) != target_ids[idx],
            "session directory {} is the same directory as its migration target",
            safe_path(Path::new(item))
        );
    }
    Ok(())
}

pub(super) fn verify_target_item(
    logical_claude: &Path,
    claude_id: FileId,
    item: &str,
    expected_item_id: FileId,
) -> Result<()> {
    let resolved = resolve_checked_dir(logical_claude, true)?
        .with_context(|| format!("target {} disappeared", safe_path(logical_claude)))?;
    ensure!(
        resolved.id == claude_id,
        "target {} identity changed during preparation",
        safe_path(logical_claude)
    );
    let item_label = logical_claude.join(item);
    let stat = fs::statat(&resolved.dir, item, AtFlags::SYMLINK_NOFOLLOW)
        .with_context(|| format!("target {} disappeared", safe_path(&item_label)))?;
    ensure!(
        FileType::from_raw_mode(stat.st_mode) == FileType::Directory,
        "target {} changed to non-directory during preparation",
        safe_path(&item_label)
    );
    let dir = open_dir_nofollow(&resolved.dir, OsStr::new(item), &item_label)?;
    let fstat = fs::fstat(&dir)?;
    ensure!(
        file_id(&fstat) == expected_item_id,
        "target {} identity changed during preparation",
        safe_path(&item_label)
    );
    Ok(())
}

pub(super) fn verify_profile_link(
    profile_dir: &File,
    profile_id: FileId,
    item: &str,
    expected_target: &Path,
) -> Result<()> {
    let profile_stat = check_profile_root(profile_dir)?;
    ensure!(
        file_id(&profile_stat) == profile_id,
        "profile directory identity changed during preparation"
    );
    let item_rel = Path::new(item);
    let stat = fs::statat(profile_dir, item, AtFlags::SYMLINK_NOFOLLOW).with_context(|| {
        format!(
            "profile link {} missing after creation",
            safe_path(item_rel)
        )
    })?;
    ensure!(
        FileType::from_raw_mode(stat.st_mode) == FileType::Symlink,
        "profile link {} is no longer a symlink",
        safe_path(item_rel)
    );
    ensure!(
        stat.st_uid == current_uid(),
        "profile link {} has wrong owner",
        safe_path(item_rel)
    );
    let raw = read_link_raw(profile_dir, OsStr::new(item))?;
    ensure!(
        raw.as_slice() == expected_target.as_os_str().as_bytes(),
        "profile link {} target verification failed",
        safe_path(item_rel)
    );
    Ok(())
}
