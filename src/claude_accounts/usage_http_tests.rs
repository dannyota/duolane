use super::*;

#[test]
fn parses_valid_windows_and_rejects_duplicate_fields() {
    let now: jiff::Timestamp = "2026-12-05T00:00:00Z".parse().unwrap();
    let Ok(HttpUsage::Usage(result)) = parse_usage(br#"{"five_hour":{"utilization":12.9,"resets_at":"2026-12-05T01:00:00Z"},"seven_day":{"utilization":0,"resets_at":null}}"#, now) else {
        panic!("expected usage result");
    };
    assert!(!result.no_limits());
    assert_eq!(result.five_hour.unwrap().used_percent, 12);
    assert_eq!(result.seven_day.unwrap().resets_at, None);
    assert!(
        parse_usage(
            br#"{"five_hour":{"utilization":0,"utilization":1,"resets_at":null}}"#,
            now
        )
        .is_err()
    );
}

#[test]
fn rejects_hostile_windows_and_duplicate_keys() {
    let now: Timestamp = "2026-12-05T00:00:00Z".parse().unwrap();
    for body in [
        r#"{"five_hour":{"utilization":1,"resets_at":null}}"#,
        r#"{"five_hour":{"utilization":101,"resets_at":null}}"#,
        r#"{"five_hour":{"utilization":1,"resets_at":"2026-12-05T05:00:01Z"}}"#,
        r#"{"five_hour":{"utilization":1,"resets_at":"2026-12-05T00:00:00Z"}}"#,
        r#"{"five_hour":null,"five_hour":{"utilization":0,"resets_at":null}}"#,
        r#"{"five_hour":{"utilization":null,"utilization":0,"resets_at":null}}"#,
    ] {
        assert!(parse_usage(body.as_bytes(), now).is_err());
    }
    let partial = br#"{"five_hour":{"utilization":"bad","resets_at":null},"seven_day":{"utilization":0,"resets_at":null},"extra":1}"#;
    let Ok(HttpUsage::Usage(usage)) = parse_usage(partial, now) else {
        panic!("expected usage result");
    };
    assert!(usage.five_hour.is_none());
    assert!(usage.seven_day.is_some());
}

#[test]
fn accepts_exhausted_windows_without_reset() {
    let now: Timestamp = "2026-12-05T00:00:00Z".parse().unwrap();
    let Ok(HttpUsage::Usage(usage)) = parse_usage(br#"{"five_hour":{"utilization":100,"resets_at":null},"seven_day":{"utilization":100,"resets_at":null}}"#, now) else {
        panic!("expected usage result");
    };
    assert_eq!(
        usage.five_hour.unwrap(),
        LiveWindow {
            used_percent: 100,
            resets_at: None
        }
    );
    assert_eq!(
        usage.seven_day.unwrap(),
        LiveWindow {
            used_percent: 100,
            resets_at: None
        }
    );
}

