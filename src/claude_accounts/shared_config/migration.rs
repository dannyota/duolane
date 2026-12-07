use std::ffi::OsStr;
use std::fs::File;
use std::io::{BufRead, IsTerminal, Read, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use rustix::fs::{self, AtFlags, FileType, Mode, OFlags};
use rustix::io::Errno;

use super::copies::{self, BACKUPS_DIR, CopyMetadata, DesiredCopy, META_DIR, open_backups_dir};
use super::links::{self, LinkConflict, LinkTargetKind, PendingLink};
use super::paths::{
    FileId, LinkDestState, check_profile_root, check_reg_fd, cleanup_created_dir,
    inspect_link_dest, open_profile_skills, private_file_mode, rename_noreplace,
};
use crate::claude_accounts::store;

#[derive(Clone, Debug)]
pub(super) struct CopyConflict {
    pub(super) name: &'static str,
    pub(super) dest_id: FileId,
}

pub(super) fn prompt_migration_confirmation(
    profile_name: &str,
    profile_path: &Path,
    conflicts: &[PathBuf],
) -> Result<bool> {
    ensure!(
        std::io::stdin().is_terminal(),
        "configuration migration requires terminal confirmation"
    );
    let safe_name = crate::text::filter_terminal_text(profile_name);
    let backup_root = profile_path.join(META_DIR).join(BACKUPS_DIR);
    let safe_backup = crate::text::filter_terminal_text(&backup_root.to_string_lossy());
    eprintln!(
        "Profile {safe_name:?} has existing configuration that conflicts with shared configuration from ~/.claude."
    );
    eprintln!(
        "Close every Claude Code session using {safe_name:?} and reconcile any authored changes into ~/.claude first."
    );
    eprintln!("The following items will be moved to a unique backup under {safe_backup}:");
    for path in conflicts {
        let safe_path = crate::text::filter_terminal_text(&path.to_string_lossy());
        eprintln!("  {safe_path}");
    }
    eprint!(
        "Move these items to backup and continue launching {safe_name:?}? Type yes to confirm: "
    );
    std::io::stderr().flush()?;
    let mut response = String::new();
    std::io::stdin().lock().take(65).read_line(&mut response)?;
    Ok(response == "yes\n" || response == "yes\r\n")
}

pub(crate) fn create_unique_backup_run_dir(
    profile_dir: &File,
    prefix: &str,
) -> Result<(File, String)> {
    let backups = open_backups_dir(profile_dir)?;
    for _ in 0..8 {
        let name = format!("{prefix}-{}", uuid::Uuid::new_v4());
        match fs::mkdirat(&backups, name.as_str(), Mode::RWXU) {
            Ok(()) => {
                let created_stat = fs::statat(&backups, name.as_str(), AtFlags::SYMLINK_NOFOLLOW)?;
                let dir = match fs::openat(
                    &backups,
                    name.as_str(),
                    OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                    Mode::empty(),
                ) {
                    Ok(fd) => File::from(fd),
                    Err(err) => {
                        cleanup_created_dir(&backups, OsStr::new(name.as_str()), &created_stat);
                        return Err(err.into());
                    }
                };
                if let Err(err) = fs::fchmod(&dir, Mode::RWXU)
                    .map_err(anyhow::Error::from)
                    .and_then(|()| check_profile_root(&dir).map(|_| ()))
                {
                    cleanup_created_dir(&backups, OsStr::new(name.as_str()), &created_stat);
                    return Err(err);
                }
                fs::fsync(&backups)?;
                return Ok((dir, name));
            }
            Err(Errno::EXIST) => continue,
            Err(err) => return Err(err.into()),
        }
    }
    bail!("cannot allocate unique backup directory")
}

fn tighten_backed_up_regular_file(parent: &File, name: &OsStr) -> Result<()> {
    let stat = fs::statat(parent, name, AtFlags::SYMLINK_NOFOLLOW)?;
    if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile {
        return Ok(());
    }
    let file = File::from(fs::openat(
        parent,
        name,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC | OFlags::NOCTTY,
        Mode::empty(),
    )?);
    let fstat = check_reg_fd(&file)?;
    fs::fchmod(&file, private_file_mode((fstat.st_mode & 0o100) != 0))?;
    file.sync_all()?;
    Ok(())
}

pub(super) fn migrate_conflicts(
    profile_dir: &File,
    link_conflicts: &[LinkConflict],
    copy_conflicts: &[CopyConflict],
    desired_copies: &std::collections::BTreeMap<&'static str, DesiredCopy>,
    metadata: &mut CopyMetadata,
    warn: &mut dyn FnMut(&str),
) -> Result<()> {
    check_profile_root(profile_dir)?;
    let (run_dir, _) = create_unique_backup_run_dir(profile_dir, "migration")?;

    for conflict in link_conflicts {
        match &conflict.kind {
            LinkTargetKind::FixedDir(name) => {
                ensure!(
                    inspect_link_dest(profile_dir, OsStr::new(name), &conflict.target, false)?
                        == LinkDestState::ExistingReal,
                    "migration target {name} changed before move"
                );
                rename_noreplace(profile_dir, OsStr::new(name), &run_dir, OsStr::new(name))?;
                fs::fsync(&run_dir)?;
                fs::fsync(profile_dir)?;
                links::apply_pending_link(
                    profile_dir,
                    &PendingLink {
                        kind: conflict.kind.clone(),
                        target: conflict.target.clone(),
                        source_id: conflict.source_id,
                    },
                )?;
            }
            LinkTargetKind::SkillEntry(name) => {
                let profile_skills = open_profile_skills(profile_dir, false)?
                    .context("profile skills missing during migration")?;
                ensure!(
                    inspect_link_dest(&profile_skills, name, &conflict.target, true)?
                        == LinkDestState::ExistingReal,
                    "migration skill target {:?} changed before move",
                    name
                );
                let backup_skills = store::checked_private_child(&run_dir, "skills", true)?
                    .context("backup skills directory unavailable")?;
                rename_noreplace(&profile_skills, name, &backup_skills, name)?;
                fs::fsync(&backup_skills)?;
                fs::fsync(&profile_skills)?;
                tighten_backed_up_regular_file(&backup_skills, name)?;
                links::apply_pending_link(
                    profile_dir,
                    &PendingLink {
                        kind: conflict.kind.clone(),
                        target: conflict.target.clone(),
                        source_id: conflict.source_id,
                    },
                )?;
            }
        }
    }

    for conflict in copy_conflicts {
        let current_id = copies::inspect_profile_file_meta(profile_dir, conflict.name)?;
        ensure!(
            current_id == Some(conflict.dest_id),
            "migration target {} changed before move",
            conflict.name
        );
        let desired = desired_copies
            .get(conflict.name)
            .with_context(|| format!("source {} disappeared during migration", conflict.name))?;
        let name_os = OsStr::new(conflict.name);
        rename_noreplace(profile_dir, name_os, &run_dir, name_os)?;
        fs::fsync(&run_dir)?;
        fs::fsync(profile_dir)?;
        tighten_backed_up_regular_file(&run_dir, name_os)?;
        copies::publish_single_copy(profile_dir, desired, metadata, warn)?;
    }

    Ok(())
}
