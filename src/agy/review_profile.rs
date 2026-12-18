use crate::claude_accounts::store::{
    check_acl,
    safe_mode::{self, Kind},
    snapshot_acl,
};
use anyhow::{Result, ensure};
use rustix::fs::{self, AtFlags, FileType, Mode, OFlags};
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{Read, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

const SETTINGS: &[u8] = b"{\n  \"toolPermission\": \"request-review\",\n  \"permissions\": {\n    \"ask\": [\n      \"read_file(*)\",\n      \"write_file(*)\",\n      \"read_url(*)\",\n      \"execute_url(*)\",\n      \"command(*)\",\n      \"unsandboxed(*)\",\n      \"mcp(*)\"\n    ]\n  }\n}\n";
const DIR_FLAGS: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);

#[derive(Debug)]
pub(super) struct ProfileError(bool);
impl std::fmt::Display for ProfileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(if self.0 {
            "review profile cleanup failed"
        } else {
            "review policy unavailable"
        })
    }
}
impl std::error::Error for ProfileError {}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Identity {
    dev: libc::dev_t,
    ino: u64,
    uid: u32,
    gid: u32,
    mode: fs::RawMode,
    links: Option<libc::nlink_t>,
}
impl Identity {
    fn from(stat: &fs::Stat) -> Self {
        Self {
            dev: stat.st_dev,
            ino: stat.st_ino,
            uid: stat.st_uid,
            gid: stat.st_gid,
            mode: stat.st_mode,
            links: if FileType::from_raw_mode(stat.st_mode) == FileType::Directory {
                None
            } else {
                Some(stat.st_nlink)
            },
        }
    }
}
struct Checked {
    file: File,
    id: Identity,
    acl: Vec<u8>,
}

pub(super) struct ReviewProfile {
    home: PathBuf,
    name: String,
    path: Vec<Checked>,
    settings: Checked,
}

