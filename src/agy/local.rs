use std::fs::{self, File, OpenOptions};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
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

fn prepare() -> Result<(PathBuf, SocketGuard)> {
    let program = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .filter(|path| path.is_absolute())
        .map(|path| path.join("agy"))
        .find(|path| path.is_file() && fs::metadata(path).is_ok_and(|m| m.mode() & 0o111 != 0))
        .and_then(|path| fs::canonicalize(path).ok())
        .ok_or_else(|| anyhow!("agy executable not found in PATH"))?;
    let base = state_dir()?;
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

fn safe_error(error: &str) -> &'static str {
    let message = error.to_ascii_lowercase();
    if matches!(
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
    {
        "requested model is unavailable"
    } else {
        "agy request failed"
    }
}

async fn handle(mut stream: UnixStream, bridge: Bridge, reserved: bool) {
    if check_peer(&stream).is_err() {
        return;
    }
    let mut reader = wire::Reader::new(&mut stream);
    let request = match tokio::time::timeout(IO_TIMEOUT, reader.next()).await {
        Ok(Ok(Some(value))) => serde_json::from_value::<Frame>(value).ok(),
        _ => None,
    };
    let reply = match request {
        Some(frame)
            if reserved
                && !matches!(
                    frame.request,
                    Request::Status { .. } | Request::Cancel { .. }
                ) =>
        {
            json!({"error":"bridge is busy"})
        }
        Some(frame) => match bridge
            .request(&frame.workspace, frame.dev, frame.ino, frame.request)
            .await
        {
            Ok(result) => json!({"result": result}),
            Err(error) => json!({"error":safe_error(&error.to_string())}),
        },
        None => json!({"error":"invalid request"}),
    };
    let _ = tokio::time::timeout(IO_TIMEOUT, wire::write(&mut stream, &reply)).await;
}

async fn stop_requests(requests: &mut JoinSet<()>, bridge: &Bridge) {
    bridge.begin_shutdown();
    requests.abort_all();
    while requests.join_next().await.is_some() {}
    bridge.closed().await;
}

impl Service {
    pub async fn bind(review: bool, interactive_permissions: bool) -> Result<Self> {
        let (program, guard) = tokio::task::spawn_blocking(prepare).await??;
        let bridge = Bridge::new(
            program,
            Arc::new(guard.dir.try_clone()?),
            review,
            interactive_permissions,
        );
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

pub(super) async fn request(workspace: &Workspace, request: Request) -> Result<Value> {
    let path = socket_path(&state_dir()?.join("agy"))?;
    let unavailable = || anyhow!("no Antigravity bridge is running; start \"duolane agy serve\"");
    tokio::time::timeout(IO_TIMEOUT, async {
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
        let message = match object.get("error").and_then(Value::as_str) {
            Some("Antigravity bridge is stopping or must be restarted") => {
                "Antigravity bridge is stopping or must be restarted"
            }
            Some("bridge is busy") => "bridge is busy",
            Some("session is busy") => "session is busy",
            Some("session not found in this workspace") => "session not found in this workspace",
            Some("Antigravity is signed out; sign in with agy acp --login") => {
                "Antigravity is signed out; sign in with agy acp --login"
            }
            Some("requested model is unavailable") => "requested model is unavailable",
            Some("workspace mismatch") => "workspace mismatch",
            Some("too many active projects") => "too many active projects",
            Some("project directory was replaced while tasks are running") => {
                "project directory was replaced while tasks are running"
            }
            Some("process limit reached") => "process limit reached",
            Some("project directory is not responding") => "project directory is not responding",
            _ => "agy request failed",
        };
        bail!("{message}")
    })
    .await
    .map_err(|_| anyhow!("agy request timed out"))?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_directory_must_be_absolute() {
        assert_eq!(
            checked_state_dir("state".into()).unwrap_err().to_string(),
            "the state directory must be an absolute path; set DUOLANE_STATE_DIR to one"
        );
        assert_eq!(
            checked_state_dir("/state".into()).unwrap(),
            PathBuf::from("/state")
        );
    }

    #[test]
    fn bound_socket_must_be_in_locked_directory() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("state");
        fs::create_dir(&dir).unwrap();
        let guard = lock_socket_dir(&dir).unwrap();
        let listener = std::os::unix::net::UnixListener::bind(&guard.path).unwrap();
        assert!(guard.check_bound_socket().is_ok());
        drop(listener);
        fs::remove_file(&guard.path).unwrap();
        fs::rename(&dir, root.path().join("old")).unwrap();
        fs::create_dir(&dir).unwrap();
        let _replacement = std::os::unix::net::UnixListener::bind(&guard.path).unwrap();
        assert_eq!(
            guard.check_bound_socket().unwrap_err().to_string(),
            "state directory changed during startup"
        );
    }

    #[test]
    fn guard_unlinks_in_original_directory_after_rename() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("state");
        std::fs::create_dir(&dir).unwrap();
        let guard = lock_socket_dir(&dir).unwrap();
        let name = guard.path.file_name().unwrap().to_owned();
        std::fs::rename(&dir, root.path().join("old")).unwrap();
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join(&name), b"keep").unwrap();
        drop(guard);
        assert_eq!(std::fs::read(dir.join(name)).unwrap(), b"keep");
    }

    #[test]
    fn stopping_errors_are_distinct_from_missing_sessions() {
        for input in [
            "workspace changed; restart the service",
            "service stopping",
            "agy process cleanup could not be confirmed; restart the service",
        ] {
            assert_eq!(
                safe_error(input),
                "Antigravity bridge is stopping or must be restarted"
            );
        }
        assert_eq!(
            safe_error("session not found"),
            "session not found in this workspace"
        );
    }

    #[test]
    fn occupied_lock_and_non_socket_targets_are_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let guard = lock_socket_dir(dir.path()).unwrap();
        assert_eq!(guard.path.file_name().unwrap(), "bridge.sock");
        assert!(lock_socket_dir(dir.path()).is_err());
        let socket = guard.path.clone();
        drop(guard);
        std::fs::write(&socket, b"keep").unwrap();
        assert!(lock_socket_dir(dir.path()).is_err());
        assert_eq!(std::fs::read(&socket).unwrap(), b"keep");
        std::fs::remove_file(&socket).unwrap();
        assert!(lock_socket_dir(dir.path()).is_ok());
    }

    #[test]
    fn hub_keeps_resolved_workspace_after_replacement() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("workspace");
        fs::create_dir(&path).unwrap();
        let original = Workspace::resolve(&path).unwrap();
        let original_ino = original.ino;
        fs::rename(&path, root.path().join("old")).unwrap();
        fs::create_dir(&path).unwrap();
        let replacement = Workspace::resolve(&path).unwrap();
        let hub = Hub::new(
            PathBuf::from("/unused"),
            original,
            File::open(root.path()).unwrap(),
            false,
        )
        .unwrap();
        assert_eq!(hub.workspace().2, original_ino);
        assert_ne!(hub.workspace().2, replacement.ino);
    }

    #[tokio::test]
    async fn frame_requires_matching_workspace_identity() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = Workspace::resolve(dir.path()).unwrap();
        let bridge = Bridge::new(
            PathBuf::from("/unused"),
            Arc::new(File::open(dir.path()).unwrap()),
            true,
            false,
        );
        for (path, ino, expected) in [
            (
                workspace.path.join("other"),
                workspace.ino,
                "workspace mismatch",
            ),
            (
                workspace.path.clone(),
                workspace.ino.wrapping_add(1),
                "workspace mismatch",
            ),
            (workspace.path.clone(), workspace.ino, "agy request failed"),
        ] {
            let (mut client, server) = UnixStream::pair().unwrap();
            let task = tokio::spawn(handle(server, bridge.clone(), false));
            let frame = Frame {
                workspace: path,
                dev: workspace.dev,
                ino,
                request: Request::Status {
                    task_id: "invalid".into(),
                    cursor: None,
                },
            };
            wire::write(&mut client, &serde_json::to_value(frame).unwrap())
                .await
                .unwrap();
            let reply = wire::Reader::new(&mut client)
                .next()
                .await
                .unwrap()
                .unwrap();
            assert_eq!(reply["error"], expected);
            task.await.unwrap();
        }
    }

    #[tokio::test]
    async fn reserved_connection_serves_cancel_and_rejects_list() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = Workspace::resolve(dir.path()).unwrap();
        let bridge = Bridge::new(
            "/unused".into(),
            Arc::new(File::open(dir.path()).unwrap()),
            false,
            false,
        );
        let guard = lock_socket_dir(dir.path()).unwrap();
        let socket = guard.path.clone();
        let listener = UnixListener::bind(&socket).unwrap();
        let service = Service::start(bridge, listener, guard);
        let mut occupied = Vec::new();
        for _ in 0..256 {
            occupied.push(UnixStream::connect(&socket).await.unwrap());
        }
        for (request, expected) in [
            (
                Request::Cancel {
                    task_id: "missing".into(),
                },
                "agy request failed",
            ),
            (Request::List { cursor: None }, "bridge is busy"),
        ] {
            let mut client = UnixStream::connect(&socket).await.unwrap();
            wire::write(
                &mut client,
                &serde_json::to_value(Frame {
                    workspace: workspace.path.clone(),
                    dev: workspace.dev,
                    ino: workspace.ino,
                    request,
                })
                .unwrap(),
            )
            .await
            .unwrap();
            let reply = wire::Reader::new(&mut client)
                .next()
                .await
                .unwrap()
                .unwrap();
            assert_eq!(reply["error"], expected);
        }
        drop(occupied);
        service.stop().await;
    }

    #[tokio::test]
    async fn shutdown_does_not_wait_for_partial_request() {
        use tokio::io::AsyncWriteExt;
        let dir = tempfile::tempdir().unwrap();
        let bridge = Bridge::new(
            PathBuf::from("/unused"),
            Arc::new(File::open(dir.path()).unwrap()),
            true,
            false,
        );
        let (mut client, server) = UnixStream::pair().unwrap();
        let mut requests = JoinSet::new();
        requests.spawn(handle(server, bridge.clone(), false));
        client.write_all(b"{").await.unwrap();
        tokio::task::yield_now().await;
        tokio::time::timeout(
            Duration::from_secs(1),
            stop_requests(&mut requests, &bridge),
        )
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn concurrent_stop_waits_for_socket_cleanup() {
        let dir = tempfile::tempdir().unwrap();
        let guard = lock_socket_dir(dir.path()).unwrap();
        let path = guard.path.clone();
        let listener = UnixListener::bind(&path).unwrap();
        let bridge = Bridge::new(
            PathBuf::from("/unused"),
            Arc::new(File::open(dir.path()).unwrap()),
            true,
            false,
        );
        let service = Service::start(bridge, listener, guard);
        assert!(path.exists());
        tokio::time::timeout(Duration::from_secs(2), async {
            tokio::join!(service.stop(), service.stop());
            service.stop().await;
        })
        .await
        .unwrap();
        assert!(!path.exists());
    }

    #[tokio::test]
    async fn socket_pair_accepts_same_owner_peers() {
        let (first, second) = UnixStream::pair().unwrap();
        assert!(check_peer(&first).is_ok());
        assert!(check_peer(&second).is_ok());
    }
}
