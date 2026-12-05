use futures_util::{SinkExt, StreamExt};
use tokio::io::AsyncReadExt;

use crate::provider::RequestContext;
use crate::request_identity::ConversationIdentity;

use super::auth::token_store::StoredAuth;
use super::client::*;
use super::translate::reasoning_signature::ReasoningAccount;
use super::translate::request::ResponsesRequest;

pub(super) fn test_continuation(
    owner: Option<ConversationIdentity>,
    turn_id: Option<u64>,
    previous_response_id: Option<&str>,
    origin_socket_id: Option<u64>,
    disabled_reason: Option<&str>,
) -> super::continuation::ContinuationReservation {
    super::continuation::ContinuationReservation::new(
        super::continuation::ContinuationCandidate {
            turn_id,
            previous_response_id: previous_response_id.map(str::to_string),
            input_delta: None,
            input_delta_count: 1,
            disabled_reason: disabled_reason.map(str::to_string),
        },
        owner,
        origin_socket_id,
    )
}

pub(super) fn http_test_auth() -> StoredAuth {
    StoredAuth {
        access: "test".into(),
        refresh: String::new(),
        account_id: Some("acct".into()),
        expires: u64::MAX,
    }
}

pub(super) fn http_test_context() -> RequestContext {
    RequestContext {
        recovery_budget: Default::default(),
        req_id: "http-body-test".into(),
        session_id: None,
        traffic: None,
        monitor: None,
        passthrough: None,
    }
}

pub(super) const TEST_TIMEOUT_MS: u64 = 5_000;
const TEST_WATCHDOG: std::time::Duration = std::time::Duration::from_secs(10);

pub(super) fn http_test_client(base_url: String) -> CodexHttpClient {
    CodexHttpClient::new_for_test(
        crate::tls::client_builder().no_proxy().build().unwrap(),
        base_url,
        TEST_TIMEOUT_MS,
        TEST_TIMEOUT_MS,
    )
}

async fn within_wall_time<F: std::future::Future>(
    limit: std::time::Duration,
    future: F,
) -> Option<F::Output> {
    let (_finished, finished) = std::sync::mpsc::channel::<()>();
    let (expire, expired) = tokio::sync::oneshot::channel::<()>();
    std::thread::spawn(move || {
        if let Err(std::sync::mpsc::RecvTimeoutError::Timeout) = finished.recv_timeout(limit) {
            let _ = expire.send(());
        }
    });
    tokio::select! {
        biased;
        output = future => Some(output),
        Ok(()) = expired => None,
    }
}

pub(super) async fn watchdog<F: std::future::Future>(future: F) -> F::Output {
    within_wall_time(TEST_WATCHDOG, future)
        .await
        .expect("test step did not finish before the watchdog")
}

fn mock_output<T>(joined: Result<T, tokio::task::JoinError>) -> T {
    match joined {
        Ok(output) => output,
        Err(error) if error.is_panic() => std::panic::resume_unwind(error.into_panic()),
        Err(error) => panic!("mock task was cancelled: {error}"),
    }
}

pub(super) async fn join_mock<T>(mut mock: tokio::task::JoinHandle<T>) -> T {
    match within_wall_time(TEST_WATCHDOG, &mut mock).await {
        Some(joined) => mock_output(joined),
        None => {
            mock.abort();
            panic!("mock did not finish before the watchdog");
        }
    }
}

pub(super) async fn against_mock<T, O>(
    mut mock: tokio::task::JoinHandle<T>,
    client: impl std::future::Future<Output = O>,
) -> (O, T) {
    let abort = mock.abort_handle();
    let exchange = async move {
        let mut client = std::pin::pin!(client);
        tokio::select! {
            biased;
            joined = &mut mock => {
                let output = mock_output(joined);
                (client.await, output)
            }
            result = &mut client => (result, mock_output(mock.await)),
        }
    };
    match within_wall_time(TEST_WATCHDOG, exchange).await {
        Some(pair) => pair,
        None => {
            abort.abort();
            panic!("client and mock exchange did not finish before the watchdog");
        }
    }
}

pub(super) fn assert_no_queued_connection(listener: &tokio::net::TcpListener) {
    match socket2::SockRef::from(listener).accept() {
        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {}
        Ok(_) => panic!("the client opened an unexpected connection"),
        Err(error) => panic!("listener check failed: {error}"),
    }
}

pub(super) async fn until(mut ready: impl FnMut() -> bool) {
    while !ready() {
        tokio::task::yield_now().await;
    }
}

pub(super) struct PausedClockHold {
    _release: std::sync::mpsc::Sender<()>,
}

pub(super) fn hold_paused_clock() -> PausedClockHold {
    let (release, held) = std::sync::mpsc::channel::<()>();
    drop(tokio::task::spawn_blocking(move || {
        let _ = held.recv();
    }));
    PausedClockHold { _release: release }
}

pub(super) async fn accept_until_stopped(
    listener: &tokio::net::TcpListener,
    stop: &mut tokio::sync::oneshot::Receiver<()>,
) -> Option<tokio::net::TcpStream> {
    tokio::select! {
        biased;
        accepted = listener.accept() => Some(accepted.unwrap().0),
        _ = stop => None,
    }
}

