use std::ffi::OsStr;
use std::fs::{self, File};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use anyhow::Result;
use rustix::fs::{AtFlags, Mode};
use rustix::io::Errno;

use super::ops::{
    DirRole, MkdirKind, Ops, ReadVerifyPoint, RealOps, RenameKind, UnlinkVerifyPoint,
};
use super::temps::remove_leftover_temps;
use crate::claude_accounts::shared_config::paths::rename_noreplace_errno;

const LEFTOVER: &str = ".duolane-migrate-0b9a5d4e-8c1f-4d7a-9a3e-2f6c1d5b7e90";

struct VanishingUnlinkOps;

impl Ops for VanishingUnlinkOps {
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
        Err(Errno::NOENT.into())
    }
}

fn dir_with_leftover(root: &Path) -> File {
    let leftover = root.join(LEFTOVER);
    fs::write(&leftover, b"partial").unwrap();
    fs::set_permissions(&leftover, fs::Permissions::from_mode(0o600)).unwrap();
    File::open(root).unwrap()
}

#[test]
fn leftover_already_gone_at_unlink_counts_as_removed() {
    let temp = tempfile::tempdir().unwrap();
    let dir = dir_with_leftover(temp.path());
    let removed =
        remove_leftover_temps(&dir, Path::new("plans"), 50_000, &mut VanishingUnlinkOps).unwrap();
    assert!(removed);
    assert!(!temp.path().join(LEFTOVER).exists());
}

#[test]
fn leftover_scan_stops_at_the_entry_limit() {
    let temp = tempfile::tempdir().unwrap();
    let dir = dir_with_leftover(temp.path());
    assert!(!remove_leftover_temps(&dir, Path::new("plans"), 0, &mut RealOps).unwrap());
    assert!(temp.path().join(LEFTOVER).exists());
    assert!(remove_leftover_temps(&dir, Path::new("plans"), 50_000, &mut RealOps).unwrap());
    assert!(!temp.path().join(LEFTOVER).exists());
}
