use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use anyhow::{Result, bail};
use rustix::fs::{AtFlags, Mode};
use rustix::io::Errno;

use super::core_tests::{make_profile, single_backup_run_dir};
use super::exdev_tests::no_temp_files;
use super::ops::{DirRole, MkdirKind, Ops, ReadVerifyPoint, RenameKind, UnlinkVerifyPoint};
use super::{Limits, prepare, prepare_with};
use crate::claude_accounts::shared_config::paths::rename_noreplace_errno;

type RenameHook = Box<dyn FnMut(RenameKind, &Path)>;
type MkdirHook = Box<dyn FnMut(MkdirKind, &Path)>;
type FallibleHook = Box<dyn FnMut() -> Result<()>>;

struct EexistRaceOps {
    exdev: bool,
    on_rename: RenameHook,
    on_mkdir: MkdirHook,
}

impl Ops for EexistRaceOps {
    fn rename_noreplace(
        &mut self,
        kind: RenameKind,
        rel: &Path,
        from_dir: &File,
        from: &OsStr,
        to_dir: &File,
        to: &OsStr,
    ) -> std::result::Result<(), Errno> {
        (self.on_rename)(kind, rel);
        if self.exdev && kind == RenameKind::MoveToTarget {
            return Err(Errno::XDEV);
        }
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
        (self.on_mkdir)(kind, rel);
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
fn step3_eexist_dispatches_by_actual_type_for_renames_publishes_and_mkdirat() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let home = root.join("home");
    let claude = home.join(".claude");
    fs::create_dir(&home).unwrap();
    let (profile, profile_fd) = make_profile(&root, "same-fs");

    fs::create_dir(profile.join("plans")).unwrap();
    fs::write(profile.join("plans/same.md"), b"same").unwrap();
    fs::write(profile.join("plans/diff.md"), b"profile-diff").unwrap();
    fs::write(profile.join("plans/to-dir.md"), b"profile-file").unwrap();
    fs::create_dir_all(profile.join("projects/dir-merge")).unwrap();
    fs::write(profile.join("projects/dir-merge/from-prof.jsonl"), b"p").unwrap();
    fs::create_dir_all(profile.join("projects/dir-to-file")).unwrap();
    fs::write(profile.join("projects/dir-to-file/child.jsonl"), b"c").unwrap();

    let claude_a = claude.clone();
    let mut ops = EexistRaceOps {
        exdev: false,
        on_rename: Box::new(move |kind, rel| {
            if kind != RenameKind::MoveToTarget {
                return;
            }
            if rel == Path::new("plans/same.md") {
                fs::write(claude_a.join("plans/same.md"), b"same").unwrap();
            } else if rel == Path::new("plans/diff.md") {
                fs::write(claude_a.join("plans/diff.md"), b"claude-diff").unwrap();
            } else if rel == Path::new("plans/to-dir.md") {
                fs::create_dir(claude_a.join("plans/to-dir.md")).unwrap();
            } else if rel == Path::new("projects/dir-merge") {
                fs::create_dir(claude_a.join("projects/dir-merge")).unwrap();
                fs::write(claude_a.join("projects/dir-merge/from-claude.jsonl"), b"x").unwrap();
            } else if rel == Path::new("projects/dir-to-file") {
                fs::write(claude_a.join("projects/dir-to-file"), b"raced-file").unwrap();
            }
        }),
        on_mkdir: Box::new(|_, _| {}),
    };
    let mut warnings = Vec::new();
    prepare_with(
        &profile_fd,
        &profile,
        &home,
        Limits::PRODUCTION,
        &mut ops,
        &mut |msg| warnings.push(msg.to_owned()),
    )
    .unwrap();
    assert_eq!(warnings.len(), 3);
    assert_eq!(fs::read(claude.join("plans/same.md")).unwrap(), b"same");
    assert_eq!(
        fs::read(claude.join("plans/diff.md")).unwrap(),
        b"claude-diff"
    );
    assert!(claude.join("plans/to-dir.md").is_dir());
    assert_eq!(
        fs::read(claude.join("projects/dir-merge/from-prof.jsonl")).unwrap(),
        b"p"
    );
    assert_eq!(
        fs::read(claude.join("projects/dir-merge/from-claude.jsonl")).unwrap(),
        b"x"
    );
    assert_eq!(
        fs::read(claude.join("projects/dir-to-file")).unwrap(),
        b"raced-file"
    );
    let run = single_backup_run_dir(&profile);
    assert!(!run.join("plans/same.md").exists());
    assert_eq!(
        fs::read(run.join("plans/diff.md")).unwrap(),
        b"profile-diff"
    );
    assert_eq!(
        fs::read(run.join("plans/to-dir.md")).unwrap(),
        b"profile-file"
    );
    assert_eq!(
        fs::read(run.join("projects/dir-to-file/child.jsonl")).unwrap(),
        b"c"
    );

    let (exdev_profile, exdev_fd) = make_profile(&root, "exdev-race");
    fs::create_dir(exdev_profile.join("tasks")).unwrap();
    fs::write(exdev_profile.join("tasks/pub-race.json"), b"prof").unwrap();
    fs::create_dir_all(exdev_profile.join("paste-cache/mk-merge")).unwrap();
    fs::write(exdev_profile.join("paste-cache/mk-merge/a.txt"), b"from-p").unwrap();
    fs::create_dir_all(exdev_profile.join("paste-cache/mk-file")).unwrap();
    fs::write(exdev_profile.join("paste-cache/mk-file/b.txt"), b"from-b").unwrap();

    let claude_b = claude.clone();
    let claude_c = claude.clone();
    let mut ops = EexistRaceOps {
        exdev: true,
        on_rename: Box::new(move |kind, rel| {
            if kind == RenameKind::PublishExdev && rel == Path::new("tasks/pub-race.json") {
                fs::write(claude_b.join("tasks/pub-race.json"), b"raced").unwrap();
            }
        }),
        on_mkdir: Box::new(move |kind, rel| {
            if kind != MkdirKind::ExdevDir {
                return;
            }
            if rel == Path::new("paste-cache/mk-merge") {
                fs::create_dir(claude_c.join("paste-cache/mk-merge")).unwrap();
                fs::write(claude_c.join("paste-cache/mk-merge/existing.txt"), b"e").unwrap();
            } else if rel == Path::new("paste-cache/mk-file") {
                fs::write(claude_c.join("paste-cache/mk-file"), b"file-wins").unwrap();
            }
        }),
    };
    let mut warnings = Vec::new();
    prepare_with(
        &exdev_fd,
        &exdev_profile,
        &home,
        Limits::PRODUCTION,
        &mut ops,
        &mut |msg| warnings.push(msg.to_owned()),
    )
    .unwrap();
    assert_eq!(warnings.len(), 2);
    no_temp_files(&claude.join("tasks"));
    assert_eq!(
        fs::read(claude.join("tasks/pub-race.json")).unwrap(),
        b"raced"
    );
    assert_eq!(
        fs::read(claude.join("paste-cache/mk-merge/a.txt")).unwrap(),
        b"from-p"
    );
    assert_eq!(
        fs::read(claude.join("paste-cache/mk-merge/existing.txt")).unwrap(),
        b"e"
    );
    assert_eq!(
        fs::read(claude.join("paste-cache/mk-file")).unwrap(),
        b"file-wins"
    );

    let (sym_profile, sym_fd) = make_profile(&root, "sym-race");
    fs::create_dir(sym_profile.join("plans")).unwrap();
    fs::write(sym_profile.join("plans/evil.md"), b"stay").unwrap();
    let claude_d = claude.clone();
    let root_d = root.clone();
    let mut ops = EexistRaceOps {
        exdev: true,
        on_rename: Box::new(move |kind, rel| {
            if kind == RenameKind::PublishExdev && rel == Path::new("plans/evil.md") {
                symlink(root_d.join("outside"), claude_d.join("plans/evil.md")).unwrap();
            }
        }),
        on_mkdir: Box::new(|_, _| {}),
    };
    assert!(
        prepare_with(
            &sym_fd,
            &sym_profile,
            &home,
            Limits::PRODUCTION,
            &mut ops,
            &mut |_| {}
        )
        .is_err()
    );
    no_temp_files(&claude.join("plans"));
    assert_eq!(
        fs::read(sym_profile.join("plans/evil.md")).unwrap(),
        b"stay"
    );
}

struct ReadVerifyTrigger {
    point: ReadVerifyPoint,
    rel: PathBuf,
    cb: FallibleHook,
}

struct UnlinkVerifyTrigger {
    point: UnlinkVerifyPoint,
    rel: PathBuf,
    cb: FallibleHook,
}

struct AppendRaceOps {
    exdev: bool,
    on_read_verify: Option<ReadVerifyTrigger>,
    on_unlink_verify: Option<UnlinkVerifyTrigger>,
}

impl Ops for AppendRaceOps {
    fn rename_noreplace(
        &mut self,
        kind: RenameKind,
        _: &Path,
        from_dir: &File,
        from: &OsStr,
        to_dir: &File,
        to: &OsStr,
    ) -> std::result::Result<(), Errno> {
        if self.exdev && kind == RenameKind::MoveToTarget {
            return Err(Errno::XDEV);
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

    fn after_read_before_verify(&mut self, point: ReadVerifyPoint, rel: &Path) -> Result<()> {
        if let Some(trigger) = &mut self.on_read_verify
            && trigger.point == point
            && trigger.rel == rel
        {
            return (trigger.cb)();
        }
        Ok(())
    }

    fn before_pre_unlink_verify(&mut self, point: UnlinkVerifyPoint, rel: &Path) -> Result<()> {
        if let Some(trigger) = &mut self.on_unlink_verify
            && trigger.point == point
            && trigger.rel == rel
        {
            return (trigger.cb)();
        }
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

fn append_bytes(path: &Path, extra: &[u8]) {
    OpenOptions::new()
        .append(true)
        .open(path)
        .unwrap()
        .write_all(extra)
        .unwrap();
}

impl AppendRaceOps {
    fn on_read(
        exdev: bool,
        point: ReadVerifyPoint,
        rel: &str,
        file: PathBuf,
        extra: &'static [u8],
    ) -> Self {
        Self {
            exdev,
            on_read_verify: Some(ReadVerifyTrigger {
                point,
                rel: PathBuf::from(rel),
                cb: Box::new(move || {
                    append_bytes(&file, extra);
                    Ok(())
                }),
            }),
            on_unlink_verify: None,
        }
    }

    fn on_unlink(exdev: bool, point: UnlinkVerifyPoint, rel: &str, cb: FallibleHook) -> Self {
        Self {
            exdev,
            on_read_verify: None,
            on_unlink_verify: Some(UnlinkVerifyTrigger {
                point,
                rel: PathBuf::from(rel),
                cb,
            }),
        }
    }
}

#[test]
fn concurrent_append_refuses_on_exdev_and_dedup_and_recovers_idempotently() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let home = root.join("home");
    let claude = home.join(".claude");
    fs::create_dir(&home).unwrap();

    let (p1, p1_fd) = make_profile(&root, "p1");
    fs::create_dir(p1.join("plans")).unwrap();
    let p1_file = p1.join("plans/a.md");
    fs::write(&p1_file, b"orig").unwrap();
    let mut ops = AppendRaceOps::on_read(
        true,
        ReadVerifyPoint::ExdevCopy,
        "plans/a.md",
        p1_file.clone(),
        b"++read",
    );
    assert!(
        prepare_with(
            &p1_fd,
            &p1,
            &home,
            Limits::PRODUCTION,
            &mut ops,
            &mut |_| {}
        )
        .is_err()
    );
    assert_eq!(fs::read(&p1_file).unwrap(), b"orig++read");
    assert!(!claude.join("plans/a.md").exists());
    no_temp_files(&claude.join("plans"));
    prepare(&p1_fd, &p1, &home, &mut |_| {}).unwrap();
    assert_eq!(fs::read(claude.join("plans/a.md")).unwrap(), b"orig++read");

    let (p2, p2_fd) = make_profile(&root, "p2");
    fs::create_dir(p2.join("plans")).unwrap();
    let p2_file = p2.join("plans/b.md");
    fs::write(&p2_file, b"orig").unwrap();
    let p2_clone = p2_file.clone();
    let mut ops = AppendRaceOps::on_unlink(
        true,
        UnlinkVerifyPoint::ExdevSource,
        "plans/b.md",
        Box::new(move || {
            append_bytes(&p2_clone, b"++late");
            Ok(())
        }),
    );
    assert!(
        prepare_with(
            &p2_fd,
            &p2,
            &home,
            Limits::PRODUCTION,
            &mut ops,
            &mut |_| {}
        )
        .is_err()
    );
    assert_eq!(fs::read(&p2_file).unwrap(), b"orig++late");
    assert_eq!(fs::read(claude.join("plans/b.md")).unwrap(), b"orig");
    let mut warnings = Vec::new();
    prepare(&p2_fd, &p2, &home, &mut |msg| warnings.push(msg.to_owned())).unwrap();
    assert_eq!(warnings.len(), 1);
    assert_eq!(fs::read(claude.join("plans/b.md")).unwrap(), b"orig");
    let run = single_backup_run_dir(&p2);
    assert_eq!(fs::read(run.join("plans/b.md")).unwrap(), b"orig++late");

    let (p3, p3_fd) = make_profile(&root, "p3");
    fs::create_dir(p3.join("plans")).unwrap();
    fs::write(claude.join("plans/c.md"), b"same").unwrap();
    let p3_file = p3.join("plans/c.md");
    fs::write(&p3_file, b"same").unwrap();
    let mut ops = AppendRaceOps::on_read(
        false,
        ReadVerifyPoint::DedupCompare,
        "plans/c.md",
        p3_file.clone(),
        b"++cmp",
    );
    assert!(
        prepare_with(
            &p3_fd,
            &p3,
            &home,
            Limits::PRODUCTION,
            &mut ops,
            &mut |_| {}
        )
        .is_err()
    );
    assert_eq!(fs::read(&p3_file).unwrap(), b"same++cmp");
    let mut warnings = Vec::new();
    prepare(&p3_fd, &p3, &home, &mut |msg| warnings.push(msg.to_owned())).unwrap();
    assert_eq!(warnings.len(), 1);
    let run = single_backup_run_dir(&p3);
    assert_eq!(fs::read(run.join("plans/c.md")).unwrap(), b"same++cmp");

    let (p4, p4_fd) = make_profile(&root, "p4");
    fs::create_dir(p4.join("plans")).unwrap();
    fs::write(claude.join("plans/d.md"), b"same").unwrap();
    let p4_file = p4.join("plans/d.md");
    fs::write(&p4_file, b"same").unwrap();
    let p4_clone = p4_file.clone();
    let mut ops = AppendRaceOps::on_unlink(
        false,
        UnlinkVerifyPoint::Dedup,
        "plans/d.md",
        Box::new(move || {
            append_bytes(&p4_clone, b"++unlink");
            Ok(())
        }),
    );
    assert!(
        prepare_with(
            &p4_fd,
            &p4,
            &home,
            Limits::PRODUCTION,
            &mut ops,
            &mut |_| {}
        )
        .is_err()
    );
    assert_eq!(fs::read(&p4_file).unwrap(), b"same++unlink");
    let mut warnings = Vec::new();
    prepare(&p4_fd, &p4, &home, &mut |msg| warnings.push(msg.to_owned())).unwrap();
    assert_eq!(warnings.len(), 1);
    let run = single_backup_run_dir(&p4);
    assert_eq!(fs::read(run.join("plans/d.md")).unwrap(), b"same++unlink");

    let (p5, p5_fd) = make_profile(&root, "p5");
    fs::create_dir(p5.join("plans")).unwrap();
    fs::write(p5.join("plans/e.md"), b"crash-recover").unwrap();
    let mut ops = AppendRaceOps::on_unlink(
        true,
        UnlinkVerifyPoint::ExdevSource,
        "plans/e.md",
        Box::new(|| bail!("simulated crash before source unlink")),
    );
    assert!(
        prepare_with(
            &p5_fd,
            &p5,
            &home,
            Limits::PRODUCTION,
            &mut ops,
            &mut |_| {}
        )
        .is_err()
    );
    assert_eq!(
        fs::read(claude.join("plans/e.md")).unwrap(),
        b"crash-recover"
    );
    assert_eq!(fs::read(p5.join("plans/e.md")).unwrap(), b"crash-recover");
    let mut warnings = Vec::new();
    prepare(&p5_fd, &p5, &home, &mut |msg| warnings.push(msg.to_owned())).unwrap();
    assert!(warnings.is_empty());
    assert!(!p5.join(".duolane-config").exists());
}
