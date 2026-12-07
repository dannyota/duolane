use std::ffi::OsStr;
use std::fs::{self, File};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use anyhow::{Result, bail};
use rustix::fs::{AtFlags, Mode};
use rustix::io::Errno;

use super::core_tests::{make_profile, mode_of};
use super::ops::{DirRole, MkdirKind, Ops, ReadVerifyPoint, RenameKind, UnlinkVerifyPoint};
use super::{Limits, prepare_with};
use crate::claude_accounts::shared_config::paths::rename_noreplace_errno;

#[derive(Debug, PartialEq, Eq)]
enum Event {
    FsyncFile(PathBuf),
    Publish(PathBuf),
    FsyncDir(DirRole, PathBuf),
    Unlink(PathBuf),
}

struct ExdevRecordOps {
    events: Vec<Event>,
    fail_publish: Option<PathBuf>,
    fail_read_verify: Option<PathBuf>,
}

impl ExdevRecordOps {
    fn new() -> Self {
        Self {
            events: Vec::new(),
            fail_publish: None,
            fail_read_verify: None,
        }
    }
}

impl Ops for ExdevRecordOps {
    fn rename_noreplace(
        &mut self,
        kind: RenameKind,
        rel: &Path,
        from_dir: &File,
        from: &OsStr,
        to_dir: &File,
        to: &OsStr,
    ) -> std::result::Result<(), Errno> {
        match kind {
            RenameKind::MoveToTarget => Err(Errno::XDEV),
            RenameKind::PublishExdev => {
                if self.fail_publish.as_deref() == Some(rel) {
                    return Err(Errno::IO);
                }
                let res = rename_noreplace_errno(from_dir, from, to_dir, to);
                if res.is_ok() {
                    self.events.push(Event::Publish(rel.to_path_buf()));
                }
                res
            }
            RenameKind::MoveToBackup => rename_noreplace_errno(from_dir, from, to_dir, to),
        }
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

    fn after_read_before_verify(&mut self, _: ReadVerifyPoint, rel: &Path) -> Result<()> {
        if self.fail_read_verify.as_deref() == Some(rel) {
            bail!("simulated copy read error");
        }
        Ok(())
    }

    fn before_pre_unlink_verify(&mut self, _: UnlinkVerifyPoint, _: &Path) -> Result<()> {
        Ok(())
    }

    fn fsync_file(&mut self, rel: &Path, file: &File) -> Result<()> {
        file.sync_all()?;
        self.events.push(Event::FsyncFile(rel.to_path_buf()));
        Ok(())
    }

    fn fsync_dir(&mut self, role: DirRole, rel: &Path, dir: &File) -> Result<()> {
        rustix::fs::fsync(dir)?;
        self.events.push(Event::FsyncDir(role, rel.to_path_buf()));
        Ok(())
    }

    fn unlinkat(&mut self, rel: &Path, dir: &File, name: &OsStr, flags: AtFlags) -> Result<()> {
        rustix::fs::unlinkat(dir, name, flags)?;
        self.events.push(Event::Unlink(rel.to_path_buf()));
        Ok(())
    }
}

pub(super) fn no_temp_files(dir: &Path) {
    for entry in fs::read_dir(dir).unwrap() {
        let name = entry.unwrap().file_name();
        assert!(!name.to_string_lossy().starts_with(".duolane-migrate-"));
    }
}

#[test]
fn exdev_ordering_fsyncs_temps_then_target_dir_before_source_unlinks_and_supports_dirs_and_hardlinks()
 {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let home = root.join("home");
    fs::create_dir(&home).unwrap();
    let (profile, profile_fd) = make_profile(&root, "profile");

    fs::create_dir_all(profile.join("projects/p1/sub")).unwrap();
    let big_payload = vec![b'x'; 3500];
    fs::write(profile.join("projects/p1/a.jsonl"), &big_payload).unwrap();
    let peer = root.join("hardlink-peer.sh");
    fs::write(&peer, b"#!/bin/sh\necho ok\n").unwrap();
    fs::set_permissions(&peer, fs::Permissions::from_mode(0o755)).unwrap();
    fs::hard_link(&peer, profile.join("projects/p1/b.sh")).unwrap();
    fs::write(profile.join("projects/p1/sub/c.jsonl"), b"nested").unwrap();

    let limits = Limits {
        buffer_bytes: 1024,
        ..Limits::PRODUCTION
    };
    let mut ops = ExdevRecordOps::new();
    let mut warnings = Vec::new();
    prepare_with(&profile_fd, &profile, &home, limits, &mut ops, &mut |msg| {
        warnings.push(msg.to_owned())
    })
    .unwrap();
    assert!(warnings.is_empty());

    let claude = home.join(".claude");
    assert_eq!(
        fs::read(claude.join("projects/p1/a.jsonl")).unwrap(),
        big_payload
    );
    assert_eq!(mode_of(&claude.join("projects/p1/a.jsonl")), 0o600);
    assert_eq!(
        fs::read(claude.join("projects/p1/b.sh")).unwrap(),
        b"#!/bin/sh\necho ok\n"
    );
    assert_eq!(mode_of(&claude.join("projects/p1/b.sh")), 0o700);
    assert_eq!(
        fs::read(claude.join("projects/p1/sub/c.jsonl")).unwrap(),
        b"nested"
    );
    no_temp_files(&claude.join("projects/p1"));
    no_temp_files(&claude.join("projects/p1/sub"));

    let pos = |ev: Event| ops.events.iter().position(|e| e == &ev).unwrap();
    let fsync_a = pos(Event::FsyncFile(PathBuf::from("projects/p1/a.jsonl")));
    let pub_a = pos(Event::Publish(PathBuf::from("projects/p1/a.jsonl")));
    let fsync_b = pos(Event::FsyncFile(PathBuf::from("projects/p1/b.sh")));
    let pub_b = pos(Event::Publish(PathBuf::from("projects/p1/b.sh")));
    let target_fsync = ops
        .events
        .iter()
        .rposition(|e| *e == Event::FsyncDir(DirRole::Target, PathBuf::from("projects/p1")))
        .unwrap();
    let parent_fsync = pos(Event::FsyncDir(DirRole::Target, PathBuf::from("projects")));
    let unlink_a = pos(Event::Unlink(PathBuf::from("projects/p1/a.jsonl")));
    let unlink_b = pos(Event::Unlink(PathBuf::from("projects/p1/b.sh")));
    let source_fsync = pos(Event::FsyncDir(
        DirRole::Source,
        PathBuf::from("projects/p1"),
    ));

    assert!(parent_fsync < fsync_a);
    assert!(parent_fsync < unlink_a);
    assert!(parent_fsync < unlink_b);
    assert!(fsync_a < pub_a);
    assert!(fsync_b < pub_b);
    assert!(pub_a < target_fsync);
    assert!(pub_b < target_fsync);
    assert!(target_fsync < unlink_a);
    assert!(target_fsync < unlink_b);
    assert!(unlink_a < source_fsync);
    assert!(unlink_b < source_fsync);
    assert_eq!(
        ops.events
            .iter()
            .filter(|e| **e == Event::FsyncDir(DirRole::Target, PathBuf::from("projects/p1")))
            .count(),
        2
    );
    assert_eq!(
        ops.events
            .iter()
            .filter(|e| **e == Event::FsyncDir(DirRole::Source, PathBuf::from("projects/p1")))
            .count(),
        1
    );
}

#[test]
fn exdev_copy_and_publish_failure_unlink_temp_and_leave_source_intact() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let home = root.join("home");
    fs::create_dir(&home).unwrap();
    let (profile, profile_fd) = make_profile(&root, "profile");
    fs::create_dir(profile.join("plans")).unwrap();
    fs::write(profile.join("plans/plan.md"), b"important-plan").unwrap();

    let mut ops = ExdevRecordOps::new();
    ops.fail_read_verify = Some(PathBuf::from("plans/plan.md"));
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
    assert_eq!(
        fs::read(profile.join("plans/plan.md")).unwrap(),
        b"important-plan"
    );
    assert!(!home.join(".claude/plans/plan.md").exists());
    no_temp_files(&home.join(".claude/plans"));

    let mut ops = ExdevRecordOps::new();
    ops.fail_publish = Some(PathBuf::from("plans/plan.md"));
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
    assert_eq!(
        fs::read(profile.join("plans/plan.md")).unwrap(),
        b"important-plan"
    );
    assert!(!home.join(".claude/plans/plan.md").exists());
    no_temp_files(&home.join(".claude/plans"));

    let mut ops = ExdevRecordOps::new();
    prepare_with(
        &profile_fd,
        &profile,
        &home,
        Limits::PRODUCTION,
        &mut ops,
        &mut |_| {},
    )
    .unwrap();
    assert_eq!(
        fs::read(home.join(".claude/plans/plan.md")).unwrap(),
        b"important-plan"
    );
}
