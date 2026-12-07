use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::fs::File;
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result, bail};
use rustix::fs::{self, Mode, OFlags};

use super::ops::{DirRole, MkdirKind, Ops, RenameKind, ensure_dir, safe_path};
use crate::claude_accounts::shared_config::copies::{BACKUPS_DIR, META_DIR};
use crate::claude_accounts::shared_config::migration::create_unique_backup_run_dir;
use crate::claude_accounts::shared_config::paths::check_profile_root;

const SESSION_BACKUP_PREFIX: &str = "session-migration";

pub(super) struct BackupRun {
    run_dir: File,
    run_name: String,
    touched_rel_dirs: BTreeSet<PathBuf>,
}

impl BackupRun {
    pub(super) fn create(profile_dir: &File) -> Result<Self> {
        let (run_dir, run_name) = create_unique_backup_run_dir(profile_dir, SESSION_BACKUP_PREFIX)?;
        Ok(Self {
            run_dir,
            run_name,
            touched_rel_dirs: BTreeSet::new(),
        })
    }

    pub(super) fn move_entry(
        &mut self,
        src_dir: &File,
        name: &OsStr,
        rel_dir: &Path,
        rel_entry: &Path,
        ops: &mut dyn Ops,
    ) -> Result<PathBuf> {
        let dest_parent = self.ensure_rel_dir(rel_dir, ops)?;
        let backup_rel = self.backup_display_path(rel_entry);
        ops.rename_noreplace(
            RenameKind::MoveToBackup,
            rel_entry,
            src_dir,
            name,
            &dest_parent,
            name,
        )
        .map_err(|err| {
            anyhow::anyhow!(
                "cannot back up {} to {}: {err}",
                safe_path(rel_entry),
                safe_path(&backup_rel)
            )
        })?;
        self.touched_rel_dirs.insert(rel_dir.to_path_buf());
        Ok(backup_rel)
    }

    pub(super) fn fsync_all(self, ops: &mut dyn Ops) -> Result<()> {
        let run_base = Path::new(META_DIR).join(BACKUPS_DIR).join(&self.run_name);
        for rel in self.touched_rel_dirs.iter().rev() {
            if rel.as_os_str().is_empty() {
                ops.fsync_dir(DirRole::Backup, &run_base, &self.run_dir)?;
                continue;
            }
            let dir = open_private_rel_dir(&self.run_dir, rel)?;
            ops.fsync_dir(DirRole::Backup, &run_base.join(rel), &dir)?;
        }
        Ok(())
    }

    fn ensure_rel_dir(&mut self, rel_dir: &Path, ops: &mut dyn Ops) -> Result<File> {
        let mut current = File::from(fs::openat(
            &self.run_dir,
            ".",
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
            Mode::empty(),
        )?);
        let mut cur_rel = PathBuf::new();
        for component in rel_dir.components() {
            let Component::Normal(part) = component else {
                bail!("invalid backup relative path {}", safe_path(rel_dir));
            };
            let next_rel = cur_rel.join(part);
            let display_rel = self.backup_display_path(&next_rel);
            let (child, _, created) = ensure_dir(
                &current,
                part,
                true,
                MkdirKind::BackupDir,
                &display_rel,
                ops,
            )?;
            if created {
                ops.fsync_dir(
                    DirRole::Backup,
                    &self.backup_display_path(&cur_rel),
                    &current,
                )?;
            }
            current = child;
            cur_rel = next_rel;
        }
        Ok(current)
    }

    fn backup_display_path(&self, rel: &Path) -> PathBuf {
        Path::new(META_DIR)
            .join(BACKUPS_DIR)
            .join(&self.run_name)
            .join(rel)
    }
}

fn open_private_rel_dir(base: &File, rel: &Path) -> Result<File> {
    let mut current = File::from(fs::openat(
        base,
        ".",
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
    )?);
    for component in rel.components() {
        let Component::Normal(part) = component else {
            bail!("invalid backup path {}", safe_path(rel));
        };
        let next = File::from(
            fs::openat(
                &current,
                part,
                OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::empty(),
            )
            .with_context(|| format!("cannot open backup directory {}", safe_path(rel)))?,
        );
        check_profile_root(&next)
            .with_context(|| format!("unsafe backup directory {}", safe_path(rel)))?;
        current = next;
    }
    Ok(current)
}