impl ReviewProfile {
    pub(super) fn create(home: &Path) -> std::result::Result<Self, ProfileError> {
        let name = format!("duolane-review-{}", uuid::Uuid::new_v4().simple());
        Self::create_inner(home, name).map_err(|_| ProfileError(false))
    }
    fn create_inner(home: &Path, name: String) -> Result<Self> {
        let mut path = walk(home)?;
        let parent = &path
            .last()
            .ok_or_else(|| anyhow::anyhow!("missing parent"))?
            .file;
        fs::mkdirat(parent, name.as_str(), Mode::from_raw_mode(0o700))?;
        let created = Identity::from(&fs::statat(
            parent,
            name.as_str(),
            AtFlags::SYMLINK_NOFOLLOW,
        )?);
        let dir = match open_dir(parent, OsStr::new(&name)) {
            Ok(dir) => dir,
            Err(err) => {
                if fs::statat(parent, name.as_str(), AtFlags::SYMLINK_NOFOLLOW)
                    .is_ok_and(|stat| Identity::from(&stat) == created)
                {
                    let _ = fs::unlinkat(parent, name.as_str(), AtFlags::REMOVEDIR);
                }
                return Err(err);
            }
        };
        let id = Identity::from(&fs::fstat(&dir)?);
        ensure!(id == created);
        let mut created_file = None;
        let result = (|| {
            check_dir(&dir, false, true)?;
            let mut file = File::from(fs::openat(
                &dir,
                "settings.tmp",
                OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::from_raw_mode(0o600),
            )?);
            let before = Identity::from(&fs::fstat(&file)?);
            created_file = Some(before);
            file.write_all(SETTINGS)?;
            file.sync_all()?;
            fs::renameat_with(
                &dir,
                "settings.tmp",
                &dir,
                "settings.json",
                fs::RenameFlags::NOREPLACE,
            )?;
            let settings = check_settings(&dir)?;
            ensure!(settings.id == before);
            Ok((settings, snapshot_acl(&dir)?))
        })();
        match result {
            Ok((settings, acl)) => {
                path.push(Checked { file: dir, id, acl });
                let profile = Self {
                    home: home.to_owned(),
                    name,
                    path,
                    settings,
                };
                if let Err(err) = profile.verify_inner() {
                    let _ = profile.cleanup_inner();
                    return Err(err);
                }
                Ok(profile)
            }
            Err(err) => {
                if let Some(expected) = created_file {
                    for entry in ["settings.tmp", "settings.json"] {
                        if fs::statat(&dir, entry, AtFlags::SYMLINK_NOFOLLOW)
                            .is_ok_and(|stat| Identity::from(&stat) == expected)
                        {
                            let _ = fs::unlinkat(&dir, entry, AtFlags::empty());
                        }
                    }
                }
                if fs::statat(parent, name.as_str(), AtFlags::SYMLINK_NOFOLLOW)
                    .is_ok_and(|stat| Identity::from(&stat) == id)
                {
                    let _ = fs::unlinkat(parent, name.as_str(), AtFlags::REMOVEDIR);
                }
                Err(err)
            }
        }
    }
    pub(super) fn name(&self) -> &str {
        &self.name
    }
    pub(super) fn home(&self) -> &Path {
        &self.home
    }
    pub(super) fn verify(&self) -> std::result::Result<(), ProfileError> {
        self.verify_inner().map_err(|_| ProfileError(false))
    }
    fn verify_inner(&self) -> Result<()> {
        let mut current = walk(&self.home)?;
        let parent = &current
            .last()
            .ok_or_else(|| anyhow::anyhow!("missing parent"))?
            .file;
        let dir = open_dir(parent, OsStr::new(&self.name))?;
        check_dir(&dir, false, true)?;
        let id = Identity::from(&fs::fstat(&dir)?);
        let acl = snapshot_acl(&dir)?;
        current.push(Checked { file: dir, id, acl });
        ensure!(current.len() == self.path.len());
        for (a, b) in current.iter().zip(&self.path) {
            ensure!(a.id == b.id && a.acl == b.acl && Identity::from(&fs::fstat(&b.file)?) == b.id);
            ensure!(snapshot_acl(&b.file)? == b.acl);
        }
        let dir = &current
            .last()
            .ok_or_else(|| anyhow::anyhow!("missing profile"))?
            .file;
        let settings = check_settings(dir)?;
        ensure!(settings.id == self.settings.id && settings.acl == self.settings.acl);
        ensure!(Identity::from(&fs::fstat(&self.settings.file)?) == self.settings.id);
        ensure!(snapshot_acl(&self.settings.file)? == self.settings.acl);
        Ok(())
    }
    pub(super) fn cleanup(self) -> std::result::Result<(), ProfileError> {
        self.cleanup_inner().map_err(|_| ProfileError(true))
    }
    fn cleanup_inner(&self) -> Result<()> {
        let dir = &self
            .path
            .last()
            .ok_or_else(|| anyhow::anyhow!("missing profile"))?
            .file;
        let parent_index = self
            .path
            .len()
            .checked_sub(2)
            .ok_or_else(|| anyhow::anyhow!("missing parent"))?;
        let parent = &self
            .path
            .get(parent_index)
            .ok_or_else(|| anyhow::anyhow!("missing parent"))?
            .file;
        let expected = self
            .path
            .last()
            .ok_or_else(|| anyhow::anyhow!("missing profile"))?
            .id;
        check_mount(parent, OsStr::new(&self.name))?;
        ensure!(
            Identity::from(&fs::statat(
                parent,
                self.name.as_str(),
                AtFlags::SYMLINK_NOFOLLOW
            )?) == expected
        );
        let mut remaining = 10000;
        for entry in entries(dir)? {
            ensure!(entry == "cache" || entry == "log" || entry == "settings.json");
            let recorded = (entry == "settings.json").then_some(self.settings.id);
            remove_tree(dir, &entry, expected.dev, 0, &mut remaining, recorded)?;
        }
        ensure!(
            Identity::from(&fs::statat(
                parent,
                self.name.as_str(),
                AtFlags::SYMLINK_NOFOLLOW
            )?) == expected
        );
        fs::unlinkat(parent, self.name.as_str(), AtFlags::REMOVEDIR)?;
        Ok(())
    }
}