pub(super) fn buffered_test_request() -> ResponsesRequest {
    ResponsesRequest {
        access_programs: None,
        model: "gpt-5.6-sol".into(),
        instructions: None,
        input: vec![],
        tools: None,
        tool_choice: None,
        store: false,
        stream: true,
        parallel_tool_calls: true,
        include: None,
        client_metadata: None,
        service_tier: None,
        prompt_cache_key: None,
        text: super::translate::request::ResponsesText {
            verbosity: None,
            format: None,
        },
        reasoning: None,
        reasoning_account: ReasoningAccount::new(Some("acct")),
    }
}

pub(super) fn buffered_request_with_texts(texts: &[&str]) -> ResponsesRequest {
    let mut request = buffered_test_request();
    request.input = texts
        .iter()
        .map(
            |text| super::translate::request::ResponsesInputItem::Message {
                role: "user".to_string(),
                content: vec![super::translate::request::ResponsesContentPart::InputText {
                    text: (*text).to_string(),
                }],
            },
        )
        .collect();
    request
}

pub(super) async fn next_websocket_json(
    websocket: &mut tokio_tungstenite::WebSocketStream<tokio::net::TcpStream>,
) -> serde_json::Value {
    loop {
        match websocket.next().await {
            Some(Ok(tokio_tungstenite::tungstenite::Message::Ping(payload))) => {
                websocket
                    .send(tokio_tungstenite::tungstenite::Message::Pong(payload))
                    .await
                    .unwrap();
            }
            Some(Ok(tokio_tungstenite::tungstenite::Message::Text(text))) => {
                return serde_json::from_str(&text).unwrap();
            }
            other => panic!("unexpected WebSocket request frame: {other:?}"),
        }
    }
}

pub(super) async fn send_completed_websocket_response(
    websocket: &mut tokio_tungstenite::WebSocketStream<tokio::net::TcpStream>,
    response_id: &str,
) {
    websocket
        .send(tokio_tungstenite::tungstenite::Message::text(
            serde_json::json!({
                "type": "response.completed",
                "response": {
                    "id": response_id,
                    "status": "completed",
                    "output": []
                }
            })
            .to_string(),
        ))
        .await
        .unwrap();
}

pub(super) async fn send_nested_previous_response_missing(
    websocket: &mut tokio_tungstenite::WebSocketStream<tokio::net::TcpStream>,
) {
    websocket
        .send(tokio_tungstenite::tungstenite::Message::text(
            serde_json::json!({
                "type": "response.failed",
                "response": {
                    "status": "failed",
                    "error": {
                        "code": "previous_response_not_found",
                        "message": "Previous response not found"
                    }
                }
            })
            .to_string(),
        ))
        .await
        .unwrap();
}

pub(super) fn authenticated_http_test_client(base_url: String) -> CodexHttpClient {
    let client = http_test_client(base_url);
    client.auth_manager().set_test_auth(http_test_auth());
    client
}

pub(super) async fn read_http_request(stream: &mut (impl tokio::io::AsyncRead + Unpin)) -> Vec<u8> {
    let mut request = Vec::new();
    let mut chunk = [0_u8; 4096];
    loop {
        let read = stream.read(&mut chunk).await.unwrap();
        assert!(read > 0, "request ended before its body was complete");
        request.extend_from_slice(&chunk[..read]);
        let Some(header_end) = request.windows(4).position(|part| part == b"\r\n\r\n") else {
            continue;
        };
        let headers = String::from_utf8_lossy(&request[..header_end]);
        let content_length = headers
            .lines()
            .find_map(|line| {
                let (name, value) = line.split_once(':')?;
                name.eq_ignore_ascii_case("content-length")
                    .then(|| value.trim().parse::<usize>().ok())
                    .flatten()
            })
            .unwrap_or(0);
        if request.len() >= header_end + 4 + content_length {
            return request;
        }
    }
}

pub(super) fn loopback_tls() -> (tokio_rustls::TlsAcceptor, reqwest::Client) {
    let cert = rcgen::generate_simple_self_signed(vec!["127.0.0.1".to_string()]).unwrap();
    let key = rustls::pki_types::PrivatePkcs8KeyDer::from(cert.signing_key.serialize_der());
    let server_config = rustls::ServerConfig::builder_with_provider(
        rustls::crypto::ring::default_provider().into(),
    )
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_no_client_auth()
    .with_single_cert(vec![cert.cert.der().clone()], key.into())
    .unwrap();
    let client = crate::tls::client_builder()
        .no_proxy()
        .tls_certs_only([reqwest::Certificate::from_der(cert.cert.der()).unwrap()])
        .build()
        .unwrap();
    (
        tokio_rustls::TlsAcceptor::from(std::sync::Arc::new(server_config)),
        client,
    )
}

pub(super) fn assert_wire_json(request: &[u8], expected: &[u8], gzip: bool) -> Vec<u8> {
    use std::io::Read;

    let header_end = request
        .windows(4)
        .position(|part| part == b"\r\n\r\n")
        .unwrap();
    let headers = std::str::from_utf8(&request[..header_end]).unwrap();
    let encoding = headers
        .lines()
        .filter_map(|line| line.split_once(':'))
        .find_map(|(name, value)| {
            name.eq_ignore_ascii_case("content-encoding")
                .then(|| value.trim())
        });
    assert_eq!(encoding, gzip.then_some("gzip"));
    let body = &request[header_end + 4..];
    if gzip {
        let mut decoded = Vec::with_capacity(expected.len());
        flate2::read::GzDecoder::new(body)
            .read_to_end(&mut decoded)
            .unwrap();
        assert!(decoded == expected, "decoded JSON changed");
    } else {
        assert!(body == expected, "raw JSON changed");
    }
    body.to_vec()
}
