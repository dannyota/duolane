use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use rustix::fs::{self, AtFlags, FileType, Mode, OFlags};
use rustix::io::Errno;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::paths::{
    COPIED_FILES, ExpectKind, FileId, OpenedSource, check_profile_root, check_reg_fd,
    check_single_name, file_id, rename_noreplace, resolve_source,
};
use crate::claude_accounts::store;
use crate::intercept::strict_json::{
    JsonSlot, StrictObjectDoc, canonical_json_sha256, is_sha256_hex, parse_value_object,
    sha256_hex, validate_no_duplicate_keys,
};

pub(crate) const MAX_SETTINGS_BYTES: u64 = 1_048_576;
pub(crate) const MAX_COPY_BYTES: u64 = 1_048_576;
pub(crate) const MAX_CLAUDE_JSON_BYTES: u64 = 8_388_608;
pub(crate) const MAX_METADATA_BYTES: u64 = 65_536;

pub(crate) const META_DIR: &str = ".duolane-config";
pub(crate) const BACKUPS_DIR: &str = "backups";
const METADATA_FILE: &str = "copies.json";
const CLAUDE_JSON: &str = ".claude.json";
const MCP_SERVERS_KEY: &str = "mcpServers";
const METADATA_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct CopyMetadata {
    version: u32,
    #[serde(default)]
    pub(super) files: BTreeMap<String, CopyRecord>,
    #[serde(
        default,
        rename = "mcpServersSha256",
        skip_serializing_if = "Option::is_none"
    )]
    pub(super) mcp_servers_sha256: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct CopyRecord {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) sha256: Option<String>,
    pub(super) executable: bool,
}

impl Default for CopyMetadata {
    fn default() -> Self {
        Self {
            version: METADATA_VERSION,
            files: BTreeMap::new(),
            mcp_servers_sha256: None,
        }
    }
}

pub(super) struct DesiredCopy {
    pub(super) name: &'static str,
    pub(super) bytes: Vec<u8>,
    pub(super) sha256: String,
    pub(super) executable: bool,
    pub(super) source_path: PathBuf,
    pub(super) source_id: FileId,
}

pub(super) struct ExistingFile {
    pub(super) bytes: Vec<u8>,
    pub(super) executable: bool,
    pub(super) id: FileId,
}

pub(super) fn limit_for_copy(name: &str) -> u64 {
    if name == "settings.json" {
        MAX_SETTINGS_BYTES
    } else {
        MAX_COPY_BYTES
    }
}

pub(super) fn load_metadata(profile_dir: &File) -> Result<(CopyMetadata, bool)> {
    check_profile_root(profile_dir)?;
    let Some(meta_dir) = store::checked_private_child(profile_dir, META_DIR, false)? else {
        return Ok((CopyMetadata::default(), false));
    };
    let Some(bytes) = store::private_read(&meta_dir, METADATA_FILE, MAX_METADATA_BYTES)? else {
        return Ok((CopyMetadata::default(), false));
    };
    validate_no_duplicate_keys(&bytes, METADATA_FILE)?;
    let meta: CopyMetadata = serde_json::from_slice(&bytes)
        .map_err(|_| anyhow::anyhow!("{METADATA_FILE} is malformed or has invalid fields"))?;
    ensure!(
        meta.version == METADATA_VERSION,
        "unsupported {METADATA_FILE} version"
    );
    for (name, record) in &meta.files {
        ensure!(
            COPIED_FILES.contains(&name.as_str()),
            "unknown file entry in {METADATA_FILE}"
        );
        if let Some(sha) = &record.sha256 {
            ensure!(is_sha256_hex(sha), "invalid hash in {METADATA_FILE}");
        }
    }
    if let Some(sha) = &meta.mcp_servers_sha256 {
        ensure!(is_sha256_hex(sha), "invalid MCP hash in {METADATA_FILE}");
    }
    Ok((meta, true))
}

