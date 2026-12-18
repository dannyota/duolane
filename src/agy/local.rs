use std::fs::{self, File, OpenOptions};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::AsyncReadExt;
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{Semaphore, oneshot};
use tokio::task::{JoinHandle, JoinSet};

#[cfg(test)]
use super::hub::Hub;
use super::wire;
use super::{bridge::Bridge, hub::Request};

pub struct Workspace {
    pub(super) directory: File,
    pub(super) path: PathBuf,
    pub(super) dev: u64,
    pub(super) ino: u64,
}

impl Workspace {
    pub fn resolve(path: &Path) -> Result<Self> {
        let path = fs::canonicalize(path)
            .map_err(|_| anyhow!("workspace must be an existing directory"))?;
        let directory = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_CLOEXEC)
            .open(&path)
            .map_err(|_| anyhow!("workspace must be an existing directory"))?;
        let metadata = directory
            .metadata()
            .map_err(|_| anyhow!("workspace must be an existing directory"))?;
        if !metadata.is_dir() {
            bail!("workspace must be an existing directory");
        }
        Ok(Self {
            directory,
            path,
            dev: metadata.dev(),
            ino: metadata.ino(),
        })
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Frame {
    workspace: PathBuf,
    dev: u64,
    ino: u64,
    request: Request,
}

const IO_TIMEOUT: Duration = Duration::from_secs(35);

struct SocketGuard {
    path: PathBuf,
    _lock: File,
    dir: File,
}

impl SocketGuard {
    fn name(&self) -> &std::ffi::OsStr {
        self.path.file_name().expect("socket path has a name")
    }