fn open_dir(parent: &File, name: &OsStr) -> Result<File> {
    Ok(File::from(fs::openat(
        parent,
        name,
        DIR_FLAGS,
        Mode::empty(),
    )?))
}
fn check_dir(file: &File, ancestor: bool, strict: bool) -> Result<Identity> {
    let stat = fs::fstat(file)?;
    let uid = rustix::process::geteuid().as_raw();
    ensure!(FileType::from_raw_mode(stat.st_mode) == FileType::Directory);
    ensure!(owner_is_safe(stat.st_uid, uid, ancestor));
    ensure!(safe_mode::stat_is_safe(&stat, Kind::Directory { ancestor }));
    if strict {
        ensure!(stat.st_mode & 0o7777 == 0o700);
        fs::accessat(
            file,
            ".",
            fs::Access::READ_OK | fs::Access::WRITE_OK | fs::Access::EXEC_OK,
            AtFlags::EACCESS,
        )?;
    }
    check_acl(file)?;
    Ok(Identity::from(&stat))
}
fn owner_is_safe(owner: u32, uid: u32, ancestor: bool) -> bool {
    owner == uid || (ancestor && owner == 0)
}
fn walk(home: &Path) -> Result<Vec<Checked>> {
    let raw = home.as_os_str().as_bytes();
    ensure!(home.is_absolute() && !raw.split(|b| *b == b'/').any(|p| p == b"." || p == b".."));
    let parts: Vec<_> = home
        .components()
        .filter_map(|c| {
            if let std::path::Component::Normal(n) = c {
                Some(n.to_owned())
            } else {
                None
            }
        })
        .collect();
    let root = File::from(fs::open("/", DIR_FLAGS, Mode::empty())?);
    let mut result = vec![Checked {
        id: check_dir(&root, !parts.is_empty(), false)?,
        acl: snapshot_acl(&root)?,
        file: root,
    }];
    for (index, part) in parts.iter().enumerate() {
        let parent = &result
            .last()
            .ok_or_else(|| anyhow::anyhow!("missing parent"))?
            .file;
        let file = open_dir(parent, part)?;
        let id = check_dir(&file, index + 1 < parts.len(), false)?;
        let acl = snapshot_acl(&file)?;
        result.push(Checked { file, id, acl });
    }
    for part in [".gemini", "antigravity-cli"] {
        let parent = &result
            .last()
            .ok_or_else(|| anyhow::anyhow!("missing parent"))?
            .file;
        let file = open_dir(parent, OsStr::new(part))?;
        let id = check_dir(&file, false, false)?;
        let acl = snapshot_acl(&file)?;
        result.push(Checked { file, id, acl });
    }
    Ok(result)
}
fn check_settings(dir: &File) -> Result<Checked> {
    let mut file = File::from(fs::openat(
        dir,
        "settings.json",
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )?);
    let stat = fs::fstat(&file)?;
    ensure!(
        FileType::from_raw_mode(stat.st_mode) == FileType::RegularFile
            && stat.st_uid == rustix::process::geteuid().as_raw()
            && stat.st_mode & 0o7777 == 0o600
            && stat.st_nlink == 1
    );
    check_acl(&file)?;
    let mut bytes = Vec::new();
    Read::by_ref(&mut file)
        .take((SETTINGS.len() + 1) as u64)
        .read_to_end(&mut bytes)?;
    ensure!(bytes == SETTINGS);
    let acl = snapshot_acl(&file)?;
    Ok(Checked {
        file,
        id: Identity::from(&stat),
        acl,
    })
}
fn entries(dir: &File) -> Result<Vec<OsString>> {
    let dup = open_dir(dir, OsStr::new("."))?;
    let mut reader = fs::Dir::new(dup)?;
    let mut result = Vec::new();
    while let Some(entry) = reader.read() {
        let entry = entry?;
        let bytes = entry.file_name().to_bytes();
        if bytes != b"." && bytes != b".." {
            result.push(OsString::from_vec(bytes.to_vec()));
        }
        ensure!(result.len() <= 10000);
    }
    Ok(result)
}
fn remove_tree(
    parent: &File,
    name: &OsStr,
    dev: libc::dev_t,
    depth: usize,
    remaining: &mut usize,
    recorded: Option<Identity>,
) -> Result<()> {
    ensure!(depth <= 128 && *remaining > 0);
    *remaining -= 1;
    check_mount(parent, name)?;
    let stat = fs::statat(parent, name, AtFlags::SYMLINK_NOFOLLOW)?;
    let id = Identity::from(&stat);
    ensure!(id.dev == dev && recorded.is_none_or(|expected| expected == id));
    let directory = FileType::from_raw_mode(stat.st_mode) == FileType::Directory;
    if directory {
        let child = open_dir(parent, name)?;
        ensure!(Identity::from(&fs::fstat(&child)?) == id);
        for entry in entries(&child)? {
            remove_tree(&child, &entry, dev, depth + 1, remaining, None)?;
        }
    }
    let current = Identity::from(&fs::statat(parent, name, AtFlags::SYMLINK_NOFOLLOW)?);
    ensure!(
        current.dev == id.dev
            && current.ino == id.ino
            && current.uid == id.uid
            && current.gid == id.gid
            && current.mode == id.mode
    );
    fs::unlinkat(
        parent,
        name,
        if directory {
            AtFlags::REMOVEDIR
        } else {
            AtFlags::empty()
        },
    )?;
    Ok(())
}

#[cfg(target_os = "linux")]
fn check_mount(parent: &File, name: &OsStr) -> Result<()> {
    let mask = fs::StatxFlags::MNT_ID;
    let a = fs::statx(parent, "", AtFlags::EMPTY_PATH, mask)?;
    let b = fs::statx(parent, name, AtFlags::SYMLINK_NOFOLLOW, mask)?;
    ensure!(
        a.stx_mask & mask.bits() != 0
            && b.stx_mask & mask.bits() != 0
            && a.stx_mnt_id == b.stx_mnt_id
    );
    Ok(())
}
#[cfg(not(target_os = "linux"))]
fn check_mount(_: &File, _: &OsStr) -> Result<()> {
    Ok(())
}

#[cfg(test)]
#[path = "review_profile_tests.rs"]
mod tests;