pub(super) fn save_metadata(profile_dir: &File, metadata: &CopyMetadata) -> Result<()> {
    check_profile_root(profile_dir)?;
    let mut bytes = serde_json::to_vec_pretty(metadata)?;
    bytes.push(b'\n');
    ensure!(
        bytes.len() as u64 <= MAX_METADATA_BYTES,
        "{METADATA_FILE} exceeds size limit"
    );
    let meta_dir = store::checked_private_child(profile_dir, META_DIR, true)?
        .context("metadata directory unavailable")?;
    store::private_replace(&meta_dir, METADATA_FILE, &bytes)
}

pub(super) fn read_bounded(file: File, limit: u64, label: &str) -> Result<Vec<u8>> {
    let mut data = Vec::new();
    file.take(limit.checked_add(1).context("invalid size limit")?)
        .read_to_end(&mut data)?;
    ensure!(data.len() as u64 <= limit, "{label} exceeds size limit");
    Ok(data)
}

pub(super) fn read_profile_file(
    profile_dir: &File,
    name: &str,
    limit: u64,
) -> Result<Option<ExistingFile>> {
    check_single_name(OsStr::new(name))?;
    check_profile_root(profile_dir)?;
    let file = match fs::openat(
        profile_dir,
        name,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC | OFlags::NOCTTY,
        Mode::empty(),
    ) {
        Ok(fd) => File::from(fd),
        Err(Errno::NOENT) => return Ok(None),
        Err(err) => return Err(err.into()),
    };
    let stat = check_reg_fd(&file)?;
    let executable = (stat.st_mode & 0o100) != 0;
    let id = file_id(&stat);
    let bytes = read_bounded(file, limit, name)?;
    Ok(Some(ExistingFile {
        bytes,
        executable,
        id,
    }))
}

pub(super) fn inspect_profile_file_meta(profile_dir: &File, name: &str) -> Result<Option<FileId>> {
    check_single_name(OsStr::new(name))?;
    check_profile_root(profile_dir)?;
    let file = match fs::openat(
        profile_dir,
        name,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC | OFlags::NOCTTY,
        Mode::empty(),
    ) {
        Ok(fd) => File::from(fd),
        Err(Errno::NOENT) => return Ok(None),
        Err(err) => return Err(err.into()),
    };
    let stat = check_reg_fd(&file)?;
    Ok(Some(file_id(&stat)))
}

pub(crate) fn open_backups_dir(profile_dir: &File) -> Result<File> {
    check_profile_root(profile_dir)?;
    let meta_dir = store::checked_private_child(profile_dir, META_DIR, true)?
        .context("metadata directory unavailable")?;
    fs::fsync(profile_dir)?;
    let backups = store::checked_private_child(&meta_dir, BACKUPS_DIR, true)?
        .context("backups directory unavailable")?;
    fs::fsync(&meta_dir)?;
    Ok(backups)
}

pub(super) fn save_backup_bytes(
    profile_dir: &File,
    prefix: &str,
    suffix: &str,
    bytes: &[u8],
    executable: bool,
) -> Result<PathBuf> {
    let backups = open_backups_dir(profile_dir)?;
    let backup_name = if suffix.is_empty() {
        format!("{prefix}.{}", uuid::Uuid::new_v4())
    } else {
        format!("{prefix}.{}.{suffix}", uuid::Uuid::new_v4())
    };
    check_single_name(OsStr::new(&backup_name))?;
    let temp = format!(".duolane-{}", uuid::Uuid::new_v4());
    let mode = if executable {
        Mode::RWXU
    } else {
        Mode::RUSR | Mode::WUSR
    };
    let mut file = File::from(fs::openat(
        &backups,
        temp.as_str(),
        OFlags::WRONLY
            | OFlags::CREATE
            | OFlags::EXCL
            | OFlags::NOFOLLOW
            | OFlags::NONBLOCK
            | OFlags::CLOEXEC,
        Mode::RUSR | Mode::WUSR,
    )?);
    let mut published = false;
    let result = (|| -> Result<()> {
        fs::fchmod(&file, mode)?;
        let stat = check_reg_fd(&file)?;
        ensure!(
            stat.st_mode & 0o7777 == if executable { 0o700 } else { 0o600 },
            "unsafe backup file permissions"
        );
        file.write_all(bytes)?;
        file.sync_all()?;
        rename_noreplace(
            &backups,
            OsStr::new(&temp),
            &backups,
            OsStr::new(&backup_name),
        )?;
        published = true;
        fs::fsync(&backups)?;
        Ok(())
    })();
    if !published {
        let _ = fs::unlinkat(&backups, temp.as_str(), AtFlags::empty());
    }
    result?;
    Ok(Path::new(META_DIR).join(BACKUPS_DIR).join(backup_name))
}