    fn check_bound_socket(&self) -> Result<()> {
        let stat = rustix::fs::statat(
            &self.dir,
            self.name(),
            rustix::fs::AtFlags::SYMLINK_NOFOLLOW,
        )
        .map_err(|_| anyhow!("state directory changed during startup"))?;
        if rustix::fs::FileType::from_raw_mode(stat.st_mode) != rustix::fs::FileType::Socket
            || stat.st_uid != unsafe { libc::geteuid() }
        {
            bail!("state directory changed during startup");
        }
        Ok(())
    }
}

impl Drop for SocketGuard {
    fn drop(&mut self) {
        if let Some(name) = self.path.file_name() {
            let _ = rustix::fs::unlinkat(&self.dir, name, rustix::fs::AtFlags::empty());
        }
    }
}

pub struct Service {
    bridge: Bridge,
    stop: Mutex<Option<oneshot::Sender<()>>>,
    task: tokio::sync::Mutex<Option<JoinHandle<()>>>,
}

fn state_dir() -> Result<PathBuf> {
    checked_state_dir(crate::paths::state_dir())
}

fn checked_state_dir(path: PathBuf) -> Result<PathBuf> {
    if !path.is_absolute() {
        bail!("the state directory must be an absolute path; set DUOLANE_STATE_DIR to one");
    }
    Ok(path)
}

pub(super) struct BindConfig {
    pub path: std::ffi::OsString,
    pub state_dir: PathBuf,
}

impl BindConfig {
    pub fn from_environment() -> Self {
        Self {
            path: std::env::var_os("PATH").unwrap_or_default(),
            state_dir: crate::paths::state_dir(),
        }
    }
}

pub(crate) fn find_program(path: &std::ffi::OsStr) -> Option<PathBuf> {
    std::env::split_paths(path)
        .filter(|path| path.is_absolute())
        .map(|path| path.join("agy"))
        .find(|path| path.is_file() && fs::metadata(path).is_ok_and(|m| m.mode() & 0o111 != 0))
        .and_then(|path| fs::canonicalize(path).ok())
}

fn prepare(config: BindConfig) -> Result<(PathBuf, SocketGuard)> {
    let program =
        find_program(&config.path).ok_or_else(|| anyhow!("agy executable not found in PATH"))?;
    let base = checked_state_dir(config.state_dir)?;
    fs::create_dir_all(&base).map_err(|_| anyhow!("cannot create state directory"))?;
    let dir = base.join("agy");
    match fs::DirBuilder::new().mode(0o700).create(&dir) {
        Ok(()) => (),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => (),
        Err(_) => bail!("cannot create agy state directory"),
    }
    let directory = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(&dir)
        .map_err(|_| anyhow!("cannot inspect agy state directory"))?;
    let metadata = directory
        .metadata()
        .map_err(|_| anyhow!("cannot inspect agy state directory"))?;
    if !metadata.is_dir()
        || metadata.uid() != unsafe { libc::geteuid() }
        || metadata.mode() & 0o777 != 0o700
    {
        bail!("agy state directory must be owned by the current user and have mode 0700");
    }
    let guard = lock_socket_dir_open(&dir, directory)?;
    Ok((program, guard))
}

fn socket_path(dir: &Path) -> Result<PathBuf> {
    let socket = dir.join("bridge.sock");
    let max = unsafe { std::mem::zeroed::<libc::sockaddr_un>() }
        .sun_path
        .len();
    if socket.as_os_str().as_bytes().len() >= max {
        bail!("socket path is too long; set DUOLANE_STATE_DIR to a shorter directory");
    }
    Ok(socket)
}

#[cfg(test)]
fn lock_socket_dir(dir: &Path) -> Result<SocketGuard> {
    let directory = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(dir)?;
    lock_socket_dir_open(dir, directory)
}

fn lock_socket_dir_open(dir: &Path, directory: File) -> Result<SocketGuard> {
    let socket = socket_path(dir)?;
    let lock_name = socket.with_extension("lock");
    let lock = File::from(
        rustix::fs::openat(
            &directory,
            lock_name
                .file_name()
                .ok_or_else(|| anyhow!("cannot open agy lock"))?,
            rustix::fs::OFlags::RDWR
                | rustix::fs::OFlags::CREATE
                | rustix::fs::OFlags::NOFOLLOW
                | rustix::fs::OFlags::CLOEXEC,
            rustix::fs::Mode::from_raw_mode(0o600),
        )
        .map_err(|_| anyhow!("cannot open agy lock"))?,
    );
    let metadata = lock
        .metadata()
        .map_err(|_| anyhow!("cannot inspect agy lock"))?;
    if !metadata.is_file()
        || metadata.uid() != unsafe { libc::geteuid() }
        || metadata.mode() & 0o777 != 0o600
    {
        bail!("invalid agy lock ownership or mode");
    }
    lock.try_lock()
        .map_err(|_| anyhow!("an Antigravity bridge already serves this workspace"))?;
    let name = socket
        .file_name()
        .ok_or_else(|| anyhow!("invalid agy socket target"))?;
    match rustix::fs::statat(&directory, name, rustix::fs::AtFlags::SYMLINK_NOFOLLOW) {
        Ok(stat)
            if rustix::fs::FileType::from_raw_mode(stat.st_mode)
                == rustix::fs::FileType::Socket
                && stat.st_uid == unsafe { libc::geteuid() } =>
        {
            rustix::fs::unlinkat(&directory, name, rustix::fs::AtFlags::empty())
                .map_err(|_| anyhow!("cannot remove stale socket"))?;
        }
        Ok(_) => bail!("invalid agy socket target"),
        Err(rustix::io::Errno::NOENT) => (),
        Err(_) => bail!("cannot inspect agy socket"),
    }
    Ok(SocketGuard {
        path: socket,
        _lock: lock,
        dir: directory,
    })
}

fn check_peer(stream: &UnixStream) -> Result<()> {
    let peer = stream
        .peer_cred()
        .map_err(|_| anyhow!("cannot verify local peer"))?;
    if peer.uid() != unsafe { libc::geteuid() } {
        bail!("local peer is not the current user");
    }
    Ok(())
}

fn safe_error(error: &str) -> &str {
    if super::limits::is_ceiling_error(error) {
        return error;
    }
    let message = error.to_ascii_lowercase();
    if error == super::session::DELETED_SESSION {
        super::session::DELETED_SESSION
    } else if error == super::task::INVALID_CURSOR {
        super::task::INVALID_CURSOR
    } else if error == "unknown task" {
        "task not found in this workspace"
    } else if matches!(
        error,
        "session metadata not ready; try again"
            | "review policy unavailable"
            | "review profile cleanup failed"
            | "review blocked by .agents"
            | "review blocked by .agents/hooks.json"
            | "review blocked by .agents/mcp_config.json"
            | "review blocked by .agents/plugins"
            | "task not found in this workspace"
            | "invalid task ID; use a UUID or a prefix of at least 8 characters"
            | "ambiguous task ID; use a longer prefix"
    ) {
        error
    } else if matches!(
        error,
        "workspace mismatch"
            | "too many active projects"
            | "project directory was replaced while tasks are running"
            | "process limit reached"
            | "project directory is not responding"
    ) {
        match error {
            "workspace mismatch" => "workspace mismatch",
            "too many active projects" => "too many active projects",
            "project directory was replaced while tasks are running" => {
                "project directory was replaced while tasks are running"
            }
            "project directory is not responding" => "project directory is not responding",
            _ => "process limit reached",
        }
    } else if matches!(
        error,
        "workspace changed; restart the service"
            | "service stopping"
            | "agy process cleanup could not be confirmed; restart the service"
    ) {
        "Antigravity bridge is stopping or must be restarted"
    } else if message.contains("busy") || message.contains("already running") {
        "session is busy"
    } else if message.contains("workspace")
        || message.contains("session not found")
        || message.contains("unknown session")
    {
        "session not found in this workspace"
    } else if message.contains("signed out")
        || message.contains("not authenticated")
        || message.contains("login")
    {
        "Antigravity is signed out; sign in with agy acp --login"
    } else if message.contains("model not advertised")
        || message.contains("unsupported model")
        || message.contains("model configuration unavailable")
        || message.contains("model confirmation failed")
    {
        "requested model is unavailable"
    } else {
        "agy request failed"
    }
}

enum ParsedFrame {
    Valid(Frame),
    Unsupported,
    Invalid,
}

async fn handle(stream: UnixStream, bridge: Bridge, reserved: bool) {
    handle_checked(stream, bridge, reserved, check_peer).await;
}

async fn handle_checked(
    mut stream: UnixStream,
    bridge: Bridge,
    reserved: bool,
    verify_peer: impl FnOnce(&UnixStream) -> Result<()>,
) {
    if verify_peer(&stream).is_err() {
        return;
    }
    let mut reader = wire::Reader::new(&mut stream);
    let parsed = match tokio::time::timeout(IO_TIMEOUT, reader.next()).await {
        Ok(Ok(Some(value))) => match serde_json::from_value::<Frame>(value) {
            Ok(frame) => ParsedFrame::Valid(frame),
            Err(_) => ParsedFrame::Unsupported,
        },
        _ => ParsedFrame::Invalid,
    };
    let reply = match parsed {
        ParsedFrame::Valid(ref frame) if matches!(&frame.request, Request::Status { wait_secs: Some(n), .. } if *n > 60) =>
        {
            json!({"error":"agy request failed"})
        }
        ParsedFrame::Valid(frame)
            if reserved
                && !matches!(
                    frame.request,
                    Request::Status { .. } | Request::Cancel { .. }
                ) =>
        {
            json!({"error":"bridge is busy"})
        }
        ParsedFrame::Valid(mut frame) => {
            if reserved && let Request::Status { wait_secs, .. } = &mut frame.request {
                *wait_secs = Some(0);
            }
            let quota = matches!(&frame.request, Request::Quota {});
            let waiting = quota
                || matches!(&frame.request, Request::Status { wait_secs: Some(n), .. } if *n > 0);
            let operation = bridge.request(&frame.workspace, frame.dev, frame.ino, frame.request);
            let result = if waiting {
                let mut buffer = [0; 1];
                tokio::select! { result = operation => result, _ = stream.read(&mut buffer) => return }
            } else {
                operation.await
            };
            match result {
                Ok(mut result) => {
                    if wire::bound_reply(&mut result, |value| json!({"result": value})).is_ok() {
                        json!({"result": result})
                    } else {
                        json!({"error":"Response exceeds limit"})
                    }
                }
                Err(error) => {
                    let text = error.to_string();
                    let reason = if quota
                        && matches!(
                            text.as_str(),
                            "timed out"
                                | "failed"
                                | "output too large"
                                | "invalid output"
                                | "process limit reached"
                        ) {
                        text.as_str()
                    } else {
                        safe_error(&text)
                    };
                    json!({"error":reason})
                }
            }
        }
        ParsedFrame::Unsupported => {
            json!({"error": format!("unsupported request; bridge {}", env!("CARGO_PKG_VERSION"))})
        }
        ParsedFrame::Invalid => json!({"error":"invalid request"}),
    };
    let _ = tokio::time::timeout(IO_TIMEOUT, wire::write(&mut stream, &reply)).await;
}

async fn stop_requests(requests: &mut JoinSet<()>, bridge: &Bridge) {
    bridge.begin_shutdown();
    let _ = tokio::time::timeout(Duration::from_secs(1), async {
        while requests.join_next().await.is_some() {}
    })
    .await;
    requests.abort_all();
    while requests.join_next().await.is_some() {}
    bridge.closed().await;
}

impl Service {
    pub(super) async fn bind(
        review: bool,
        config: BindConfig,
        limits: super::limits::Limits,
    ) -> Result<Self> {
        let (program, guard) = tokio::task::spawn_blocking(move || prepare(config)).await??;
        let bridge = Bridge::with_limits(program, review, false, limits);
        let listener =
            UnixListener::bind(&guard.path).map_err(|_| anyhow!("cannot bind agy socket"))?;
        rustix::fs::chmodat(
            &guard.dir,
            guard.name(),
            rustix::fs::Mode::from_raw_mode(0o600),
            rustix::fs::AtFlags::empty(),
        )
        .map_err(|_| anyhow!("state directory changed during startup"))?;
        guard.check_bound_socket()?;
        Ok(Self::start(bridge, listener, guard))
    }

