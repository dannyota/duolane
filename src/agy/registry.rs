use super::hub::RECORD_LIMIT;
use anyhow::{Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
};
use uuid::Uuid;

#[derive(Serialize, Deserialize)]
struct Records {
    workspace: PathBuf,
    ids: VecDeque<String>,
}
pub(super) fn registry_path(dir: &Path, cwd: &Path) -> PathBuf {
    use std::fmt::Write;
    use std::os::unix::ffi::OsStrExt;
    let digest = ring::digest::digest(&ring::digest::SHA256, cwd.as_os_str().as_bytes());
    let mut name = String::from("sessions-");
    for byte in digest.as_ref() {
        let _ = write!(name, "{byte:02x}");
    }
    dir.join(name)
}
pub(super) fn read_records(dir: &std::fs::File, cwd: &Path) -> Result<VecDeque<String>> {
    use std::io::Read;
    let name = registry_path(Path::new(""), cwd);
    let file = match rustix::fs::openat(
        dir,
        &name,
        rustix::fs::OFlags::RDONLY
            | rustix::fs::OFlags::NOFOLLOW
            | rustix::fs::OFlags::CLOEXEC
            | rustix::fs::OFlags::NONBLOCK,
        rustix::fs::Mode::empty(),
    ) {
        Ok(file) => std::fs::File::from(file),
        Err(rustix::io::Errno::NOENT) => return Ok(VecDeque::new()),
        Err(_) => bail!("cannot read sessions"),
    };
    use std::os::unix::fs::MetadataExt;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o777 != 0o600 {
        bail!("invalid session registry permissions");
    }
    let mut bytes = Vec::new();
    file.take(512 * 1024 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > 512 * 1024 {
        bail!("session registry too large");
    }
    let records: Records =
        serde_json::from_slice(&bytes).map_err(|_| anyhow!("invalid session registry"))?;
    if records.workspace != cwd
        || records.ids.len() > RECORD_LIMIT
        || records
            .ids
            .iter()
            .any(|s| s.is_empty() || s.len() > 256 || s.chars().any(char::is_control))
    {
        bail!("invalid session registry");
    }
    Ok(records.ids)
}
#[cfg(test)]
pub(super) fn write_records(dir: &std::fs::File, cwd: &Path, ids: &VecDeque<String>) -> Result<()> {
    write_records_controlled(dir, cwd, ids, &std::sync::atomic::AtomicBool::new(false))
}
pub(super) fn write_records_controlled(
    dir: &std::fs::File,
    cwd: &Path,
    ids: &VecDeque<String>,
    abandoned: &std::sync::atomic::AtomicBool,
) -> Result<()> {
    use std::io::Write;
    let name = format!(".sessions-{}", Uuid::new_v4());
    let result = (|| -> Result<()> {
        let mut file = std::fs::File::from(rustix::fs::openat(
            dir,
            name.as_str(),
            rustix::fs::OFlags::WRONLY
                | rustix::fs::OFlags::CREATE
                | rustix::fs::OFlags::EXCL
                | rustix::fs::OFlags::NOFOLLOW
                | rustix::fs::OFlags::CLOEXEC,
            rustix::fs::Mode::from_raw_mode(0o600),
        )?);
        let bytes = serde_json::to_vec(&Records {
            workspace: cwd.to_owned(),
            ids: ids.clone(),
        })?;
        if bytes.len() > 512 * 1024 {
            bail!("session registry too large");
        }
        file.write_all(&bytes)?;
        file.flush()?;
        file.sync_all()?;
        if abandoned.load(std::sync::atomic::Ordering::Acquire) {
            bail!("project directory is not responding");
        }
        rustix::fs::renameat(dir, name.as_str(), dir, registry_path(Path::new(""), cwd))?;
        Ok(())
    })();
    if result.is_err() {
        let _ = rustix::fs::unlinkat(dir, name.as_str(), rustix::fs::AtFlags::empty());
    }
    result.map_err(|_| anyhow!("cannot persist sessions"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn registry_stays_in_open_directory_after_replacement() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("state");
        std::fs::create_dir(&dir).unwrap();
        let opened = std::fs::File::open(&dir).unwrap();
        std::fs::rename(&dir, root.path().join("old")).unwrap();
        std::fs::create_dir(&dir).unwrap();
        let cwd = Path::new("/workspace");
        write_records(&opened, cwd, &VecDeque::from(["one".into()])).unwrap();
        assert_eq!(read_records(&opened, cwd).unwrap()[0], "one");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
    }
}
