use super::*;
use std::sync::Mutex;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;

static WAITING: Mutex<Option<oneshot::Sender<Duration>>> = Mutex::new(None);

pub(super) fn waiting(wait: Duration) {
    if let Some(started) = WAITING.lock().unwrap().take() {
        let _ = started.send(wait);
    }
}

const TICK: Duration = Duration::from_millis(1);

async fn bounded<T>(future: impl Future<Output = T>) -> T {
    let (done, finished) = std::sync::mpsc::channel::<()>();
    let (expire, expired) = oneshot::channel::<()>();
    std::thread::spawn(move || {
        if matches!(
            finished.recv_timeout(crate::test_watchdog::TEST_WATCHDOG),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout)
        ) {
            let _ = expire.send(());
        }
    });
    let result = tokio::select! {
        result = future => result,
        _ = expired => panic!("test step did not finish before the watchdog"),
    };
    drop(done);
    result
}

async fn answer(listener: &TcpListener, status: &str, headers: &str, body: &str) -> TcpStream {
    let (mut stream, _) = listener.accept().await.unwrap();
    let mut request = Vec::new();
    let mut buffer = [0; 1024];
    while !request.ends_with(b"\r\n\r\n") {
        let read = stream.read(&mut buffer).await.unwrap();
        assert!(read > 0 && request.len() + read < 8192);
        request.extend_from_slice(&buffer[..read]);
    }
    let response = format!(
        "HTTP/1.1 {status}\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(response.as_bytes()).await.unwrap();
    stream
}

fn no_queued_request(listener: &TcpListener) {
    assert!(matches!(
        socket2::SockRef::from(listener).accept(),
        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock
    ));
}

struct Attempt {
    listener: TcpListener,
    cancel: Arc<AtomicBool>,
    waiting: oneshot::Receiver<Duration>,
    worker: tokio::task::JoinHandle<Result<HttpUsage, LiveFailure>>,
}

async fn attempt() -> Attempt {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/api/oauth/usage", listener.local_addr().unwrap());
    let cancel = Arc::new(AtomicBool::new(false));
    let worker_cancel = cancel.clone();
    let (started, waiting) = oneshot::channel();
    *WAITING.lock().unwrap() = Some(started);
    let worker = tokio::spawn(async move {
        fetch_async("toy-token", &worker_cancel, &url, Duration::from_secs(10)).await
    });
    Attempt {
        listener,
        cancel,
        waiting,
        worker,
    }
}

const REFUSED: &str = "429 Too Many Requests";
const USAGE: &str = r#"{"five_hour":{"utilization":0,"resets_at":null}}"#;

#[tokio::test]
async fn a_short_refusal_is_asked_again_after_its_wait() {
    let (_advance, held) = oneshot::channel();
    let _clock = super::tests::hold_clock(held).await;
    for (header, seconds) in [
        ("", 1),
        ("retry-after: 0\r\n", 1),
        ("retry-after: 5\r\n", 5),
    ] {
        let attempt = attempt().await;
        bounded(async {
            answer(&attempt.listener, REFUSED, header, "").await;
            let wait = attempt.waiting.await.unwrap();
            assert_eq!(wait, Duration::from_secs(seconds));
            tokio::time::advance(wait + TICK).await;
            answer(&attempt.listener, "200 OK", "", USAGE).await;
            assert!(matches!(
                attempt.worker.await.unwrap(),
                Ok(HttpUsage::Usage(_))
            ));
        })
        .await;
        no_queued_request(&attempt.listener);
    }
}

#[tokio::test]
async fn the_second_answer_is_never_asked_again() {
    let (_advance, held) = oneshot::channel();
    let _clock = super::tests::hold_clock(held).await;
    for (header, expected) in [("", None), ("retry-after: 2\r\n", Some(2))] {
        let attempt = attempt().await;
        let result = bounded(async {
            answer(&attempt.listener, REFUSED, "", "").await;
            tokio::time::advance(attempt.waiting.await.unwrap() + TICK).await;
            answer(&attempt.listener, REFUSED, header, "").await;
            attempt.worker.await.unwrap()
        })
        .await;
        assert_eq!(
            result,
            Err(LiveFailure::CheckThrottled(
                expected.map(Duration::from_secs)
            ))
        );
        no_queued_request(&attempt.listener);
    }
}

#[tokio::test]
async fn cancellation_ends_the_wait() {
    let (_advance, held) = oneshot::channel();
    let _clock = super::tests::hold_clock(held).await;
    let attempt = attempt().await;
    let result = bounded(async {
        answer(&attempt.listener, REFUSED, "retry-after: 5\r\n", "").await;
        attempt.waiting.await.unwrap();
        attempt.cancel.store(true, Ordering::Relaxed);
        tokio::time::advance(Duration::from_millis(50) + TICK).await;
        attempt.worker.await.unwrap()
    })
    .await;
    assert_eq!(result, Err(LiveFailure::NotAvailable));
    no_queued_request(&attempt.listener);
}

#[tokio::test]
async fn a_long_repeated_or_malformed_retry_after_is_not_asked_again() {
    for (header, expected) in [
        ("retry-after: 6\r\n", Some(6)),
        ("retry-after: 1\r\nretry-after: 1\r\n", None),
        ("retry-after: soon\r\n", None),
    ] {
        let attempt = attempt().await;
        let result = bounded(async {
            answer(&attempt.listener, REFUSED, header, "").await;
            attempt.worker.await.unwrap()
        })
        .await;
        assert_eq!(
            result,
            Err(LiveFailure::CheckThrottled(
                expected.map(Duration::from_secs)
            )),
            "{header:?}"
        );
        no_queued_request(&attempt.listener);
    }
}