    fn start(bridge: Bridge, listener: UnixListener, guard: SocketGuard) -> Self {
        let (stop, mut stopped) = oneshot::channel();
        let task_hub = bridge.clone();
        let task = tokio::spawn(async move {
            let _guard = guard;
            let slots = Arc::new(Semaphore::new(256));
            let reserved = Arc::new(Semaphore::new(64));
            let mut requests = JoinSet::new();
            loop {
                tokio::select! {
                    _ = &mut stopped => break,
                    Some(_) = requests.join_next(), if !requests.is_empty() => (),
                    accepted = listener.accept() => match accepted {
                        Ok((mut stream, _)) => {
                            if let Ok(permit) = slots.clone().try_acquire_owned() {
                                let hub = task_hub.clone();
                                requests.spawn(async move { let _permit = permit; handle(stream, hub, false).await; });
                            } else if let Ok(permit) = reserved.clone().try_acquire_owned() {
                                let hub = task_hub.clone();
                                requests.spawn(async move { let _permit = permit; handle(stream, hub, true).await; });
                            } else {
                                let _ = tokio::time::timeout(Duration::from_millis(250), wire::write(&mut stream, &json!({"error":"bridge is busy"}))).await;
                            }
                        },
                        Err(_) => tokio::time::sleep(Duration::from_millis(250)).await,
                    }
                }
            }
            stop_requests(&mut requests, &task_hub).await;
        });
        Self {
            bridge,
            stop: Mutex::new(Some(stop)),
            task: tokio::sync::Mutex::new(Some(task)),
        }
    }