#[test]
fn parses_no_limits_and_fallback_and_rejects_error_invalid_and_204() {
    let now: Timestamp = "2026-12-08T00:00:00Z".parse().unwrap();
    let Ok(HttpUsage::Usage(usage)) = parse_usage(br#"{"five_hour":null,"seven_day":null}"#, now)
    else {
        panic!("expected no-limits usage result");
    };
    assert!(usage.no_limits());
    assert!(usage.five_hour.is_none());
    assert!(usage.seven_day.is_none());
    for body in [r#"{}"#, r#"{"five_hour":null}"#] {
        assert_eq!(parse_usage(body.as_bytes(), now), Ok(HttpUsage::Fallback));
    }
    for body in [
        r#"{"error":{},"five_hour":null,"seven_day":null}"#,
        r#"{"type":"error","five_hour":null,"seven_day":null}"#,
        r#"{"type":"ok","type":"ok","five_hour":null,"seven_day":null}"#,
        r#"{"error":{}}"#,
        r#"{"five_hour":null,"seven_day":"x"}"#,
        r#"[]"#,
    ] {
        assert_eq!(
            parse_usage(body.as_bytes(), now).err(),
            Some(LiveFailure::NotAvailable)
        );
    }
    for (status, body, expected) in [
        (200, r#"{"five_hour":null,"seven_day":null}"#, Some(true)),
        (200, r#"{}"#, Some(false)),
        (204, "", None),
    ] {
        let listener = listener();
        let url = endpoint(&listener);
        let server = thread::spawn(move || {
            let (mut stream, _) = request(&listener);
            write!(
                stream,
                "HTTP/1.1 {status} test\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
            listener
        });
        let result = fetch_at(
            "toy-token",
            &AtomicBool::new(false),
            &url,
            Duration::from_secs(5),
        );
        match expected {
            None => assert_eq!(result.err(), Some(LiveFailure::NotAvailable)),
            Some(true) => {
                let Ok(HttpUsage::Usage(usage)) = result else {
                    panic!("expected no-limits usage result");
                };
                assert!(usage.no_limits());
            }
            Some(false) => assert_eq!(result, Ok(HttpUsage::Fallback)),
        }
        no_more_requests(&server.join().unwrap());
    }
}

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::Arc;
use std::thread;

fn listener() -> TcpListener {
    TcpListener::bind("127.0.0.1:0").unwrap()
}

fn endpoint(listener: &TcpListener) -> String {
    format!("http://{}/api/oauth/usage", listener.local_addr().unwrap())
}

fn request(listener: &TcpListener) -> (std::net::TcpStream, Vec<u8>) {
    let (mut stream, _) = listener.accept().unwrap();
    stream
        .set_read_timeout(Some(crate::test_watchdog::TEST_WATCHDOG))
        .unwrap();
    let mut request = Vec::new();
    let mut buf = [0; 1024];
    while !request.ends_with(b"\r\n\r\n") {
        let n = stream.read(&mut buf).unwrap();
        assert!(n > 0 && request.len() + n < 8192);
        request.extend_from_slice(&buf[..n]);
    }
    (stream, request)
}

fn no_more_requests(listener: &TcpListener) {
    listener.set_nonblocking(true).unwrap();
    assert!(
        matches!(listener.accept(), Err(error) if error.kind() == std::io::ErrorKind::WouldBlock)
    );
}

#[test]
fn sends_required_headers_and_does_not_follow_errors() {
    for status in [200, 401, 429, 302] {
        let listener = listener();
        let url = endpoint(&listener);
        let server = thread::spawn(move || {
            let (mut stream, request) = request(&listener);
            let request = String::from_utf8(request).unwrap().to_ascii_lowercase();
            assert!(request.starts_with("get /api/oauth/usage http/1.1\r\n"));
            for header in [
                "authorization: bearer toy-token\r\n",
                "anthropic-beta: oauth-2025-04-20\r\n",
                "content-type: application/json\r\n",
                "accept: application/json\r\n",
                "user-agent: duolane\r\n",
            ] {
                assert!(request.contains(header));
            }
            assert!(!request.contains("accept-encoding:"));
            let body = r#"{"five_hour":{"utilization":0,"resets_at":null}}"#;
            write!(stream, "HTTP/1.1 {status} test\r\nRetry-After: 90\r\nContent-Length: {}\r\nLocation: /redirect\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            listener
        });
        let result = fetch_at(
            "toy-token",
            &AtomicBool::new(false),
            &url,
            Duration::from_secs(5),
        );
        match status {
            200 => assert!(matches!(result, Ok(HttpUsage::Usage(_)))),
            401 => assert!(matches!(result, Ok(HttpUsage::Unauthorized))),
            429 => assert_eq!(
                result.err(),
                Some(LiveFailure::CheckThrottled(Some(Duration::from_secs(90))))
            ),
            _ => assert!(matches!(result, Err(LiveFailure::NotAvailable))),
        }
        no_more_requests(&server.join().unwrap());
    }
    assert_eq!(URL, "https://api.anthropic.com/api/oauth/usage");
}

#[test]
fn preserves_confirmed_rejection_reset() {
    let now: Timestamp = "2026-12-05T00:00:00Z".parse().unwrap();
    let reset: Timestamp = "2026-12-05T01:00:00Z".parse().unwrap();
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert(
        "anthropic-ratelimit-unified-status",
        "rejected".parse().unwrap(),
    );
    headers.insert(
        "anthropic-ratelimit-unified-representative-claim",
        "five_hour".parse().unwrap(),
    );
    headers.insert(
        "anthropic-ratelimit-unified-reset",
        reset.as_second().to_string().parse().unwrap(),
    );
    let result = rejected_usage(&headers, now).unwrap();
    assert_eq!(result.five_hour.unwrap().resets_at, Some(reset));
    assert!(result.seven_day.is_none());
}

#[test]
fn rejects_invalid_subscription_reset_headers() {
    let listener = listener();
    let url = endpoint(&listener);
    let server = thread::spawn(move || {
        let (mut stream, _) = request(&listener);
        write!(stream, "HTTP/1.1 429 Too Many Requests\r\nanthropic-ratelimit-unified-5h-status: rejected\r\nanthropic-ratelimit-unified-5h-reset: invalid\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
        listener
    });
    assert!(matches!(
        fetch_at(
            "toy-token",
            &AtomicBool::new(false),
            &url,
            Duration::from_secs(5)
        ),
        Err(LiveFailure::NotAvailable)
    ));
    no_more_requests(&server.join().unwrap());
}

#[test]
fn recognizes_only_window_specific_subscription_rejections() {
    for (headers, expected) in [
        (
            "anthropic-ratelimit-unified-status: rejected\r\nanthropic-ratelimit-unified-representative-claim: five_hour\r\n",
            Some(true),
        ),
        (
            "anthropic-ratelimit-unified-7d-status: rejected\r\n",
            Some(false),
        ),
        ("anthropic-ratelimit-unified-status: rejected\r\n", None),
        (
            "anthropic-ratelimit-unified-status: rejected\r\nanthropic-ratelimit-unified-representative-claim: overage\r\n",
            None,
        ),
    ] {
        let listener = listener();
        let url = endpoint(&listener);
        let server = thread::spawn(move || {
            let (mut stream, _) = request(&listener);
            write!(stream, "HTTP/1.1 429 Too Many Requests\r\nretry-after: 90\r\n{headers}Content-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
            listener
        });
        let result = fetch_at(
            "toy-token",
            &AtomicBool::new(false),
            &url,
            Duration::from_secs(5),
        );
        match expected {
            Some(five) => {
                let Ok(HttpUsage::Usage(usage)) = result else {
                    panic!("expected quota reading")
                };
                let window = if five {
                    usage.five_hour
                } else {
                    usage.seven_day
                }
                .unwrap();
                assert_eq!(window.used_percent, 100);
                assert_eq!(window.resets_at, None);
                assert!(
                    if five {
                        usage.seven_day
                    } else {
                        usage.five_hour
                    }
                    .is_none()
                );
            }
            None => assert_eq!(
                result.err(),
                Some(LiveFailure::CheckThrottled(Some(Duration::from_secs(90))))
            ),
        }
        no_more_requests(&server.join().unwrap());
    }
}

#[test]
fn enforces_response_size_limit() {
    for size in [LIMIT, LIMIT + 1] {
        let listener = listener();
        let url = endpoint(&listener);
        let server = thread::spawn(move || {
            let (mut stream, _) = request(&listener);
            let mut body = br#"{"five_hour":{"utilization":0,"resets_at":null}}"#.to_vec();
            body.resize(size, b' ');
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {size}\r\nConnection: close\r\n\r\n"
            )
            .unwrap();
            let _ = stream.write_all(&body);
            listener
        });
        let result = fetch_at(
            "toy-token",
            &AtomicBool::new(false),
            &url,
            Duration::from_secs(5),
        );
        assert_eq!(matches!(result, Ok(HttpUsage::Usage(_))), size == LIMIT);
        no_more_requests(&server.join().unwrap());
    }
}

#[test]
fn rejects_compressed_response_without_decompressing_it() {
    let listener = listener();
    let url = endpoint(&listener);
    let server = thread::spawn(move || {
        let (mut stream, _) = request(&listener);
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        encoder
            .write_all(br#"{"five_hour":{"utilization":0,"resets_at":null}}"#)
            .unwrap();
        let body = encoder.finish().unwrap();
        write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Encoding: gzip\r\nConnection: close\r\n\r\n", body.len()).unwrap();
        stream.write_all(&body).unwrap();
        listener
    });
    let result = fetch_at(
        "toy-token",
        &AtomicBool::new(false),
        &url,
        Duration::from_secs(5),
    );
    assert!(matches!(result, Err(LiveFailure::NotAvailable)));
    no_more_requests(&server.join().unwrap());
}

#[tokio::test(start_paused = true)]
async fn cancels_or_times_out_without_retry() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let (release_clock, clock_held) = std::sync::mpsc::channel::<()>();
    let clock_guard = tokio::task::spawn_blocking(move || {
        let _ = clock_held.recv();
    });
    let (finished, finished_rx) = std::sync::mpsc::channel::<()>();
    let (expired_tx, expired) = tokio::sync::oneshot::channel::<()>();
    let watchdog = thread::spawn(move || {
        if matches!(
            finished_rx.recv_timeout(crate::test_watchdog::TEST_WATCHDOG),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout)
        ) {
            let _ = expired_tx.send(());
        }
    });
    let exercise = async {
        for cancel_case in [true, false] {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("http://{}/api/oauth/usage", listener.local_addr().unwrap());
            let cancel = Arc::new(AtomicBool::new(false));
            let worker_cancel = Arc::clone(&cancel);
            let worker = tokio::spawn(async move {
                fetch_async("toy-token", &worker_cancel, &url, Duration::from_secs(10)).await
            });
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            let mut buf = [0; 1024];
            while !request.ends_with(b"\r\n\r\n") {
                let n = stream.read(&mut buf).await.unwrap();
                assert!(n > 0 && request.len() + n < 8192);
                request.extend_from_slice(&buf[..n]);
            }
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 20\r\n\r\n{")
                .await
                .unwrap();
            if cancel_case {
                cancel.store(true, Ordering::Relaxed);
                tokio::time::advance(Duration::from_millis(50)).await;
            } else {
                tokio::time::advance(Duration::from_secs(10)).await;
            }
            let result = worker.await.unwrap();
            if cancel_case {
                assert!(matches!(result, Err(LiveFailure::NotAvailable)));
            } else {
                assert!(matches!(result, Err(LiveFailure::TimedOut)));
            }
            assert!(
                matches!(socket2::SockRef::from(&listener).accept(), Err(error) if error.kind() == std::io::ErrorKind::WouldBlock)
            );
        }
    };
    tokio::select! {
        () = exercise => (),
        _ = expired => panic!("test step did not finish before the watchdog"),
    }
    drop(finished);
    watchdog.join().unwrap();
    drop(release_clock);
    clock_guard.await.unwrap();
}

struct ControlledDns {
    address: Option<std::net::SocketAddr>,
    started: std::sync::mpsc::Sender<()>,
}

impl reqwest::dns::Resolve for ControlledDns {
    fn resolve(&self, _name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let address = self.address;
        let started = self.started.clone();
        Box::pin(async move {
            let _ = started.send(());
            match address {
                Some(address) => Ok(Box::new(std::iter::once(address)) as reqwest::dns::Addrs),
                None => std::future::pending().await,
            }
        })
    }
}

#[test]
fn dns_timeout_and_cancellation_finish_after_runtime_teardown() {
    for cancel_case in [false, true] {
        let (started, started_rx) = std::sync::mpsc::channel();
        let (finished, finished_rx) = std::sync::mpsc::channel();
        let (advance, advance_rx) = tokio::sync::oneshot::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = Arc::clone(&cancel);
        let worker = thread::spawn(move || {
            let resolver = Arc::new(ControlledDns {
                address: None,
                started,
            });
            let result = fetch_at_with_clock(
                "toy-token",
                &worker_cancel,
                "http://usage.test/",
                Duration::from_secs(10),
                resolver,
                advance_rx,
            );
            finished.send(result).unwrap();
        });
        started_rx
            .recv_timeout(crate::test_watchdog::TEST_WATCHDOG)
            .unwrap();
        if cancel_case {
            cancel.store(true, Ordering::Relaxed);
        }
        advance
            .send(if cancel_case {
                Duration::from_secs(1)
            } else {
                Duration::from_secs(10)
            })
            .unwrap();
        let result = finished_rx
            .recv_timeout(crate::test_watchdog::TEST_WATCHDOG)
            .unwrap_or_else(|_| panic!("fetch did not finish: cancel_case={cancel_case}"));
        if cancel_case {
            assert!(matches!(result, Err(LiveFailure::NotAvailable)));
        } else {
            assert!(matches!(result, Err(LiveFailure::TimedOut)));
        }
        worker.join().unwrap();
    }
}

#[test]
fn resolves_hostname_and_fetches_loopback_response() {
    let listener = listener();
    let address = listener.local_addr().unwrap();
    let server = thread::spawn(move || {
        let (mut stream, _) = request(&listener);
        let body = r#"{"five_hour":{"utilization":0,"resets_at":null}}"#;
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        listener
    });
    let (started, _) = std::sync::mpsc::channel();
    let resolver = Arc::new(ControlledDns {
        address: Some(address),
        started,
    });
    let url = format!("http://usage.test:{}/", address.port());
    let result = fetch_at_with_resolver(
        "toy-token",
        &AtomicBool::new(false),
        &url,
        Duration::from_secs(5),
        resolver,
    );
    assert!(matches!(result, Ok(HttpUsage::Usage(_))));
    no_more_requests(&server.join().unwrap());
}

#[test]
fn forbidden_returns_access_disabled_without_reading_body_and_404_stays_not_available() {
    let forbidden = listener();
    let url = endpoint(&forbidden);
    let (done_tx, done_rx) = std::sync::mpsc::channel();
    let server = thread::spawn(move || {
        let (mut stream, _) = request(&forbidden);
        write!(
            stream,
            "HTTP/1.1 403 Forbidden\r\nContent-Length: 131072\r\n\r\n"
        )
        .unwrap();
        let _ = done_rx.recv_timeout(crate::test_watchdog::TEST_WATCHDOG);
        drop(stream);
        forbidden
    });
    let result = fetch_at(
        "toy-token",
        &AtomicBool::new(false),
        &url,
        Duration::from_secs(5),
    );
    let _ = done_tx.send(());
    assert_eq!(result.err(), Some(LiveFailure::AccessDisabled));
    no_more_requests(&server.join().unwrap());

    let not_found = listener();
    let url = endpoint(&not_found);
    let server = thread::spawn(move || {
        let (mut stream, _) = request(&not_found);
        let body = r#"{"error":"not_found"}"#;
        write!(
            stream,
            "HTTP/1.1 404 Not Found\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        not_found
    });
    let result = fetch_at(
        "toy-token",
        &AtomicBool::new(false),
        &url,
        Duration::from_secs(5),
    );
    assert_eq!(result.err(), Some(LiveFailure::NotAvailable));
    no_more_requests(&server.join().unwrap());
}

pub(super) async fn hold_clock(
    advance: tokio::sync::oneshot::Receiver<Duration>,
) -> std::sync::mpsc::Sender<()> {
    tokio::time::pause();
    let (release, held) = std::sync::mpsc::channel::<()>();
    let (started, ready) = tokio::sync::oneshot::channel();
    tokio::task::spawn_blocking(move || {
        let _ = started.send(());
        let _ = held.recv();
    });
    ready.await.unwrap();
    tokio::spawn(async move {
        if let Ok(duration) = advance.await {
            tokio::time::advance(duration).await;
        }
    });
    release
}

#[test]
fn a_429_without_a_window_reports_a_single_valid_retry_after() {
    let cases: [(&[&str], Option<u64>); 6] = [
        (&["90"], Some(90)),
        (&["86400"], Some(3600)),
        (&[], None),
        (&["+5"], None),
        (&["Wed, 21 Oct 2026 07:28:00 GMT"], None),
        (&["5", "5"], None),
    ];
    for (values, seconds) in cases {
        let mut headers = reqwest::header::HeaderMap::new();
        for value in values {
            headers.append("retry-after", value.parse().unwrap());
        }
        assert_eq!(
            rejected_usage(&headers, Timestamp::now()),
            Err(LiveFailure::CheckThrottled(
                seconds.map(Duration::from_secs)
            )),
            "{values:?}"
        );
    }
}
