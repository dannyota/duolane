use anyhow::Result;
use std::fs::{File, Metadata};
use std::os::unix::fs::MetadataExt;
use std::time::SystemTime;

pub(crate) fn identity_text(device: u64, inode: u64, birth: Option<SystemTime>) -> Option<String> {
    let birth = birth?.duration_since(std::time::UNIX_EPOCH).ok()?;
    Some(format!(
        "{device}:{inode}:{}:{}",
        birth.as_secs(),
        birth.subsec_nanos()
    ))
}

pub(crate) fn identity_from_metadata(stat: &Metadata) -> Option<String> {
    identity_text(stat.dev(), stat.ino(), stat.created().ok())
}

pub(crate) fn identity(dir: &File) -> Result<Option<String>> {
    let stat = dir.metadata()?;
    Ok(identity_from_metadata(&stat))
}