pub(super) fn publish_profile_file(
    profile_dir: &File,
    name: &str,
    bytes: &[u8],
    executable: bool,
) -> Result<()> {
    check_single_name(OsStr::new(name))?;
    check_profile_root(profile_dir)?;
    inspect_profile_file_meta(profile_dir, name)?;
    let temp = format!(".duolane-{}", uuid::Uuid::new_v4());
    let mode = if executable {
        Mode::RWXU
    } else {
        Mode::RUSR | Mode::WUSR
    };
    let mut file = File::from(fs::openat(
        profile_dir,
        temp.as_str(),
        OFlags::WRONLY
            | OFlags::CREATE
            | OFlags::EXCL
            | OFlags::NOFOLLOW
            | OFlags::NONBLOCK
            | OFlags::CLOEXEC,
        Mode::RUSR | Mode::WUSR,
    )?);
    let mut renamed = false;
    let result = (|| -> Result<()> {
        fs::fchmod(&file, mode)?;
        let stat = check_reg_fd(&file)?;
        ensure!(
            stat.st_mode & 0o7777 == if executable { 0o700 } else { 0o600 },
            "unsafe copied file permissions"
        );
        file.write_all(bytes)?;
        file.sync_all()?;
        inspect_profile_file_meta(profile_dir, name)?;
        fs::renameat(profile_dir, temp.as_str(), profile_dir, name)?;
        renamed = true;
        fs::fsync(profile_dir)?;
        Ok(())
    })();
    if !renamed {
        let _ = fs::unlinkat(profile_dir, temp.as_str(), AtFlags::empty());
    }
    result
}

pub(super) fn read_desired_copies(
    logical_claude: &Path,
    mut transform_settings: impl FnMut(&[u8], &Path) -> Result<Vec<u8>>,
) -> Result<BTreeMap<&'static str, DesiredCopy>> {
    let claude_present = resolve_source(logical_claude, ExpectKind::Directory)?.is_some();
    let mut desired = BTreeMap::new();
    if !claude_present {
        return Ok(desired);
    }
    for name in COPIED_FILES {
        let source_path = logical_claude.join(name);
        let Some(opened) = resolve_source(&source_path, ExpectKind::RegularFile)? else {
            continue;
        };
        let OpenedSource::RegularFile(file, source_id, executable) = opened else {
            bail!("expected regular source file for {name}");
        };
        let limit = limit_for_copy(name);
        let raw = read_bounded(file, limit, name)?;
        let rechecked = resolve_source(&source_path, ExpectKind::RegularFile)?
            .with_context(|| format!("source {name} disappeared during read"))?;
        ensure!(
            rechecked.id() == source_id,
            "source {name} changed during preparation"
        );
        let bytes = if name == "settings.json" {
            let transformed = transform_settings(&raw, &source_path)?;
            ensure!(
                transformed.len() as u64 <= MAX_SETTINGS_BYTES,
                "settings.json exceeds size limit"
            );
            transformed
        } else if name == "keybindings.json" {
            let _ = StrictObjectDoc::parse(&raw, &source_path.display().to_string())?;
            raw
        } else {
            raw
        };
        let sha256 = sha256_hex(&bytes);
        desired.insert(
            name,
            DesiredCopy {
                name,
                bytes,
                sha256,
                executable,
                source_path,
                source_id,
            },
        );
    }
    Ok(desired)
}

