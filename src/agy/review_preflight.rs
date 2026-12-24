use super::session::spawn_resolver_job;
use crate::intercept::strict_json::validate_no_duplicate_keys;
use anyhow::{Result, anyhow};
use rustix::{
    fs::{self, AtFlags, FileType, Mode, OFlags},
    io::Errno,
};
use serde_json::{Map, Value};
use std::{
    ffi::OsString,
    fs::File,
    io::Read,
    path::{Component, Path, PathBuf},
    sync::Arc,
    time::Duration,
};

#[path = "review_preflight_walk.rs"]
mod walk;

const LIMIT: u64 = 64 * 1024;
const TIMEOUT: Duration = Duration::from_secs(5);
const FOLDERS: [&str; 4] = [".agents", ".agent", "_agents", "_agent"];
const ENTRIES: [&str; 8] = [
    "hooks.json",
    "mcp_config.json",
    "plugins",
    "plugins.json",
    "agents",
    "agents.json",
    "workflows",
    "workflows.json",
];
const WORKSPACE_PATH: &str = "the workspace path";
const CHECK_TIMEOUT: &str = "the workspace check timeout";
const ABOVE: &str = "above the workspace";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Step {
    Open(usize),
    Check(usize),
}

pub(super) type Gate = dyn Fn(Step) -> bool + Send + Sync;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Failure {
    Blocked {
        folder: &'static str,
        entry: Option<&'static str>,
        levels: usize,
    },
    WorkspacePath,
    Timeout,
    Unavailable,
}

impl Failure {
    pub(super) fn message(self) -> String {
        match self {
            Self::Blocked {
                folder,
                entry,
                levels,
            } => {
                let mut text = format!("review blocked by {folder}");
                if let Some(entry) = entry {
                    text = format!("{text}/{entry}");
                }
                match levels {
                    0 => text,
                    1 => format!("{text} 1 level {ABOVE}"),
                    levels => format!("{text} {levels} levels {ABOVE}"),
                }
            }
            Self::WorkspacePath => format!("review blocked by {WORKSPACE_PATH}"),
            Self::Timeout => format!("review blocked by {CHECK_TIMEOUT}"),
            Self::Unavailable => "review policy unavailable".to_owned(),
        }
    }
}

pub(super) fn is_fixed_error(text: &str) -> bool {
    let Some(rest) = text.strip_prefix("review blocked by ") else {
        return false;
    };
    if matches!(rest, WORKSPACE_PATH | CHECK_TIMEOUT) {
        return true;
    }
    let mut parts = rest.split(' ');
    let Some(target) = parts.next() else {
        return false;
    };
    let target_known = [".gemini", ".gemini/config.json"].contains(&target)
        || FOLDERS.iter().any(|folder| {
            target == *folder
                || target
                    .strip_prefix(folder)
                    .and_then(|entry| entry.strip_prefix('/'))
                    .is_some_and(|entry| ENTRIES.contains(&entry))
        });
    if !target_known {
        return false;
    }
    let Some(count) = parts.next() else {
        return true;
    };
    let (Some(noun), Some("above"), Some("the"), Some("workspace"), None) = (
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
    ) else {
        return false;
    };
    let digits = count.bytes().all(|byte| byte.is_ascii_digit()) && count.len() <= 9;
    match count.parse::<usize>() {
        Ok(1) if digits => noun == "level" && count == "1",
        Ok(levels) if digits && levels >= 2 => noun == "levels" && count == levels.to_string(),
        _ => false,
    }
}

fn open_at(dir: &File, name: &str, flags: OFlags) -> Result<Option<File>, ()> {
    match fs::openat(
        dir,
        name,
        flags | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    ) {
        Ok(fd) => Ok(Some(File::from(fd))),
        Err(Errno::NOENT) => match fs::statat(dir, name, AtFlags::SYMLINK_NOFOLLOW) {
            Err(Errno::NOENT) => Ok(None),
            _ => Err(()),
        },
        Err(_) => Err(()),
    }
}

fn absent(dir: &File, name: &str) -> bool {
    matches!(
        fs::statat(dir, name, AtFlags::SYMLINK_NOFOLLOW),
        Err(Errno::NOENT)
    )
}

fn read_object(agents: &File, name: &str) -> Result<Option<Map<String, Value>>, ()> {
    let Some(mut file) = open_at(agents, name, OFlags::RDONLY | OFlags::NONBLOCK)? else {
        return Ok(None);
    };
    let stat = fs::fstat(&file).map_err(|_| ())?;
    if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile
        || u64::try_from(stat.st_size).map_or(true, |size| size > LIMIT)
    {
        return Err(());
    }
    let mut bytes = Vec::new();
    (&mut file)
        .take(LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| ())?;
    if bytes.len() as u64 > LIMIT {
        return Err(());
    }
    validate_no_duplicate_keys(&bytes, "configuration").map_err(|_| ())?;
    match serde_json::from_slice(&bytes) {
        Ok(Value::Object(map)) => Ok(Some(map)),
        _ => Err(()),
    }
}

