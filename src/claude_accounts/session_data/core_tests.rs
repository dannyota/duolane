use std::ffi::OsStr;
use std::fs::{self, File};
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};

use anyhow::Result;
use rustix::fs::{AtFlags, Mode};
use rustix::io::Errno;

use super::ops::{DirRole, MkdirKind, Ops, ReadVerifyPoint, RenameKind, UnlinkVerifyPoint};
use super::{Limits, SHARED_SESSION_DIRS, check, prepare, prepare_with};
use crate::claude_accounts::shared_config::paths::rename_noreplace_errno;

pub(super) fn make_profile(root: &Path, name: &str) -> (PathBuf, File) {
    let store = root.join("accounts");
    fs::create_dir_all(&store).unwrap();
    let profile = store.join(name);
    fs::create_dir(&profile).unwrap();
    fs::set_permissions(&profile, fs::Permissions::from_mode(0o700)).unwrap();
    let fd = File::open(&profile).unwrap();
    (profile, fd)
}

pub(super) fn mode_of(path: &Path) -> u32 {
    fs::symlink_metadata(path).unwrap().permissions().mode() & 0o7777
}

pub(super) fn single_backup_run_dir(profile: &Path) -> PathBuf {
    let runs: Vec<PathBuf> = fs::read_dir(profile.join(".duolane-config/backups"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    assert_eq!(runs.len(), 1);
    let name = runs[0].file_name().unwrap().to_str().unwrap();
    assert!(name.starts_with("session-migration-"));
    assert_eq!(mode_of(&runs[0]), 0o700);
    runs[0].clone()
}

#[test]
fn production_limits_match_security_design() {
    assert_eq!(Limits::PRODUCTION.max_depth, 16);
    assert_eq!(Limits::PRODUCTION.max_entries, 50_000);
    assert_eq!(Limits::PRODUCTION.max_file_bytes, 256 * 1024 * 1024);
    assert_eq!(Limits::PRODUCTION.buffer_bytes, 64 * 1024);
    assert_eq!(
        Limits::PRODUCTION.lock_wait,
        std::time::Duration::from_secs(30)
    );
}

#[test]
fn fresh_profile_creates_targets_links_five_items_keeps_private_state_and_is_idempotent() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let home = root.join("home");
    fs::create_dir(&home).unwrap();
    let (profile, profile_fd) = make_profile(&root, "profile");
    fs::write(profile.join("history.jsonl"), b"{\"display\":\"hi\"}\n").unwrap();
    fs::create_dir(profile.join("sessions")).unwrap();
    fs::write(profile.join("sessions/active.key"), b"key").unwrap();

    check(&profile_fd, &profile, &home).unwrap();
    assert!(!home.join(".claude").exists());
    for item in SHARED_SESSION_DIRS {
        assert!(fs::symlink_metadata(profile.join(item)).is_err());
    }

    let mut warnings = Vec::new();
    prepare(&profile_fd, &profile, &home, &mut |msg| {
        warnings.push(msg.to_owned())
    })
    .unwrap();
    assert!(warnings.is_empty());

    let claude = home.join(".claude");
    assert_eq!(mode_of(&claude), 0o700);
    for item in SHARED_SESSION_DIRS {
        let target = claude.join(item);
        assert!(target.is_dir());
        assert_eq!(mode_of(&target), 0o700);
        let link = profile.join(item);
        assert!(
            fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(fs::read_link(&link).unwrap(), target);
    }
    assert!(
        !fs::symlink_metadata(profile.join("history.jsonl"))
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert!(
        !fs::symlink_metadata(profile.join("sessions"))
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(
        fs::read(profile.join("sessions/active.key")).unwrap(),
        b"key"
    );

    prepare(&profile_fd, &profile, &home, &mut |msg| {
        warnings.push(msg.to_owned())
    })
    .unwrap();
    assert!(warnings.is_empty());

    fs::remove_dir(claude.join("plans")).unwrap();
    check(&profile_fd, &profile, &home).unwrap();
    assert!(!claude.join("plans").exists());
    prepare(&profile_fd, &profile, &home, &mut |msg| {
        warnings.push(msg.to_owned())
    })
    .unwrap();
    assert!(warnings.is_empty());
    assert_eq!(mode_of(&claude.join("plans")), 0o700);
    assert_eq!(
        fs::read_link(profile.join("plans")).unwrap(),
        claude.join("plans")
    );
}

#[test]
fn legacy_depth_one_project_links_all_three_forms_and_duolane_projects_removed() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let real_home = root.join("real-home");
    let home_alias = root.join("home-alias");
    let dotfiles_claude = root.join("dotfiles/claude");
    fs::create_dir(&real_home).unwrap();
    symlink(&real_home, &home_alias).unwrap();
    fs::create_dir_all(dotfiles_claude.join("projects/proj-raw")).unwrap();
    fs::create_dir_all(dotfiles_claude.join("projects/proj-canon")).unwrap();
    fs::create_dir_all(dotfiles_claude.join("projects/proj-resolved")).unwrap();
    fs::write(
        dotfiles_claude.join("projects/proj-raw/keep.jsonl"),
        b"shared",
    )
    .unwrap();
    fs::set_permissions(
        dotfiles_claude.join("projects"),
        fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    symlink(&dotfiles_claude, real_home.join(".claude")).unwrap();

    let (profile, profile_fd) = make_profile(&root, "profile");
    fs::create_dir_all(profile.join("projects/proj-local")).unwrap();
    fs::write(
        profile.join("projects/proj-local/turn.jsonl"),
        b"local-session",
    )
    .unwrap();
    symlink(
        home_alias.join(".claude/projects/proj-raw"),
        profile.join("projects/proj-raw"),
    )
    .unwrap();
    symlink(
        real_home.join(".claude/projects/proj-canon"),
        profile.join("projects/proj-canon"),
    )
    .unwrap();
    symlink(
        dotfiles_claude.join("projects/proj-resolved"),
        profile.join("projects/proj-resolved"),
    )
    .unwrap();

    let legacy_meta = profile.join(".duolane-projects");
    fs::create_dir(&legacy_meta).unwrap();
    for key in ["proj-raw", "proj-canon", "proj-resolved"] {
        let record = legacy_meta.join(key);
        fs::write(&record, format!("/work/{key}")).unwrap();
        fs::set_permissions(&record, fs::Permissions::from_mode(0o600)).unwrap();
    }

    let mut warnings = Vec::new();
    prepare(&profile_fd, &profile, &home_alias, &mut |msg| {
        warnings.push(msg.to_owned())
    })
    .unwrap();
    assert!(warnings.is_empty());

    assert_eq!(
        fs::read_link(profile.join("projects")).unwrap(),
        real_home.join(".claude/projects")
    );
    assert!(!legacy_meta.exists());
    assert_eq!(
        fs::read(dotfiles_claude.join("projects/proj-local/turn.jsonl")).unwrap(),
        b"local-session"
    );
    assert_eq!(
        fs::read(dotfiles_claude.join("projects/proj-raw/keep.jsonl")).unwrap(),
        b"shared"
    );
    assert_eq!(mode_of(&dotfiles_claude.join("projects")), 0o755);
}

type PathHook = Box<dyn FnMut(&Path)>;

struct MkdirRaceOps {
    on_target_root: Option<PathHook>,
    on_target_item: Option<PathHook>,
}

impl Ops for MkdirRaceOps {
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
        kind: MkdirKind,
        rel: &Path,
        parent: &File,
        name: &OsStr,
        mode: Mode,
    ) -> std::result::Result<(), Errno> {
        match kind {
            MkdirKind::TargetRoot => {
                if let Some(cb) = &mut self.on_target_root {
                    cb(rel);
                }
            }
            MkdirKind::TargetItem => {
                if let Some(cb) = &mut self.on_target_item {
                    cb(rel);
                }
            }
            MkdirKind::ExdevDir | MkdirKind::BackupDir => {}
        }
        rustix::fs::mkdirat(parent, name, mode)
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
        rustix::fs::fsync(dir)?;
        Ok(())
    }

    fn unlinkat(&mut self, _: &Path, dir: &File, name: &OsStr, flags: AtFlags) -> Result<()> {
        rustix::fs::unlinkat(dir, name, flags)?;
        Ok(())
    }
}

#[test]
fn mkdirat_eexist_validates_without_deleting_hostile_and_accepts_legitimate_and_hardlinks_migrate()
{
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();

    let hostile_home = root.join("hostile-home");
    fs::create_dir(&hostile_home).unwrap();
    let (hostile_profile, hostile_fd) = make_profile(&root, "hostile-profile");
    let claude_path = hostile_home.join(".claude");
    let claude_clone = claude_path.clone();
    let mut ops = MkdirRaceOps {
        on_target_root: Some(Box::new(move |_| {
            fs::create_dir(&claude_clone).unwrap();
            fs::set_permissions(&claude_clone, fs::Permissions::from_mode(0o777)).unwrap();
        })),
        on_target_item: None,
    };
    let err = prepare_with(
        &hostile_fd,
        &hostile_profile,
        &hostile_home,
        Limits::PRODUCTION,
        &mut ops,
        &mut |_| {},
    )
    .unwrap_err();
    assert!(err.to_string().contains(".claude"));
    assert!(claude_path.is_dir());
    assert_eq!(mode_of(&claude_path), 0o777);
    assert!(fs::symlink_metadata(hostile_profile.join("projects")).is_err());

    let symlink_home = root.join("symlink-home");
    fs::create_dir_all(symlink_home.join(".claude")).unwrap();
    let outside = root.join("outside");
    fs::create_dir(&outside).unwrap();
    let (sym_profile, sym_fd) = make_profile(&root, "sym-profile");
    let target_projects = symlink_home.join(".claude/projects");
    let target_projects_clone = target_projects.clone();
    let outside_clone = outside.clone();
    let mut ops = MkdirRaceOps {
        on_target_root: None,
        on_target_item: Some(Box::new(move |rel| {
            if rel.ends_with("projects") {
                symlink(&outside_clone, &target_projects_clone).unwrap();
            }
        })),
    };
    assert!(
        prepare_with(
            &sym_fd,
            &sym_profile,
            &symlink_home,
            Limits::PRODUCTION,
            &mut ops,
            &mut |_| {}
        )
        .is_err()
    );
    assert!(
        fs::symlink_metadata(&target_projects)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert!(fs::symlink_metadata(sym_profile.join("projects")).is_err());

    let ok_home = root.join("ok-home");
    fs::create_dir(&ok_home).unwrap();
    let (ok_profile, ok_fd) = make_profile(&root, "ok-profile");
    fs::create_dir(ok_profile.join("plans")).unwrap();
    let external = root.join("owner-hardlink-peer.md");
    fs::write(&external, b"shared-inode").unwrap();
    fs::set_permissions(&external, fs::Permissions::from_mode(0o644)).unwrap();
    fs::hard_link(&external, ok_profile.join("plans/hard.md")).unwrap();

    let ok_claude = ok_home.join(".claude");
    let ok_claude_clone = ok_claude.clone();
    let ok_projects = ok_claude.join("projects");
    let ok_projects_clone = ok_projects.clone();
    let mut ops = MkdirRaceOps {
        on_target_root: Some(Box::new(move |_| {
            fs::create_dir(&ok_claude_clone).unwrap();
            fs::set_permissions(&ok_claude_clone, fs::Permissions::from_mode(0o755)).unwrap();
        })),
        on_target_item: Some(Box::new(move |rel| {
            if rel.ends_with("projects") {
                fs::create_dir(&ok_projects_clone).unwrap();
                fs::set_permissions(&ok_projects_clone, fs::Permissions::from_mode(0o755)).unwrap();
            }
        })),
    };
    let mut warnings = Vec::new();
    prepare_with(
        &ok_fd,
        &ok_profile,
        &ok_home,
        Limits::PRODUCTION,
        &mut ops,
        &mut |msg| warnings.push(msg.to_owned()),
    )
    .unwrap();
    assert!(warnings.is_empty());
    assert_eq!(mode_of(&ok_claude), 0o755);
    assert_eq!(mode_of(&ok_projects), 0o755);
    assert_eq!(mode_of(&ok_claude.join("plans")), 0o700);
    assert_eq!(
        fs::read(ok_claude.join("plans/hard.md")).unwrap(),
        b"shared-inode"
    );
    assert_eq!(mode_of(&ok_claude.join("plans/hard.md")), 0o600);
}