pub(super) fn publish_single_copy(
    profile_dir: &File,
    item: &DesiredCopy,
    metadata: &mut CopyMetadata,
    warn: &mut dyn FnMut(&str),
) -> Result<()> {
    let limit = limit_for_copy(item.name);
    let existing = read_profile_file(profile_dir, item.name, limit)?;
    let record = metadata.files.get(item.name).cloned();
    match existing {
        None => {
            metadata.files.insert(
                item.name.to_owned(),
                CopyRecord {
                    sha256: None,
                    executable: item.executable,
                },
            );
            save_metadata(profile_dir, metadata)?;
            recheck_copy_source(item)?;
            publish_profile_file(profile_dir, item.name, &item.bytes, item.executable)?;
            metadata.files.insert(
                item.name.to_owned(),
                CopyRecord {
                    sha256: Some(item.sha256.clone()),
                    executable: item.executable,
                },
            );
            save_metadata(profile_dir, metadata)?;
        }
        Some(current) => {
            let cur_sha = sha256_hex(&current.bytes);
            if cur_sha == item.sha256 && current.executable == item.executable {
                let needs_meta_update = record.as_ref().is_none_or(|rec| {
                    rec.sha256.as_deref() != Some(item.sha256.as_str())
                        || rec.executable != item.executable
                });
                if needs_meta_update {
                    metadata.files.insert(
                        item.name.to_owned(),
                        CopyRecord {
                            sha256: Some(item.sha256.clone()),
                            executable: item.executable,
                        },
                    );
                    save_metadata(profile_dir, metadata)?;
                }
                return Ok(());
            }
            let changed = record.as_ref().is_none_or(|rec| {
                rec.sha256.as_deref() != Some(cur_sha.as_str())
                    || rec.executable != current.executable
            });
            if changed {
                let backup = save_backup_bytes(
                    profile_dir,
                    item.name,
                    "",
                    &current.bytes,
                    current.executable,
                )?;
                warn(&format!(
                    "warning: profile copy {} changed since last launch; backed up to {} before refreshing",
                    item.name,
                    backup.display()
                ));
            }
            recheck_copy_source(item)?;
            publish_profile_file(profile_dir, item.name, &item.bytes, item.executable)?;
            metadata.files.insert(
                item.name.to_owned(),
                CopyRecord {
                    sha256: Some(item.sha256.clone()),
                    executable: item.executable,
                },
            );
            save_metadata(profile_dir, metadata)?;
        }
    }
    Ok(())
}

fn recheck_copy_source(item: &DesiredCopy) -> Result<()> {
    let rechecked = resolve_source(&item.source_path, ExpectKind::RegularFile)?
        .with_context(|| format!("source {} disappeared during preparation", item.name))?;
    ensure!(
        rechecked.id() == item.source_id,
        "source {} changed during preparation",
        item.name
    );
    Ok(())
}

pub(super) fn remove_stale_managed_copy(
    profile_dir: &File,
    name: &str,
    metadata: &mut CopyMetadata,
    warn: &mut dyn FnMut(&str),
) -> Result<()> {
    let Some(record) = metadata.files.get(name).cloned() else {
        return Ok(());
    };
    let limit = limit_for_copy(name);
    if let Some(current) = read_profile_file(profile_dir, name, limit)? {
        let cur_sha = sha256_hex(&current.bytes);
        let changed = record.sha256.as_deref() != Some(cur_sha.as_str())
            || record.executable != current.executable;
        if changed {
            let backup =
                save_backup_bytes(profile_dir, name, "", &current.bytes, current.executable)?;
            warn(&format!(
                "warning: profile copy {} changed since last launch; backed up to {} before removing",
                name,
                backup.display()
            ));
        }
        let stat = fs::statat(profile_dir, name, AtFlags::SYMLINK_NOFOLLOW)?;
        ensure!(
            FileType::from_raw_mode(stat.st_mode) == FileType::RegularFile
                && file_id(&stat) == current.id,
            "profile copy {name} changed before removal"
        );
        fs::unlinkat(profile_dir, name, AtFlags::empty())?;
        fs::fsync(profile_dir)?;
    }
    metadata.files.remove(name);
    save_metadata(profile_dir, metadata)?;
    Ok(())
}

pub(super) struct DesiredMcp {
    pub(super) map: Map<String, Value>,
    pub(super) sha256: String,
    source_path: PathBuf,
    source_id: Option<FileId>,
}

