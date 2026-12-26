#[path = "support/hermetic.rs"]
mod hermetic;

#[path = "support/watchdog.rs"]
mod wall_time;

use std::{
    net::SocketAddr,
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::{Duration, SystemTime},
};

use axum::{
    Json, Router,
    body::Body,
    extract::ConnectInfo,
    http::{Request, StatusCode},
    response::IntoResponse,
    routing::get,
};
use duolane::{
    config::AliasProvider,
    monitor::{
        EndpointKind, MonitorHandle,
        remote::RemoteMonitor,
        snapshot::{MonitorResponse, PROTOCOL_VERSION},
    },
    registry::Registry,
    server::{AppFeatures, app_with_features},
};
use http_body_util::BodyExt;
use tokio::{net::TcpListener, sync::Notify, task::JoinHandle};
use tower::ServiceExt;

struct Server {
    url: reqwest::Url,
    task: JoinHandle<()>,
}

impl Drop for Server {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn serve(app: Router) -> Server {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap())
        .parse()
        .unwrap();
    let task = tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await
        .unwrap();
    });
    Server { url, task }
}

fn client() -> reqwest::Client {
    duolane::tls::client_builder()
        .no_proxy()
        .timeout(wall_time::TEST_WATCHDOG)
        .build()
        .unwrap()
}

fn app(monitor: Option<MonitorHandle>) -> Router {
    app_with_features(
        Arc::new(Registry::from_providers(AliasProvider::Codex, [])),
        monitor,
        AppFeatures {
            responses_api: false,
            images_api: false,
            transcriptions_api: false,
        },
    )
}

#[tokio::test]
async fn snapshot_access_requires_a_real_loopback_peer() {
    let monitor = MonitorHandle::default();
    monitor.request_started(
        "r1",
        Some("session".into()),
        Some(1),
        EndpointKind::Messages,
    );
    for (peer, expected) in [
        (None, StatusCode::FORBIDDEN),
        (Some("192.0.2.1:1111"), StatusCode::FORBIDDEN),
        (Some("127.0.0.1:1111"), StatusCode::OK),
        (Some("[::1]:1111"), StatusCode::OK),
        (Some("[::ffff:127.0.0.1]:1111"), StatusCode::OK),
        (Some("[::ffff:192.0.2.1]:1111"), StatusCode::FORBIDDEN),
    ] {
        let request = Request::get("/monitor").header("x-forwarded-for", "127.0.0.1");
        let request = match peer {
            Some(peer) => request.extension(ConnectInfo(peer.parse::<SocketAddr>().unwrap())),
            None => request,
        }
        .body(Body::empty())
        .unwrap();
        let response = app(Some(monitor.clone())).oneshot(request).await.unwrap();
        assert_eq!(response.status(), expected);
        if expected == StatusCode::OK {
            assert_eq!(response.headers()["cache-control"], "no-store");
            let bytes = response.into_body().collect().await.unwrap().to_bytes();
            let response: MonitorResponse = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(response.version, PROTOCOL_VERSION);
            assert_eq!(response.snapshot.active[0].request_id, "r1");
        }
    }
}