    pub fn bridge(&self) -> Bridge {
        self.bridge.clone()
    }

    pub async fn stop(&self) {
        if let Some(stop) = self.stop.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = stop.send(());
        }
        let mut task = self.task.lock().await;
        if let Some(running) = task.as_mut() {
            let _ = running.await;
            task.take();
        }
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        if let Some(stop) = self
            .stop
            .get_mut()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            let _ = stop.send(());
        }
    }
}

fn is_valid_version(version: &str) -> bool {
    !version.is_empty()
        && version.len() <= 32
        && version
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'+' | b'-'))
}

fn parse_version_component(part: &str) -> Option<u64> {
    if part.is_empty()
        || (part.len() > 1 && part.starts_with('0'))
        || !part.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    part.parse().ok()
}

fn parse_plain_version(version: &str) -> Option<(u64, u64, u64)> {
    let mut parts = version.split('.');
    let major = parse_version_component(parts.next()?)?;
    let minor = parse_version_component(parts.next()?)?;
    let patch = parse_version_component(parts.next()?)?;
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch))
}

fn version_mismatch_message(bridge: &str, client: &str) -> String {
    match parse_plain_version(bridge).zip(parse_plain_version(client)) {
        Some((x, y)) if x < y => format!(
            "the running bridge is version {bridge} and this client is {client}; restart duolane agy serve"
        ),
        Some((x, y)) if x > y => format!(
            "this client is version {client} and the running bridge is {bridge}; restart this client, or run /mcp in Claude Code to reconnect"
        ),
        _ => "the running bridge and this client are different builds; restart duolane agy serve and this client".into(),
    }
}