fn sets(entry: &Value, key: &str, value: bool) -> bool {
    entry
        .as_object()
        .and_then(|entry| entry.get(key))
        .is_some_and(|found| found == &Value::Bool(value))
}

fn hooks_pass(map: &Map<String, Value>) -> bool {
    map.values().all(|entry| sets(entry, "enabled", false))
}

fn servers_pass(map: &Map<String, Value>) -> bool {
    map.len() == 1
        && map
            .get("mcpServers")
            .and_then(Value::as_object)
            .is_some_and(|servers| servers.values().all(|entry| sets(entry, "disabled", true)))
}

fn blocked(folder: &'static str, entry: Option<&'static str>, levels: usize) -> Failure {
    Failure::Blocked {
        folder,
        entry,
        levels,
    }
}

fn check_agents(dir: &File, folder: &'static str, level: usize) -> Result<(), Failure> {
    let Some(agents) = open_at(dir, folder, OFlags::RDONLY | OFlags::DIRECTORY)
        .map_err(|()| blocked(folder, None, level))?
    else {
        return Ok(());
    };
    for entry in ENTRIES {
        let refused = match entry {
            "hooks.json" => match read_object(&agents, entry) {
                Ok(Some(map)) => !hooks_pass(&map),
                Ok(None) => false,
                Err(()) => true,
            },
            "mcp_config.json" => match read_object(&agents, entry) {
                Ok(Some(map)) => !servers_pass(&map),
                Ok(None) => false,
                Err(()) => true,
            },
            _ => !absent(&agents, entry),
        };
        if refused {
            return Err(blocked(folder, Some(entry), level));
        }
    }
    Ok(())
}

fn check_gemini(dir: &File, level: usize) -> Result<(), Failure> {
    let Some(gemini) = open_at(dir, ".gemini", OFlags::RDONLY | OFlags::DIRECTORY)
        .map_err(|()| blocked(".gemini", None, level))?
    else {
        return Ok(());
    };
    if absent(&gemini, "config.json") {
        Ok(())
    } else {
        Err(blocked(".gemini", Some("config.json"), level))
    }
}

fn check_level(dir: &File, level: usize) -> Result<(), Failure> {
    for folder in FOLDERS {
        check_agents(dir, folder, level)?;
    }
    check_gemini(dir, level)
}

pub(super) fn walk(
    root: &File,
    components: &[OsString],
    dev: u64,
    ino: u64,
    gate: &Gate,
) -> Result<(), Failure> {
    let handles = walk::handles(root, components, dev, ino, gate)?;
    for level in 0..handles.len() {
        if !gate(Step::Check(level)) {
            return Err(Failure::Unavailable);
        }
        check_level(&handles[handles.len() - 1 - level], level)?;
    }
    Ok(())
}

#[derive(Clone, Debug)]
pub(super) struct Site {
    root: PathBuf,
    components: Vec<OsString>,
    dev: u64,
    ino: u64,
}

fn system_root(cwd: &Path) -> PathBuf {
    #[cfg(test)]
    if let Ok(temp) = std::fs::canonicalize(std::env::temp_dir())
        && let Ok(below) = cwd.strip_prefix(&temp)
        && let Some(Component::Normal(first)) = below.components().next()
    {
        return temp.join(first);
    }
    let _ = cwd;
    PathBuf::from("/")
}

impl Site {
    pub(super) fn new(cwd: &Path, dev: u64, ino: u64) -> Self {
        let root = system_root(cwd);
        let components = cwd
            .strip_prefix(&root)
            .map(|rest| {
                rest.components()
                    .filter_map(|part| match part {
                        Component::Normal(name) => Some(name.to_owned()),
                        _ => None,
                    })
                    .collect()
            })
            .unwrap_or_default();
        Self {
            root,
            components,
            dev,
            ino,
        }
    }

    fn run(&self, gate: &Gate) -> Result<(), Failure> {
        let root = walk::open_search(&self.root)?;
        walk(&root, &self.components, self.dev, self.ino, gate)
    }
}

pub(super) async fn check_bounded(site: &Site) -> Result<()> {
    check_with_gate(site, Arc::new(|_| true)).await
}

async fn check_with_gate(site: &Site, gate: Arc<Gate>) -> Result<()> {
    let site = site.clone();
    let job = spawn_resolver_job(move || site.run(&*gate))
        .ok_or_else(|| anyhow!(Failure::Unavailable.message()))?;
    let failure = match tokio::time::timeout(TIMEOUT, job).await {
        Ok(Ok(Ok(()))) => return Ok(()),
        Ok(Ok(Err(failure))) => failure,
        Ok(Err(_)) => Failure::Unavailable,
        Err(_) => Failure::Timeout,
    };
    Err(anyhow!(failure.message()))
}

#[cfg(test)]
#[path = "review_preflight_tests.rs"]
mod tests;