#[tokio::test]
async fn independent_dashboards_observe_existing_history_and_detach_without_stopping_proxy() {
    let monitor = MonitorHandle::default();
    monitor.request_started(
        "before-attach",
        Some("session".into()),
        Some(1),
        EndpointKind::Messages,
    );
    monitor.request_completed("before-attach", 200, Some(13), Some(7));
    let server = serve(app(Some(monitor.clone()))).await;
    let first = RemoteMonitor::connect(client(), server.url.clone())
        .await
        .unwrap();
    let second = RemoteMonitor::connect(client(), server.url.clone())
        .await
        .unwrap();
    assert_eq!(
        first.snapshot().snapshot().recent[0].request_id,
        "before-attach"
    );
    assert_eq!(
        second.snapshot().snapshot().recent[0].output_tokens,
        Some(7)
    );
    drop(first);
    monitor.request_started(
        "after-detach",
        Some("session".into()),
        Some(2),
        EndpointKind::Messages,
    );
    wait_until(|| {
        second
            .snapshot()
            .snapshot()
            .active
            .iter()
            .any(|request| request.request_id == "after-detach")
    })
    .await;
    drop(second);
    assert_eq!(
        client()
            .get(server.url.join("healthz").unwrap())
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    let reattached = RemoteMonitor::connect(client(), server.url.clone())
        .await
        .unwrap();
    assert_eq!(
        reattached.snapshot().snapshot().active[0].request_id,
        "after-detach"
    );
}

async fn wait_until(mut predicate: impl FnMut() -> bool) {
    tokio::time::timeout(wall_time::TEST_WATCHDOG, async {
        while !predicate() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn polling_keeps_last_snapshot_on_failure_and_recovers() {
    let failing = Arc::new(AtomicBool::new(false));
    let requests = Arc::new(AtomicUsize::new(0));
    let snapshot_at = SystemTime::UNIX_EPOCH + Duration::from_secs(10_000);
    let monitor = MonitorHandle::default();
    monitor.request_started("r1", None, None, EndpointKind::Messages);
    let server = serve(Router::new().route(
        "/monitor",
        get({
            let failing = failing.clone();
            let requests = requests.clone();
            let monitor = monitor.clone();
            move || {
                let failed = failing.load(Ordering::SeqCst);
                requests.fetch_add(1, Ordering::SeqCst);
                let mut snapshot = MonitorResponse::from(monitor.snapshot());
                snapshot.snapshot.snapshot_at = snapshot_at;
                async move {
                    if failed {
                        StatusCode::SERVICE_UNAVAILABLE.into_response()
                    } else {
                        Json(snapshot).into_response()
                    }
                }
            }
        }),
    ))
    .await;
    let remote = RemoteMonitor::connect(client(), server.url.clone())
        .await
        .unwrap();
    assert_eq!(remote.snapshot().snapshot().snapshot_at, snapshot_at);
    failing.store(true, Ordering::SeqCst);
    wait_until(|| remote.snapshot().connection_error().is_some()).await;
    assert_eq!(remote.snapshot().snapshot().active[0].request_id, "r1");
    assert_eq!(remote.snapshot().snapshot().snapshot_at, snapshot_at);
    monitor.request_completed("r1", 200, Some(10), Some(5));
    failing.store(false, Ordering::SeqCst);
    wait_until(|| {
        remote.snapshot().connection_error().is_none()
            && remote.snapshot().snapshot().recent.len() == 1
    })
    .await;
    assert_eq!(
        remote.snapshot().snapshot().recent[0].output_tokens,
        Some(5)
    );
    drop(remote);
    tokio::time::sleep(Duration::from_millis(100)).await;
    let after_drop = requests.load(Ordering::SeqCst);
    tokio::time::sleep(Duration::from_millis(350)).await;
    assert_eq!(requests.load(Ordering::SeqCst), after_drop);
}

#[tokio::test]
async fn production_monitor_client_bypasses_outbound_proxy_environment() {
    fn snapshot_app(requests: Arc<AtomicUsize>) -> Router {
        Router::new().route(
            "/monitor",
            get(move || {
                requests.fetch_add(1, Ordering::SeqCst);
                let response = MonitorResponse::from(MonitorHandle::default().snapshot());
                async move { Json(response) }
            }),
        )
    }

    let target_requests = Arc::new(AtomicUsize::new(0));
    let response_gate = Arc::new(Notify::new());
    let target = serve(Router::new().route(
        "/monitor",
        get({
            let requests = target_requests.clone();
            let response_gate = response_gate.clone();
            move || {
                requests.fetch_add(1, Ordering::SeqCst);
                let response_gate = response_gate.clone();
                async move {
                    response_gate.notified().await;
                    Json(MonitorResponse::from(MonitorHandle::default().snapshot()))
                }
            }
        }),
    ))
    .await;
    let proxy_requests = Arc::new(AtomicUsize::new(0));
    let proxy = serve(snapshot_app(proxy_requests.clone())).await;
    let mut child = Command::new(env!("CARGO_BIN_EXE_duolane"))
        .args(["monitor", "--url", target.url.as_str()])
        .env("HTTP_PROXY", proxy.url.as_str())
        .env("http_proxy", proxy.url.as_str())
        .env("ALL_PROXY", proxy.url.as_str())
        .env("all_proxy", proxy.url.as_str())
        .env_remove("NO_PROXY")
        .env_remove("no_proxy")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();

    wait_until(|| target_requests.load(Ordering::SeqCst) > 0).await;
    assert_eq!(proxy_requests.load(Ordering::SeqCst), 0);

    let _ = child.kill();
    let _ = child.wait();
    response_gate.notify_waiters();
}

#[tokio::test]
async fn incompatible_protocol_and_disabled_collection_report_attach_errors() {
    let incompatible = serve(Router::new().route(
        "/monitor",
        get(|| async {
            let snapshot = MonitorResponse {
                version: PROTOCOL_VERSION + 1,
                snapshot: MonitorHandle::default().snapshot().into(),
            };
            Json(snapshot)
        }),
    ))
    .await;
    let error = RemoteMonitor::connect(client(), incompatible.url.clone())
        .await
        .err()
        .unwrap();
    assert!(format!("{error:#}").contains("unsupported monitor protocol"));
    let disabled = serve(app(None)).await;
    let error = RemoteMonitor::connect(client(), disabled.url.clone())
        .await
        .err()
        .unwrap();
    assert!(format!("{error:#}").contains("404"));
}

#[cfg(unix)]
fn set_size(terminal: &std::fs::File) {
    let size = rustix::termios::Winsize {
        ws_row: 40,
        ws_col: 120,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    rustix::termios::tcsetwinsize(terminal, size).unwrap();
}

#[cfg(unix)]
fn modes(terminal: &std::fs::File) -> (libc::tcflag_t, libc::tcflag_t, libc::tcflag_t) {
    use std::os::fd::AsRawFd;
    unsafe {
        let mut modes: libc::termios = std::mem::zeroed();
        assert!(libc::tcgetattr(terminal.as_raw_fd(), &mut modes) == 0);
        (modes.c_iflag, modes.c_oflag, modes.c_lflag)
    }
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_shutdown_signal_restores_the_terminal_of_monitor_and_demo() {
    use std::io::Read;
    use std::os::fd::FromRawFd;
    const WATCHDOG: Duration = Duration::from_secs(60);
    let server = serve(app(Some(MonitorHandle::default()))).await;
    let root = tempfile::tempdir().unwrap();
    for args in [&["demo"][..], &["monitor", "--url", server.url.as_str()]] {
        for signal in [libc::SIGTERM, libc::SIGHUP] {
            let (mut master, mut slave) = (-1, -1);
            let opened = unsafe {
                libc::openpty(
                    &mut master,
                    &mut slave,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                )
            };
            assert!(opened == 0);
            let (mut master, slave) = unsafe {
                assert!(libc::fcntl(master, libc::F_SETFD, libc::FD_CLOEXEC) == 0);
                assert!(libc::fcntl(slave, libc::F_SETFD, libc::FD_CLOEXEC) == 0);
                (
                    std::fs::File::from_raw_fd(master),
                    std::fs::File::from_raw_fd(slave),
                )
            };
            set_size(&slave);
            let before = modes(&slave);
            let end = || Stdio::from(slave.try_clone().unwrap());
            let mut child = Command::new(env!("CARGO_BIN_EXE_duolane"))
                .args(args)
                .env_clear()
                .env("HOME", root.path())
                .env("DUOLANE_CONFIG_DIR", root.path().join("config"))
                .env("DUOLANE_STATE_DIR", root.path().join("state"))
                .env("TERM", "xterm-256color")
                .stdin(end())
                .stdout(end())
                .stderr(end())
                .spawn()
                .unwrap();
            let (send, chunks) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let mut buffer = [0; 8192];
                while let Ok(count @ 1..) = master.read(&mut buffer) {
                    if send.send(buffer[..count].to_vec()).is_err() {
                        break;
                    }
                }
            });
            let mut seen = Vec::new();
            let has = |seen: &[u8], text: &str| {
                seen.windows(text.len())
                    .any(|window| window == text.as_bytes())
            };
            while !(has(&seen, "\x1b[?2004h") && has(&seen, "duolane")) {
                seen.extend(chunks.recv_timeout(WATCHDOG).unwrap());
            }
            assert!(modes(&slave) != before);
            assert!(unsafe { libc::kill(child.id() as i32, signal) } == 0);
            let started = std::time::Instant::now();
            while child.try_wait().unwrap().is_none() && started.elapsed() < WATCHDOG {
                std::thread::sleep(Duration::from_millis(10));
            }
            let _ = child.kill();
            let status = child.wait().unwrap();
            let after = modes(&slave);
            while !has(&seen, "\x1b[?1049l") {
                match chunks.recv_timeout(Duration::from_secs(5)) {
                    Ok(chunk) => seen.extend(chunk),
                    Err(_) => break,
                }
            }
            assert!(status.success(), "{} {signal}", args[0]);
            assert!(after == before, "{} {signal}", args[0]);
            for off in ["\x1b[?2004l", "\x1b[?1000l", "\x1b[?1049l"] {
                assert!(has(&seen, off), "{} {signal}", args[0]);
            }
        }
    }
}
