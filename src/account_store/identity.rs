use anyhow::Result;
use std::fs::{File, Metadata};
use std::os::unix::fs::MetadataExt;

pub(crate) fn identity_from_metadata(stat: &Metadata) -> Option<String> {
    let birth = stat
        .created()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())?;
    Some(format!(
        "{}:{}:{}:{}",
        stat.dev(),
        stat.ino(),
        birth.as_secs(),
        birth.subsec_nanos()
    ))
}

pub(crate) fn identity(dir: &File) -> Result<Option<String>> {
    let stat = dir.metadata()?;
    Ok(identity_from_metadata(&stat))
}
