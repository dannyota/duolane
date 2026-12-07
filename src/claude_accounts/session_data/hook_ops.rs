use std::ffi::OsStr;
use std::fs::File;
use std::path::Path;
use std::time::Duration;

use anyhow::Result;
use rustix::fs::{AtFlags, Mode};
use rustix::io::Errno;

use super::ops::{
    DirRole, MkdirKind, Ops, ReadVerifyPoint, RealOps, RenameKind, UnlinkVerifyPoint,
};

#[derive(Default)]
pub(super) struct HookOps {
    pub(super) on_after_phase1: Option<Box<dyn FnMut()>>,
    pub(super) on_sleep: Option<Box<dyn FnMut()>>,
    pub(super) sleeps: usize,
}

impl Ops for HookOps {
    fn rename_noreplace(
        &mut self,
        kind: RenameKind,
        rel: &Path,
        from_dir: &File,
        from: &OsStr,
        to_dir: &File,
        to: &OsStr,
    ) -> std::result::Result<(), Errno> {
        RealOps.rename_noreplace(kind, rel, from_dir, from, to_dir, to)
    }

    fn mkdirat(
        &mut self,
        kind: MkdirKind,
        rel: &Path,
        parent: &File,
        name: &OsStr,
        mode: Mode,
    ) -> std::result::Result<(), Errno> {
        RealOps.mkdirat(kind, rel, parent, name, mode)
    }

    fn after_read_before_verify(&mut self, point: ReadVerifyPoint, rel: &Path) -> Result<()> {
        RealOps.after_read_before_verify(point, rel)
    }

    fn before_pre_unlink_verify(&mut self, point: UnlinkVerifyPoint, rel: &Path) -> Result<()> {
        RealOps.before_pre_unlink_verify(point, rel)
    }

    fn fsync_file(&mut self, rel: &Path, file: &File) -> Result<()> {
        RealOps.fsync_file(rel, file)
    }

    fn fsync_dir(&mut self, role: DirRole, rel: &Path, dir: &File) -> Result<()> {
        RealOps.fsync_dir(role, rel, dir)
    }

    fn unlinkat(&mut self, rel: &Path, dir: &File, name: &OsStr, flags: AtFlags) -> Result<()> {
        RealOps.unlinkat(rel, dir, name, flags)
    }

    fn after_phase1(&mut self) -> Result<()> {
        if let Some(hook) = self.on_after_phase1.as_mut() {
            hook();
        }
        Ok(())
    }

    fn sleep(&mut self, duration: Duration) {
        self.sleeps += 1;
        match self.on_sleep.as_mut() {
            Some(hook) => hook(),
            None => std::thread::sleep(duration),
        }
    }
}
