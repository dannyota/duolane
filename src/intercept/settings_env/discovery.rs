use std::collections::HashSet;
use std::ffi::OsString;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use anyhow::Result;

use super::super::classify;

const MAX_GIT_META_BYTES: u64 = 64 * 1024;
const MAX_ANCESTOR_STEPS: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SettingsInput {
    File(PathBuf),
    InlineJson(String),
}

pub(crate) fn collect_cli_settings(arguments: &[OsString], cwd: &Path) -> Vec<SettingsInput> {
    classify::settings_arguments(arguments)
        .into_iter()
        .map(|arg| classify_settings_arg(&arg, cwd))
        .collect()
}

fn classify_settings_arg(arg: &OsString, cwd: &Path) -> SettingsInput {
    if let Some(text) = arg.to_str() {
        let trimmed = text.trim();
        if trimmed.starts_with('{') {
            return SettingsInput::InlineJson(text.to_owned());
        }
        let path = resolve_relative(cwd, Path::new(text));
        if std::fs::symlink_metadata(&path).is_ok() {
            return SettingsInput::File(path);
        }
        if trimmed.starts_with('[')
            || trimmed.starts_with('"')
            || matches!(trimmed, "null" | "true" | "false")
        {
            return SettingsInput::InlineJson(text.to_owned());
        }
        return SettingsInput::File(path);
    }
    SettingsInput::File(resolve_relative(cwd, Path::new(arg)))
}

fn resolve_relative(cwd: &Path, path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        cwd.join(path)
    }
}

pub(crate) fn discover_managed_settings(managed_file: Option<&Path>) -> Result<Vec<PathBuf>> {
    let Some(managed_file) = managed_file else {
        return Ok(Vec::new());
    };
    let mut paths = vec![managed_file.to_path_buf()];
    if let Some(parent) = managed_file.parent() {
        let drop_in = parent.join("managed-settings.d");
        match std::fs::read_dir(&drop_in) {
            Ok(entries) => {
                let mut fragments = Vec::new();
                for entry in entries {
                    let entry = entry.map_err(|err| {
                        anyhow::anyhow!("cannot read {}: {err}", drop_in.display())
                    })?;
                    let name = entry.file_name();
                    if name.to_str().is_some_and(|s| s.ends_with(".json")) {
                        fragments.push(entry.path());
                    }
                }
                fragments.sort();
                paths.extend(fragments);
            }
            Err(err)
                if matches!(
                    err.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                ) => {}
            Err(err) => anyhow::bail!("cannot read {}: {err}", drop_in.display()),
        }
    }
    Ok(paths)
}

pub(crate) fn discover_project_and_local_settings(cwd: &Path, home: Option<&Path>) -> Vec<PathBuf> {
    let cwd = std::fs::canonicalize(cwd)
        .or_else(|_| std::path::absolute(cwd))
        .unwrap_or_else(|_| cwd.to_path_buf());
    let canonical_home = home.map(|h| {
        std::fs::canonicalize(h)
            .or_else(|_| std::path::absolute(h))
            .unwrap_or_else(|_| h.to_path_buf())
    });

    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut push_unique = |path: PathBuf| {
        let key = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
        if seen.insert(key) {
            out.push(path);
        }
    };

    push_unique(cwd.join(".claude/settings.json"));
    if let Some(git_root) = resolve_git_local_root(&cwd, canonical_home.as_deref()) {
        push_unique(git_root.join(".claude/settings.local.json"));
    }
    push_unique(cwd.join(".claude/settings.local.json"));
    out
}

fn owned_by_current_user(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let Ok(meta) = std::fs::metadata(path) else {
            return false;
        };
        meta.uid() == rustix::process::getuid().as_raw()
    }
    #[cfg(not(unix))]
    {
        std::fs::metadata(path).is_ok()
    }
}

fn read_small_text(path: &Path) -> Option<String> {
    let file = File::open(path).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut buf = Vec::new();
    file.take(MAX_GIT_META_BYTES + 1)
        .read_to_end(&mut buf)
        .ok()?;
    if buf.len() as u64 > MAX_GIT_META_BYTES {
        return None;
    }
    String::from_utf8(buf).ok()
}

fn is_bare_git_dir(git_dir: &Path) -> bool {
    if git_dir.file_name().and_then(|n| n.to_str()) != Some(".git") {
        return true;
    }
    let Some(text) = read_small_text(&git_dir.join("config")) else {
        return false;
    };
    let mut in_core = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with(';') {
            continue;
        }
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            let section = trimmed[1..trimmed.len() - 1].trim();
            in_core = section.eq_ignore_ascii_case("core");
            continue;
        }
        if in_core
            && let Some((key, val)) = trimmed.split_once('=')
            && key.trim().eq_ignore_ascii_case("bare")
        {
            let val = val.split(['#', ';']).next().unwrap_or("").trim();
            return val.eq_ignore_ascii_case("true")
                || val == "1"
                || val.eq_ignore_ascii_case("yes");
        }
    }
    false
}

fn resolve_git_local_root(cwd: &Path, home: Option<&Path>) -> Option<PathBuf> {
    let mut current = Some(cwd);
    let mut steps = 0;
    while let Some(dir) = current {
        if steps >= MAX_ANCESTOR_STEPS {
            return None;
        }
        steps += 1;
        let dot_git = dir.join(".git");
        let Ok(meta) = std::fs::symlink_metadata(&dot_git) else {
            current = dir.parent();
            continue;
        };
        let repo_root = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
        if !owned_by_current_user(&repo_root) || !owned_by_current_user(&dot_git) {
            return None;
        }
        let candidate = if meta.is_dir() {
            repo_root
        } else if meta.is_file() {
            resolve_gitfile_root(&repo_root, &dot_git, home)
        } else {
            return None;
        };
        if home.is_some_and(|h| h == candidate) {
            return None;
        }
        if !owned_by_current_user(&candidate) {
            return None;
        }
        return Some(candidate);
    }
    None
}

fn resolve_gitfile_root(repo_root: &Path, dot_git: &Path, home: Option<&Path>) -> PathBuf {
    let Some(content) = read_small_text(dot_git) else {
        return repo_root.to_path_buf();
    };
    let Some(first_line) = content.lines().next() else {
        return repo_root.to_path_buf();
    };
    let Some(rest) = first_line.trim().strip_prefix("gitdir:") else {
        return repo_root.to_path_buf();
    };
    let gitdir_raw = Path::new(rest.trim());
    let gitdir = if gitdir_raw.is_absolute() {
        gitdir_raw.to_path_buf()
    } else {
        repo_root.join(gitdir_raw)
    };
    let Ok(gitdir) = std::fs::canonicalize(&gitdir) else {
        return repo_root.to_path_buf();
    };
    let commondir_path = gitdir.join("commondir");
    let Some(commondir_text) = read_small_text(&commondir_path) else {
        return repo_root.to_path_buf();
    };
    let common_raw = Path::new(commondir_text.trim());
    let common_dir = if common_raw.is_absolute() {
        common_raw.to_path_buf()
    } else {
        gitdir.join(common_raw)
    };
    let Ok(common_dir) = std::fs::canonicalize(&common_dir) else {
        return repo_root.to_path_buf();
    };
    if is_bare_git_dir(&common_dir) {
        return repo_root.to_path_buf();
    }
    let Some(main_root) = common_dir.parent().map(Path::to_path_buf) else {
        return repo_root.to_path_buf();
    };
    if !owned_by_current_user(&common_dir)
        || !owned_by_current_user(&main_root)
        || home.is_some_and(|h| h == main_root)
    {
        return repo_root.to_path_buf();
    }
    main_root
}
