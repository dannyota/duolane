use anyhow::Result;
use std::fs::{File, Metadata};
use std::os::unix::fs::MetadataExt;

pub(super) const ABSENT_DEFAULT_IDENTITY: &str = "absent";

fn identity_from_metadata(stat: &Metadata) -> Option<String> {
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

pub(super) fn identity(dir: &File) -> Result<Option<String>> {
    let stat = dir.metadata()?;
    Ok(identity_from_metadata(&stat))
}

pub(super) fn default_identity() -> Option<String> {
    let home = std::env::var_os("HOME").filter(|value| !value.is_empty())?;
    let path = std::path::PathBuf::from(home).join(".claude");
    match std::fs::metadata(&path) {
        Ok(stat) if stat.is_dir() => identity_from_metadata(&stat),
        Ok(_) => None,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            match std::fs::symlink_metadata(&path) {
                Err(meta_error) if meta_error.kind() == std::io::ErrorKind::NotFound => {
                    Some(ABSENT_DEFAULT_IDENTITY.to_owned())
                }
                _ => None,
            }
        }
        Err(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::symlink;
    use std::process::Command;

    #[test]
    #[ignore]
    fn default_identity_probe() {
        let home = std::env::var_os("TEST_HOME").unwrap();
        unsafe {
            std::env::set_var("HOME", &home);
        }
        let path = std::path::PathBuf::from(&home).join(".claude");
        std::fs::write(&path, b"not a dir").unwrap();
        assert_eq!(default_identity(), None);
        std::fs::remove_file(&path).unwrap();

        let c_path = CString::new(path.as_os_str().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) }, 0);
        assert_eq!(default_identity(), None);
        std::fs::remove_file(&path).unwrap();

        symlink("missing", &path).unwrap();
        assert_eq!(default_identity(), None);
        std::fs::remove_file(&path).unwrap();

        assert_eq!(default_identity().as_deref(), Some(ABSENT_DEFAULT_IDENTITY));

        std::fs::create_dir(&path).unwrap();
        let expected = identity(&File::open(&path).unwrap()).unwrap();
        assert!(expected.is_some());
        assert_eq!(default_identity(), expected);

        let target = std::path::PathBuf::from(&home).join("target");
        std::fs::rename(&path, &target).unwrap();
        symlink(&target, &path).unwrap();
        assert_eq!(default_identity(), expected);
    }

    #[test]
    fn default_identity_requires_directory_without_opening_fifo() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("home");
        std::fs::create_dir(&home).unwrap();
        assert!(
            Command::new(std::env::current_exe().unwrap())
                .env_clear()
                .env("HOME", &home)
                .env("TEST_HOME", &home)
                .args([
                    "--exact",
                    "--ignored",
                    "claude_accounts::identity::tests::default_identity_probe",
                ])
                .status()
                .unwrap()
                .success()
        );
    }
}