pub(super) fn read_desired_mcp(canonical_home: &Path) -> Result<DesiredMcp> {
    let source_path = canonical_home.join(CLAUDE_JSON);
    let (map, source_id) = match resolve_source(&source_path, ExpectKind::RegularFile)? {
        None => (Map::new(), None),
        Some(OpenedSource::RegularFile(file, id, _)) => {
            let bytes = read_bounded(file, MAX_CLAUDE_JSON_BYTES, CLAUDE_JSON)?;
            let doc = StrictObjectDoc::parse(&bytes, CLAUDE_JSON)?;
            let rechecked = resolve_source(&source_path, ExpectKind::RegularFile)?
                .context("source .claude.json disappeared during read")?;
            ensure!(
                rechecked.id() == id,
                "source .claude.json changed during preparation"
            );
            let map = match doc.get_raw(MCP_SERVERS_KEY) {
                None => Map::new(),
                Some(raw) => parse_value_object(raw, "mcpServers in .claude.json")?,
            };
            (map, Some(id))
        }
        Some(OpenedSource::Directory(_, _)) => {
            bail!("expected regular source file for {CLAUDE_JSON}")
        }
    };
    let sha256 = canonical_json_sha256(&Value::Object(map.clone()))?;
    Ok(DesiredMcp {
        map,
        sha256,
        source_path,
        source_id,
    })
}

fn parse_profile_mcp(bytes: &[u8]) -> Result<(StrictObjectDoc, Map<String, Value>)> {
    let doc = StrictObjectDoc::parse(bytes, "profile .claude.json")?;
    let map = match doc.get_raw(MCP_SERVERS_KEY) {
        None => Map::new(),
        Some(raw) => parse_value_object(raw, "mcpServers in profile .claude.json")?,
    };
    Ok((doc, map))
}

pub(super) fn check_profile_claude_json(profile_dir: &File) -> Result<()> {
    if let Some(existing) = read_profile_file(profile_dir, CLAUDE_JSON, MAX_CLAUDE_JSON_BYTES)? {
        let _ = parse_profile_mcp(&existing.bytes)?;
    }
    Ok(())
}

pub(super) fn sync_mcp_servers(
    profile_dir: &File,
    desired: &DesiredMcp,
    metadata: &mut CopyMetadata,
    metadata_exists: bool,
    warn: &mut dyn FnMut(&str),
) -> Result<()> {
    let first = read_profile_file(profile_dir, CLAUDE_JSON, MAX_CLAUDE_JSON_BYTES)?;
    let (profile_exists, current_map) = match &first {
        None => (false, Map::new()),
        Some(existing) => (true, parse_profile_mcp(&existing.bytes)?.1),
    };
    let current_hash = canonical_json_sha256(&Value::Object(current_map.clone()))?;

    if current_hash == desired.sha256 {
        let should_record = metadata_exists || profile_exists || !desired.map.is_empty();
        if should_record && metadata.mcp_servers_sha256.as_deref() != Some(desired.sha256.as_str())
        {
            metadata.mcp_servers_sha256 = Some(desired.sha256.clone());
            save_metadata(profile_dir, metadata)?;
        }
        return Ok(());
    }

    let needs_backup = match metadata.mcp_servers_sha256.as_deref() {
        Some(recorded) => current_hash != recorded,
        None => !current_map.is_empty(),
    };
    let mut backed_up_hash: Option<String> = None;
    if needs_backup {
        let mut backup_bytes = serde_json::to_vec_pretty(&Value::Object(current_map))?;
        backup_bytes.push(b'\n');
        let backup = save_backup_bytes(profile_dir, MCP_SERVERS_KEY, "json", &backup_bytes, false)?;
        warn(&format!(
            "warning: profile {MCP_SERVERS_KEY} in {CLAUDE_JSON} changed since last launch; backed up to {} before refreshing",
            backup.display()
        ));
        backed_up_hash = Some(current_hash);
    }

    if let Some(expected_id) = desired.source_id {
        let rechecked = resolve_source(&desired.source_path, ExpectKind::RegularFile)?
            .context("source .claude.json disappeared during preparation")?;
        ensure!(
            rechecked.id() == expected_id,
            "source .claude.json changed during preparation"
        );
    }

    let latest = read_profile_file(profile_dir, CLAUDE_JSON, MAX_CLAUDE_JSON_BYTES)?;
    let (mut doc, latest_map) = match latest {
        None => (StrictObjectDoc::empty(), Map::new()),
        Some(existing) => parse_profile_mcp(&existing.bytes)?,
    };
    let latest_hash = canonical_json_sha256(&Value::Object(latest_map.clone()))?;
    if latest_hash == desired.sha256 {
        if metadata.mcp_servers_sha256.as_deref() != Some(desired.sha256.as_str()) {
            metadata.mcp_servers_sha256 = Some(desired.sha256.clone());
            save_metadata(profile_dir, metadata)?;
        }
        return Ok(());
    }
    let latest_needs_backup = backed_up_hash.as_deref() != Some(latest_hash.as_str())
        && match metadata.mcp_servers_sha256.as_deref() {
            Some(recorded) => latest_hash != recorded,
            None => !latest_map.is_empty(),
        };
    if latest_needs_backup {
        let mut backup_bytes = serde_json::to_vec_pretty(&Value::Object(latest_map))?;
        backup_bytes.push(b'\n');
        let backup = save_backup_bytes(profile_dir, MCP_SERVERS_KEY, "json", &backup_bytes, false)?;
        warn(&format!(
            "warning: profile {MCP_SERVERS_KEY} in {CLAUDE_JSON} changed since last launch; backed up to {} before refreshing",
            backup.display()
        ));
    }

    doc.set_slot(
        MCP_SERVERS_KEY,
        JsonSlot::Value(Value::Object(desired.map.clone())),
    );
    let out = doc.to_bytes_bounded(
        MAX_CLAUDE_JSON_BYTES,
        &format!("profile {CLAUDE_JSON} output"),
    )?;
    publish_profile_file(profile_dir, CLAUDE_JSON, &out, false)?;
    metadata.mcp_servers_sha256 = Some(desired.sha256.clone());
    save_metadata(profile_dir, metadata)?;
    Ok(())
}