fn map_reply_error(error: Option<&str>, client_version: &str) -> String {
    match error {
        Some("Antigravity bridge is stopping or must be restarted") => {
            "Antigravity bridge is stopping or must be restarted".into()
        }
        Some("Response exceeds limit") => "Response exceeds limit".into(),
        Some("bridge is busy") => "bridge is busy".into(),
        Some("session is busy") => "session is busy".into(),
        Some("session metadata not ready; try again") => {
            "session metadata not ready; try again".into()
        }
        Some(
            message @ ("review policy unavailable"
            | "review profile cleanup failed"
            | "review blocked by .agents"
            | "review blocked by .agents/hooks.json"
            | "review blocked by .agents/mcp_config.json"
            | "review blocked by .agents/plugins"),
        ) => message.into(),
        Some(super::session::DELETED_SESSION) => super::session::DELETED_SESSION.into(),
        Some(super::task::INVALID_CURSOR) => super::task::INVALID_CURSOR.into(),
        Some("session not found in this workspace") => "session not found in this workspace".into(),
        Some(
            message @ ("task not found in this workspace"
            | "invalid task ID; use a UUID or a prefix of at least 8 characters"
            | "ambiguous task ID; use a longer prefix"),
        ) => message.into(),
        Some("Antigravity is signed out; sign in with agy acp --login") => {
            "Antigravity is signed out; sign in with agy acp --login".into()
        }
        Some("requested model is unavailable") => "requested model is unavailable".into(),
        Some("workspace mismatch") => "workspace mismatch".into(),
        Some("too many active projects") => "too many active projects".into(),
        Some("project directory was replaced while tasks are running") => {
            "project directory was replaced while tasks are running".into()
        }
        Some("process limit reached") => "process limit reached".into(),
        Some("timed out" | "failed" | "output too large" | "invalid output") => {
            error.unwrap_or_default().into()
        }
        Some("project directory is not responding") => "project directory is not responding".into(),
        Some("invalid request") => {
            "the running bridge does not understand this request; restart duolane agy serve".into()
        }
        Some(message) if super::limits::is_ceiling_error(message) => message.into(),
        Some(message) => message
            .strip_prefix("unsupported request; bridge ")
            .filter(|version| is_valid_version(version))
            .map(|bridge| version_mismatch_message(bridge, client_version))
            .unwrap_or_else(|| "agy request failed".into()),
        None => "agy request failed".into(),
    }
}

pub(super) async fn request(workspace: &Workspace, request: Request) -> Result<Value> {
    let path = socket_path(&state_dir()?.join("agy"))?;
    request_at_version(&path, workspace, request, env!("CARGO_PKG_VERSION")).await
}

#[cfg(test)]
pub(super) async fn request_at(
    path: &Path,
    workspace: &Workspace,
    request: Request,
) -> Result<Value> {
    request_at_version(path, workspace, request, env!("CARGO_PKG_VERSION")).await
}

async fn request_at_version(
    path: &Path,
    workspace: &Workspace,
    request: Request,
    client_version: &str,
) -> Result<Value> {
    let unavailable = || anyhow!("no Antigravity bridge is running; start \"duolane agy serve\"");
    let wait = match &request {
        Request::Status { wait_secs, .. } => wait_secs.unwrap_or(0).min(60),
        _ => 0,
    };
    tokio::time::timeout(IO_TIMEOUT + Duration::from_secs(wait), async {
        let mut stream = UnixStream::connect(path).await.map_err(|error| {
            if matches!(
                error.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused
            ) {
                unavailable()
            } else {
                anyhow!("agy service unavailable")
            }
        })?;
        check_peer(&stream)?;
        let value = serde_json::to_value(Frame {
            workspace: workspace.path.clone(),
            dev: workspace.dev,
            ino: workspace.ino,
            request,
        })
        .map_err(|_| anyhow!("invalid request"))?;
        wire::write(&mut stream, &value).await?;
        let mut reader = wire::Reader::new(&mut stream);
        let reply = reader
            .next()
            .await?
            .ok_or_else(|| anyhow!("missing service reply"))?;
        let object = reply
            .as_object()
            .ok_or_else(|| anyhow!("invalid service reply"))?;
        if object.len() != 1 {
            bail!("invalid service reply");
        }
        if let Some(result) = object.get("result") {
            return Ok(result.clone());
        }
        let message = map_reply_error(object.get("error").and_then(Value::as_str), client_version);
        bail!("{message}")
    })
    .await
    .map_err(|_| anyhow!("agy request timed out"))?
}

#[cfg(test)]
#[path = "local_tests.rs"]
mod tests;
