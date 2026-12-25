use crate::account_store::store::{check_acl, safe_mode};
use rustix::fs::{Mode, OFlags};
use std::fs::File;
use std::os::unix::fs::MetadataExt;

const NAME: &str = "models_cache.json";

pub(super) fn open(dir: &File, named: bool) -> Option<File> {
    let mut flags = OFlags::RDONLY | OFlags::NONBLOCK | OFlags::CLOEXEC | OFlags::NOCTTY;
    if named {
        flags |= OFlags::NOFOLLOW;
    }
    let file = File::from(rustix::fs::openat(dir, NAME, flags, Mode::empty()).ok()?);
    (!named || private(&file)).then_some(file)
}

fn private(file: &File) -> bool {
    let (Ok(stat), Ok(meta)) = (rustix::fs::fstat(file), file.metadata()) else {
        return false;
    };
    meta.is_file()
        && meta.nlink() == 1
        && meta.uid() == rustix::process::getuid().as_raw()
        && safe_mode::stat_is_safe(&stat, safe_mode::Kind::RegularFile)
        && check_acl(file).is_ok()
}