#[cfg(test)]
fn validate_settings_json_only(bytes: &[u8], path: &Path) -> Result<Vec<u8>> {
    let label = path.display().to_string();
    let doc = StrictObjectDoc::parse(bytes, &label)?;
    if let Some(env_raw) = doc.get_raw("env") {
        let _ =
            crate::intercept::strict_json::parse_object_raw(env_raw, &format!("env in {label}"))?;
    }
    Ok(bytes.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::claude_accounts::shared_config::paths::resolve_checked_home;
    use std::os::unix::fs::{PermissionsExt, symlink};

    fn make_profile(root: &Path) -> (PathBuf, File) {
        let profile = root.join("profile");
        std::fs::create_dir(&profile).unwrap();
        std::fs::set_permissions(&profile, std::fs::Permissions::from_mode(0o700)).unwrap();
        let fd = File::open(&profile).unwrap();
        (profile, fd)
    }

    fn sync_all_copies(profile_dir: &File, home: &Path, warn: &mut dyn FnMut(&str)) -> Result<()> {
        let canonical_home = resolve_checked_home(home)?;
        let logical_claude = canonical_home.join(".claude");
        let (mut meta, meta_exists) = load_metadata(profile_dir)?;
        let desired = read_desired_copies(&logical_claude, validate_settings_json_only)?;
        for name in COPIED_FILES {
            match desired.get(name) {
                Some(item) => publish_single_copy(profile_dir, item, &mut meta, warn)?,
                None => remove_stale_managed_copy(profile_dir, name, &mut meta, warn)?,
            }
        }
        let mcp = read_desired_mcp(&canonical_home)?;
        sync_mcp_servers(profile_dir, &mcp, &mut meta, meta_exists, warn)?;
        Ok(())
    }

    #[test]
    fn launch_copies_track_hashes_keep_exec_bit_warn_backup_and_remove_stale() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let home = root.join("home");
        let claude = home.join(".claude");
        std::fs::create_dir_all(&claude).unwrap();
        std::fs::write(claude.join("settings.json"), b"{\"model\":\"opus\"}\n").unwrap();
        std::fs::set_permissions(
            claude.join("settings.json"),
            std::fs::Permissions::from_mode(0o644),
        )
        .unwrap();
        std::fs::write(claude.join("CLAUDE.md"), b"# Rules\n").unwrap();
        std::fs::write(claude.join("keybindings.json"), b"{\"bindings\":[]}\n").unwrap();
        std::fs::write(claude.join("statusline.sh"), b"#!/bin/sh\necho hi\n").unwrap();
        std::fs::set_permissions(
            claude.join("statusline.sh"),
            std::fs::Permissions::from_mode(0o755),
        )
        .unwrap();

        let (profile, profile_fd) = make_profile(&root);
        let mut warnings = Vec::new();
        sync_all_copies(&profile_fd, &home, &mut |w| warnings.push(w.to_owned())).unwrap();
        assert!(warnings.is_empty());
        assert_eq!(
            std::fs::read(profile.join("settings.json")).unwrap(),
            b"{\"model\":\"opus\"}\n"
        );
        assert_eq!(
            std::fs::metadata(profile.join("settings.json"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
        assert_eq!(
            std::fs::metadata(profile.join("statusline.sh"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700
        );
        assert_eq!(
            std::fs::metadata(profile.join(".duolane-config"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700
        );
        assert_eq!(
            std::fs::metadata(profile.join(".duolane-config/copies.json"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );

        std::fs::write(profile.join("statusline.sh"), b"#!/bin/sh\necho edited\n").unwrap();
        std::fs::set_permissions(
            profile.join("statusline.sh"),
            std::fs::Permissions::from_mode(0o700),
        )
        .unwrap();
        sync_all_copies(&profile_fd, &home, &mut |w| warnings.push(w.to_owned())).unwrap();
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("statusline.sh"));
        assert!(!warnings[0].contains("echo edited"));
        assert_eq!(
            std::fs::read(profile.join("statusline.sh")).unwrap(),
            b"#!/bin/sh\necho hi\n"
        );
        let backups: Vec<_> = std::fs::read_dir(profile.join(".duolane-config/backups"))
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect();
        assert_eq!(backups.len(), 1);
        assert_eq!(
            std::fs::read(&backups[0]).unwrap(),
            b"#!/bin/sh\necho edited\n"
        );
        assert_eq!(
            std::fs::metadata(&backups[0]).unwrap().permissions().mode() & 0o777,
            0o700
        );

        warnings.clear();
        std::fs::write(profile.join("CLAUDE.md"), b"# Local tweak\n").unwrap();
        std::fs::remove_file(claude.join("CLAUDE.md")).unwrap();
        sync_all_copies(&profile_fd, &home, &mut |w| warnings.push(w.to_owned())).unwrap();
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("CLAUDE.md"));
        assert!(!profile.join("CLAUDE.md").exists());

        warnings.clear();
        std::fs::remove_file(claude.join("keybindings.json")).unwrap();
        sync_all_copies(&profile_fd, &home, &mut |w| warnings.push(w.to_owned())).unwrap();
        assert!(warnings.is_empty());
        assert!(!profile.join("keybindings.json").exists());
    }

    #[test]
    fn mcp_servers_copy_preserves_other_keys_accepts_missing_and_backs_up_only_map() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let home = root.join("home");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(
            home.join(".claude.json"),
            r#"{"oauthAccount":{"marker":"default-only"},"mcpServers":{"srv":{"command":"tool"}}}"#,
        )
        .unwrap();

        let (profile, profile_fd) = make_profile(&root);
        let mut warnings = Vec::new();
        sync_all_copies(&profile_fd, &home, &mut |w| warnings.push(w.to_owned())).unwrap();
        assert!(warnings.is_empty());
        let written: Value =
            serde_json::from_slice(&std::fs::read(profile.join(".claude.json")).unwrap()).unwrap();
        assert_eq!(written["mcpServers"]["srv"]["command"], "tool");
        assert!(written.get("oauthAccount").is_none());

        std::fs::write(
            profile.join(".claude.json"),
            r#"{"oauthAccount":{"marker":"profile-private"},"projects":{"/p":{"trusted":true}},"unknownField":42,"mcpServers":{"local":{"command":"local-bin"}}}"#,
        )
        .unwrap();
        std::fs::set_permissions(
            profile.join(".claude.json"),
            std::fs::Permissions::from_mode(0o644),
        )
        .unwrap();
        std::fs::remove_file(profile.join(".duolane-config/copies.json")).unwrap();

        sync_all_copies(&profile_fd, &home, &mut |w| warnings.push(w.to_owned())).unwrap();
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("mcpServers"));
        assert!(!warnings[0].contains("profile-private"));
        assert!(!warnings[0].contains("local-bin"));

        let merged: Value =
            serde_json::from_slice(&std::fs::read(profile.join(".claude.json")).unwrap()).unwrap();
        assert_eq!(merged["oauthAccount"]["marker"], "profile-private");
        assert_eq!(merged["projects"]["/p"]["trusted"], true);
        assert_eq!(merged["unknownField"], 42);
        assert_eq!(merged["mcpServers"]["srv"]["command"], "tool");
        assert!(merged["mcpServers"].get("local").is_none());

        let backups: Vec<_> = std::fs::read_dir(profile.join(".duolane-config/backups"))
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect();
        assert_eq!(backups.len(), 1);
        let backed_up: Value =
            serde_json::from_slice(&std::fs::read(&backups[0]).unwrap()).unwrap();
        assert_eq!(backed_up["local"]["command"], "local-bin");
        assert!(backed_up.get("oauthAccount").is_none());

        warnings.clear();
        std::fs::remove_file(profile.join(".duolane-config/copies.json")).unwrap();
        sync_all_copies(&profile_fd, &home, &mut |w| warnings.push(w.to_owned())).unwrap();
        assert!(warnings.is_empty());
    }

    #[test]
    fn copies_enforce_limits_reject_bad_json_duplicate_keys_and_refuse_on_backup_failure() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let home = root.join("home");
        let claude = home.join(".claude");
        std::fs::create_dir_all(&claude).unwrap();
        let (profile, profile_fd) = make_profile(&root);

        std::fs::write(claude.join("CLAUDE.md"), vec![b'a'; 1_048_577]).unwrap();
        assert!(sync_all_copies(&profile_fd, &home, &mut |_| {}).is_err());
        std::fs::remove_file(claude.join("CLAUDE.md")).unwrap();

        std::fs::write(claude.join("settings.json"), b"{\"a\":1,\"a\":2}").unwrap();
        let err = sync_all_copies(&profile_fd, &home, &mut |_| {}).unwrap_err();
        assert!(err.to_string().contains("duplicate"));
        std::fs::remove_file(claude.join("settings.json")).unwrap();

        std::fs::write(home.join(".claude.json"), b"{\"mcpServers\":[]}").unwrap();
        assert!(sync_all_copies(&profile_fd, &home, &mut |_| {}).is_err());

        std::fs::write(
            home.join(".claude.json"),
            b"{\"mcpServers\":{\"a\":{\"x\":1,\"x\":2}}}",
        )
        .unwrap();
        assert!(sync_all_copies(&profile_fd, &home, &mut |_| {}).is_err());

        std::fs::write(home.join(".claude.json"), vec![b' '; 8_388_609]).unwrap();
        assert!(sync_all_copies(&profile_fd, &home, &mut |_| {}).is_err());
        std::fs::remove_file(home.join(".claude.json")).unwrap();

        std::fs::write(claude.join("CLAUDE.md"), b"v1").unwrap();
        sync_all_copies(&profile_fd, &home, &mut |_| {}).unwrap();
        std::fs::write(profile.join("CLAUDE.md"), b"edited").unwrap();
        std::fs::create_dir_all(profile.join(".duolane-config/backups")).unwrap();
        std::fs::set_permissions(
            profile.join(".duolane-config/backups"),
            std::fs::Permissions::from_mode(0o755),
        )
        .unwrap();
        assert!(sync_all_copies(&profile_fd, &home, &mut |_| {}).is_err());
        assert_eq!(std::fs::read(profile.join("CLAUDE.md")).unwrap(), b"edited");

        std::fs::set_permissions(
            profile.join(".duolane-config/backups"),
            std::fs::Permissions::from_mode(0o700),
        )
        .unwrap();
        std::fs::remove_file(profile.join("CLAUDE.md")).unwrap();
        symlink(root.join("outside"), profile.join("CLAUDE.md")).unwrap();
        assert!(sync_all_copies(&profile_fd, &home, &mut |_| {}).is_err());
    }
}
