use super::session::spawn_resolver_job;
use crate::intercept::strict_json::validate_no_duplicate_keys;
use anyhow::{Result, anyhow};
use rustix::{
    fs::{self, AtFlags, FileType, Mode, OFlags},
    io::Errno,
};
use serde_json::{Map, Value};
use std::{
    fs::File,
    io::Read,
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
    },
    time::Duration,
};

const LIMIT: u64 = 64 * 1024;
const TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Stage {
    Agents,
    Hooks,
    Mcp,
    Plugins,
}

impl Stage {
    pub(super) fn message(self) -> &'static str {
        match self {
            Self::Agents => "review blocked by .agents",
            Self::Hooks => "review blocked by .agents/hooks.json",
            Self::Mcp => "review blocked by .agents/mcp_config.json",
            Self::Plugins => "review blocked by .agents/plugins",
        }
    }

    fn index(self) -> u8 {
        self as u8
    }

    fn from_index(index: u8) -> Self {
        match index {
            1 => Self::Hooks,
            2 => Self::Mcp,
            3 => Self::Plugins,
            _ => Self::Agents,
        }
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

pub(super) fn check(workspace: &File, progress: &AtomicU8) -> Result<(), Stage> {
    let Some(agents) = open_at(workspace, ".agents", OFlags::RDONLY | OFlags::DIRECTORY)
        .map_err(|()| Stage::Agents)?
    else {
        return Ok(());
    };
    progress.store(Stage::Hooks.index(), Ordering::Release);
    match read_object(&agents, "hooks.json") {
        Ok(Some(map)) if !hooks_pass(&map) => return Err(Stage::Hooks),
        Ok(_) => {}
        Err(()) => return Err(Stage::Hooks),
    }
    progress.store(Stage::Mcp.index(), Ordering::Release);
    match read_object(&agents, "mcp_config.json") {
        Ok(Some(map)) if !servers_pass(&map) => return Err(Stage::Mcp),
        Ok(_) => {}
        Err(()) => return Err(Stage::Mcp),
    }
    progress.store(Stage::Plugins.index(), Ordering::Release);
    match fs::statat(&agents, "plugins", AtFlags::SYMLINK_NOFOLLOW) {
        Err(Errno::NOENT) => Ok(()),
        _ => Err(Stage::Plugins),
    }
}

pub(super) async fn check_bounded(workspace: &File) -> Result<()> {
    let blocked = |stage: Stage| anyhow!(stage.message());
    let handle = workspace.try_clone().map_err(|_| blocked(Stage::Agents))?;
    let progress = Arc::new(AtomicU8::new(Stage::Agents.index()));
    let seen = progress.clone();
    let job =
        spawn_resolver_job(move || check(&handle, &seen)).ok_or_else(|| blocked(Stage::Agents))?;
    match tokio::time::timeout(TIMEOUT, job).await {
        Ok(Ok(Ok(()))) => Ok(()),
        Ok(Ok(Err(stage))) => Err(blocked(stage)),
        _ => Err(blocked(Stage::from_index(progress.load(Ordering::Acquire)))),
    }
}

#[cfg(test)]
#[path = "review_preflight_tests.rs"]
mod tests;
