use std::ffi::OsStr;
use std::fs::{self, File};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use anyhow::Result;
use rustix::fs::{AtFlags, Mode};
use rustix::io::Errno;

use super::core_tests::{make_profile, mode_of, single_backup_run_dir};
use super::ops::{DirRole, MkdirKind, Ops, ReadVerifyPoint, RenameKind, UnlinkVerifyPoint};
use super::{Limits, prepare, prepare_with};
use crate::claude_accounts::shared_config::paths::rename_noreplace_errno;

struct AbortRenameOps {
    abort_kind: RenameKind,
    abort_rel: PathBuf,
}

impl Ops for AbortRenameOps {
    fn rename_noreplace(
        &mut self,
        kind: RenameKind,
        rel: &Path,
        from_dir: &File,
        from: &OsStr,
        to_dir: &File,
        to: &OsStr,
    ) -> std::result::Result<(), Errno> {
        if kind == self.abort_kind && rel == self.abort_rel {
            return Err(Errno::IO);
        }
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
fn tightens_files_and_directory_trees_inside_profile_before_rename_even_on_abort() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let home = root.join("home");
    let claude = home.join(".claude");
    fs::create_dir_all(claude.join("tasks")).unwrap();
    fs::create_dir_all(claude.join("paste-cache")).unwrap();
    fs::write(claude.join("tasks/conflict.json"), b"from-claude").unwrap();
    fs::write(claude.join("paste-cache/clash"), b"claude-file").unwrap();

    let (profile, profile_fd) = make_profile(&root, "profile");
    fs::create_dir_all(profile.join("projects/proj/sub")).unwrap();
    fs::set_permissions(
        profile.join("projects/proj"),
        fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    fs::set_permissions(
        profile.join("projects/proj/sub"),
        fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    fs::write(
        profile.join("projects/proj/sub/transcript.jsonl"),
        b"turn-1",
    )
    .unwrap();
    fs::set_permissions(
        profile.join("projects/proj/sub/transcript.jsonl"),
        fs::Permissions::from_mode(0o644),
    )
    .unwrap();
    fs::write(profile.join("projects/proj/tool.sh"), b"#!/bin/sh\n").unwrap();
    fs::set_permissions(
        profile.join("projects/proj/tool.sh"),
        fs::Permissions::from_mode(0o755),
    )
    .unwrap();

    fs::create_dir(profile.join("plans")).unwrap();
    fs::write(profile.join("plans/notes.md"), b"plan").unwrap();
    fs::set_permissions(
        profile.join("plans/notes.md"),
        fs::Permissions::from_mode(0o644),
    )
    .unwrap();
    fs::write(profile.join("plans/run.sh"), b"#!/bin/sh\n").unwrap();
    fs::set_permissions(
        profile.join("plans/run.sh"),
        fs::Permissions::from_mode(0o755),
    )
    .unwrap();

    fs::create_dir(profile.join("tasks")).unwrap();
    fs::write(profile.join("tasks/conflict.json"), b"from-profile").unwrap();
    fs::set_permissions(
        profile.join("tasks/conflict.json"),
        fs::Permissions::from_mode(0o644),
    )
    .unwrap();

    fs::create_dir_all(profile.join("paste-cache/clash")).unwrap();
    fs::set_permissions(
        profile.join("paste-cache/clash"),
        fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    fs::write(profile.join("paste-cache/clash/a.txt"), b"paste").unwrap();
    fs::set_permissions(
        profile.join("paste-cache/clash/a.txt"),
        fs::Permissions::from_mode(0o644),
    )
    .unwrap();
    fs::write(profile.join("paste-cache/clash/exec.sh"), b"#!/bin/sh\n").unwrap();
    fs::set_permissions(
        profile.join("paste-cache/clash/exec.sh"),
        fs::Permissions::from_mode(0o755),
    )
    .unwrap();

    let mut ops = AbortRenameOps {
        abort_kind: RenameKind::MoveToTarget,
        abort_rel: PathBuf::from("projects/proj"),
    };
    assert!(
        prepare_with(
            &profile_fd,
            &profile,
            &home,
            Limits::PRODUCTION,
            &mut ops,
            &mut |_| {}
        )
        .is_err()
    );
    assert_eq!(mode_of(&profile.join("projects/proj")), 0o700);
    assert_eq!(mode_of(&profile.join("projects/proj/sub")), 0o700);
    assert_eq!(
        mode_of(&profile.join("projects/proj/sub/transcript.jsonl")),
        0o600
    );
    assert_eq!(mode_of(&profile.join("projects/proj/tool.sh")), 0o700);
    assert!(!claude.join("projects/proj").exists());

    let mut ops = AbortRenameOps {
        abort_kind: RenameKind::MoveToTarget,
        abort_rel: PathBuf::from("plans/notes.md"),
    };
    assert!(
        prepare_with(
            &profile_fd,
            &profile,
            &home,
            Limits::PRODUCTION,
            &mut ops,
            &mut |_| {}
        )
        .is_err()
    );
    assert_eq!(mode_of(&profile.join("plans/notes.md")), 0o600);
    assert!(!claude.join("plans/notes.md").exists());

    let mut ops = AbortRenameOps {
        abort_kind: RenameKind::MoveToBackup,
        abort_rel: PathBuf::from("tasks/conflict.json"),
    };
    assert!(
        prepare_with(
            &profile_fd,
            &profile,
            &home,
            Limits::PRODUCTION,
            &mut ops,
            &mut |_| {}
        )
        .is_err()
    );
    assert_eq!(mode_of(&profile.join("tasks/conflict.json")), 0o600);

    let mut ops = AbortRenameOps {
        abort_kind: RenameKind::MoveToBackup,
        abort_rel: PathBuf::from("paste-cache/clash"),
    };
    let mut run4_warnings = Vec::new();
    assert!(
        prepare_with(
            &profile_fd,
            &profile,
            &home,
            Limits::PRODUCTION,
            &mut ops,
            &mut |msg| run4_warnings.push(msg.to_owned())
        )
        .is_err()
    );
    assert_eq!(run4_warnings.len(), 1);
    assert!(run4_warnings[0].contains("tasks/conflict.json"));
    assert_eq!(mode_of(&profile.join("paste-cache/clash")), 0o700);
    assert_eq!(mode_of(&profile.join("paste-cache/clash/a.txt")), 0o600);
    assert_eq!(mode_of(&profile.join("paste-cache/clash/exec.sh")), 0o700);

    let mut warnings = Vec::new();
    prepare(&profile_fd, &profile, &home, &mut |msg| {
        warnings.push(msg.to_owned())
    })
    .unwrap();
    assert_eq!(mode_of(&claude.join("plans/notes.md")), 0o600);
    assert_eq!(mode_of(&claude.join("plans/run.sh")), 0o700);
    assert_eq!(mode_of(&claude.join("projects/proj")), 0o700);
    assert_eq!(mode_of(&claude.join("projects/proj/tool.sh")), 0o700);
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].contains("paste-cache/clash"));
}

#[test]
fn unique_moves_recursive_merge_identical_dedup_and_backups_with_filtered_stderr() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let home = root.join("home");
    let claude = home.join(".claude");
    let ansi_name = "diff\x1b[31mred\x1b[0m.jsonl";

    fs::create_dir_all(claude.join("projects/merged/nested")).unwrap();
    fs::write(
        claude.join("projects/merged/same.jsonl"),
        b"identical-bytes",
    )
    .unwrap();
    fs::write(
        claude.join("projects/merged").join(ansi_name),
        b"claude-version",
    )
    .unwrap();
    fs::write(
        claude.join("projects/merged/nested/keep.jsonl"),
        b"from-claude",
    )
    .unwrap();
    fs::create_dir_all(claude.join("plans/as-dir")).unwrap();
    fs::write(claude.join("plans/as-dir/inside.md"), b"keep-dir").unwrap();
    fs::create_dir_all(claude.join("tasks")).unwrap();
    fs::write(claude.join("tasks/as-file"), b"keep-file").unwrap();
    fs::create_dir_all(claude.join("file-history")).unwrap();
    fs::write(claude.join("file-history/same.bin"), b"exact-dup").unwrap();

    let (profile, profile_fd) = make_profile(&root, "profile");
    fs::create_dir_all(profile.join("projects/unique-dir")).unwrap();
    fs::write(
        profile.join("projects/unique-dir/u.jsonl"),
        b"unique-dir-data",
    )
    .unwrap();
    fs::create_dir_all(profile.join("projects/merged/nested")).unwrap();
    fs::write(
        profile.join("projects/merged/unique.jsonl"),
        b"unique-in-merged",
    )
    .unwrap();
    fs::write(
        profile.join("projects/merged/same.jsonl"),
        b"identical-bytes",
    )
    .unwrap();
    fs::write(
        profile.join("projects/merged").join(ansi_name),
        b"SECRET-PROFILE-CONTENT",
    )
    .unwrap();
    fs::write(
        profile.join("projects/merged/nested/added.jsonl"),
        b"added-nested",
    )
    .unwrap();
    fs::create_dir(profile.join("plans")).unwrap();
    fs::write(profile.join("plans/as-dir"), b"SECRET-TYPE-MISMATCH-FILE").unwrap();
    fs::set_permissions(
        profile.join("plans/as-dir"),
        fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    fs::create_dir_all(profile.join("tasks/as-file")).unwrap();
    fs::write(profile.join("tasks/as-file/child.txt"), b"SECRET-DIR-CHILD").unwrap();
    fs::create_dir(profile.join("file-history")).unwrap();
    fs::write(profile.join("file-history/same.bin"), b"exact-dup").unwrap();

    let mut warnings = Vec::new();
    prepare(&profile_fd, &profile, &home, &mut |msg| {
        warnings.push(msg.to_owned())
    })
    .unwrap();

    assert_eq!(
        fs::read(claude.join("projects/unique-dir/u.jsonl")).unwrap(),
        b"unique-dir-data"
    );
    assert_eq!(
        fs::read(claude.join("projects/merged/unique.jsonl")).unwrap(),
        b"unique-in-merged"
    );
    assert_eq!(
        fs::read(claude.join("projects/merged/nested/keep.jsonl")).unwrap(),
        b"from-claude"
    );
    assert_eq!(
        fs::read(claude.join("projects/merged/nested/added.jsonl")).unwrap(),
        b"added-nested"
    );
    assert_eq!(
        fs::read(claude.join("projects/merged").join(ansi_name)).unwrap(),
        b"claude-version"
    );
    assert_eq!(
        fs::read(claude.join("plans/as-dir/inside.md")).unwrap(),
        b"keep-dir"
    );
    assert_eq!(
        fs::read(claude.join("tasks/as-file")).unwrap(),
        b"keep-file"
    );

    let run_dir = single_backup_run_dir(&profile);
    assert!(!run_dir.join("projects/merged/same.jsonl").exists());
    assert!(!run_dir.join("file-history").exists());
    assert_eq!(
        fs::read(run_dir.join("projects/merged").join(ansi_name)).unwrap(),
        b"SECRET-PROFILE-CONTENT"
    );
    assert_eq!(
        mode_of(&run_dir.join("projects/merged").join(ansi_name)),
        0o600
    );
    assert_eq!(
        fs::read(run_dir.join("plans/as-dir")).unwrap(),
        b"SECRET-TYPE-MISMATCH-FILE"
    );
    assert_eq!(mode_of(&run_dir.join("plans/as-dir")), 0o700);
    assert_eq!(
        fs::read(run_dir.join("tasks/as-file/child.txt")).unwrap(),
        b"SECRET-DIR-CHILD"
    );
    assert_eq!(mode_of(&run_dir.join("tasks/as-file")), 0o700);
    assert_eq!(mode_of(&run_dir.join("tasks/as-file/child.txt")), 0o600);

    assert_eq!(warnings.len(), 3);
    assert!(warnings.iter().any(|w| w.contains("diffred.jsonl")));
    for msg in &warnings {
        assert!(!msg.contains('\x1b'));
        assert!(!msg.contains("[31m"));
        assert!(!msg.contains("SECRET-PROFILE-CONTENT"));
        assert!(!msg.contains("SECRET-TYPE-MISMATCH-FILE"));
        assert!(!msg.contains("SECRET-DIR-CHILD"));
    }

    let (dedup_only_profile, dedup_only_fd) = make_profile(&root, "dedup-only");
    fs::create_dir(dedup_only_profile.join("file-history")).unwrap();
    fs::write(
        dedup_only_profile.join("file-history/same.bin"),
        b"exact-dup",
    )
    .unwrap();
    let mut dedup_warnings = Vec::new();
    prepare(&dedup_only_fd, &dedup_only_profile, &home, &mut |msg| {
        dedup_warnings.push(msg.to_owned())
    })
    .unwrap();
    assert!(dedup_warnings.is_empty());
    assert!(!dedup_only_profile.join(".duolane-config").exists());
}

#[test]
fn leftover_migrate_temps_are_removed_and_similar_names_stay() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let home = root.join("home");
    fs::create_dir(&home).unwrap();
    let (profile, profile_fd) = make_profile(&root, "profile");
    fs::create_dir_all(profile.join("plans/sub")).unwrap();
    fs::write(profile.join("plans/new.md"), b"new").unwrap();
    fs::write(profile.join("plans/sub/x.md"), b"x").unwrap();

    let plans = home.join(".claude/plans");
    fs::create_dir_all(plans.join("sub")).unwrap();
    let id = "0b9a5d4e-8c1f-4d7a-9a3e-2f6c1d5b7e90";
    let leftover = format!(".duolane-migrate-{id}");
    let suffixed = format!(".duolane-migrate-{id}.bak");
    let uppercase = format!(
        ".duolane-migrate-{}",
        "1C4F7A2B-3D5E-4F60-8A9B-0C1D2E3F4A5B"
    );
    for name in [
        &leftover,
        &suffixed,
        &uppercase,
        &".duolane-migrate-notauuid".to_owned(),
    ] {
        fs::write(plans.join(name), b"partial").unwrap();
        fs::set_permissions(plans.join(name), fs::Permissions::from_mode(0o600)).unwrap();
    }
    fs::write(plans.join("sub").join(&leftover), b"partial").unwrap();
    fs::set_permissions(
        plans.join("sub").join(&leftover),
        fs::Permissions::from_mode(0o600),
    )
    .unwrap();
    let link_name = format!(
        ".duolane-migrate-{}",
        "2a3b4c5d-6e7f-4a8b-9c0d-1e2f3a4b5c6d"
    );
    let dir_name = format!(
        ".duolane-migrate-{}",
        "3b4c5d6e-7f8a-4b9c-8d1e-2f3a4b5c6d7e"
    );
    std::os::unix::fs::symlink(root.join("elsewhere"), plans.join(&link_name)).unwrap();
    fs::create_dir(plans.join(&dir_name)).unwrap();

    prepare(&profile_fd, &profile, &home, &mut |_| {}).unwrap();

    assert!(!plans.join(&leftover).exists());
    assert!(!plans.join("sub").join(&leftover).exists());
    assert!(plans.join(&suffixed).exists());
    assert!(plans.join(&uppercase).exists());
    assert!(plans.join(".duolane-migrate-notauuid").exists());
    assert!(
        fs::symlink_metadata(plans.join(&link_name))
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert!(plans.join(&dir_name).is_dir());
    assert_eq!(fs::read(plans.join("new.md")).unwrap(), b"new");
    assert_eq!(fs::read(plans.join("sub/x.md")).unwrap(), b"x");
}
