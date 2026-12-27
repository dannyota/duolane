#[path = "support/hermetic.rs"]
mod hermetic;

use std::os::unix::fs::PermissionsExt;
use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use axum::response::Response;
use duolane::anthropic::sse::parse_sse_events;
use duolane::config::AliasProvider;
use duolane::registry::Registry;
use duolane::server::app;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tower::util::ServiceExt;

struct EnvGuard {
    key: &'static str,
    previous: Option<std::ffi::OsString>,
}

impl EnvGuard {
    fn set(key: &'static str, value: impl AsRef<std::ffi::OsStr>) -> Self {
        let previous = std::env::var_os(key);
        unsafe { std::env::set_var(key, value) };
        Self { key, previous }
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        unsafe {
            match self.previous.take() {
                Some(value) => std::env::set_var(self.key, value),
                None => std::env::remove_var(self.key),
            }
        }
    }
}

async fn read_request(stream: &mut TcpStream) -> (String, Vec<u8>) {
    let mut request = Vec::new();
    let mut buffer = [0u8; 4096];
    loop {
        let read = stream.read(&mut buffer).await.unwrap();
        assert!(read > 0);
        request.extend_from_slice(&buffer[..read]);
        let Some(end) = request.windows(4).position(|part| part == b"\r\n\r\n") else {
            continue;
        };
        let head = String::from_utf8_lossy(&request[..end]).into_owned();
        let length = head
            .lines()
            .find_map(|line| {
                let (name, value) = line.split_once(':')?;
                name.eq_ignore_ascii_case("content-length")
                    .then(|| value.trim().parse::<usize>().ok())
                    .flatten()
            })
            .unwrap_or(0);
        if request.len() >= end + 4 + length {
            return (head, request[end + 4..].to_vec());
        }
    }
}

async fn write_response(stream: &mut TcpStream, status: &str, body: &[u8], kind: &str) {
    let head = format!(
        "HTTP/1.1 {status}\r\ncontent-type: {kind}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes()).await.unwrap();
    stream.write_all(body).await.unwrap();
    let _ = stream.shutdown().await;
}

fn sse(events: &[Value]) -> Vec<u8> {
    let mut body = String::new();
    for event in events {
        body.push_str("data: ");
        body.push_str(&serde_json::to_string(event).unwrap());
        body.push_str("\n\n");
    }
    body.into_bytes()
}

#[tokio::test]
async fn gemini_route_answers_messages_and_count_tokens_end_to_end() {
    let home = std::env::var_os("HOME").unwrap();
    let cli_dir = std::path::PathBuf::from(&home)
        .join(".gemini")
        .join("antigravity-cli");
    std::fs::create_dir_all(&cli_dir).unwrap();
    for dir in [
        std::path::PathBuf::from(&home).join(".gemini"),
        cli_dir.clone(),
    ] {
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let expiry = (time::OffsetDateTime::now_utc() + time::Duration::hours(1))
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap();
    let login_path = cli_dir.join("antigravity-oauth-token");
    std::fs::write(
        &login_path,
        serde_json::json!({
            "token": {"access_token": "toy-access", "expiry": expiry},
            "auth_method": "consumer"
        })
        .to_string(),
    )
    .unwrap();
    std::fs::set_permissions(&login_path, std::fs::Permissions::from_mode(0o600)).unwrap();

    let captured = Arc::new(Mutex::new(Vec::new()));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let sink = captured.clone();
    let server = tokio::spawn(async move {
        for index in 0..2 {
            let (mut stream, _) = listener.accept().await.unwrap();
            let (head, body) = read_request(&mut stream).await;
            sink.lock()
                .unwrap()
                .push((head.lines().next().unwrap_or("").to_string(), body));
            if index == 0 {
                write_response(
                    &mut stream,
                    "200 OK",
                    br#"{"cloudaicompanionProject":"proj-1"}"#,
                    "application/json",
                )
                .await;
            } else {
                let body = sse(&[
                    json!({
                        "response": {"candidates": [{"content": {"parts": [{"text": "hello"}]}}]},
                        "traceId": "trace-1"
                    }),
                    json!({
                        "response": {
                            "candidates": [{"finishReason": "STOP"}],
                            "usageMetadata": {"promptTokenCount": 5, "candidatesTokenCount": 2}
                        },
                        "traceId": "trace-1"
                    }),
                ]);
                write_response(&mut stream, "200 OK", &body, "text/event-stream").await;
            }
        }
    });
    let _gemini = EnvGuard::set("DUOLANE_GEMINI", "1");
    let _base = EnvGuard::set("DUOLANE_GEMINI_BASE_URL", format!("http://{addr}"));
    let _no_proxy = EnvGuard::set("NO_PROXY", "127.0.0.1,localhost");

    let registry = Arc::new(Registry::new(AliasProvider::Anthropic));
    let response = app(registry.clone())
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/messages")
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({
                        "model": "neon",
                        "max_tokens": 64,
                        "stream": true,
                        "messages": [{"role": "user", "content": "hello"}]
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["content-type"], "text/event-stream");
    assert!(response.headers().contains_key("request-id"));
    let body = response.into_body().collect().await.unwrap().to_bytes();
    let events: Vec<Value> = parse_sse_events(&body)
        .into_iter()
        .filter_map(|event| serde_json::from_str(&event.data).ok())
        .collect();
    assert!(events.iter().any(|event| event["type"] == "message_stop"));
    assert!(
        events
            .iter()
            .any(|event| { event.pointer("/delta/text").and_then(Value::as_str) == Some("hello") })
    );

    let response = app(registry)
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/messages/count_tokens")
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({
                        "model": "gemini-4-carbon",
                        "max_tokens": 64,
                        "messages": [{"role": "user", "content": "hello"}]
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let value: Value = serde_json::from_slice(&bytes).unwrap();
    assert!(value["input_tokens"].as_u64().unwrap() > 0);

    let captured = captured.lock().unwrap().clone();
    assert_eq!(captured.len(), 2);
    assert_eq!(captured[0].0, "POST /v1internal:loadCodeAssist HTTP/1.1");
    assert_eq!(
        captured[1].0,
        "POST /v1internal:streamGenerateContent?alt=sse HTTP/1.1"
    );
    server.await.unwrap();
}

#[tokio::test]
async fn gemini_route_off_answers_400_naming_the_setting() {
    let _gemini = EnvGuard::set("DUOLANE_GEMINI", "0");
    let response = app(Arc::new(Registry::new(AliasProvider::Anthropic)))
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/messages")
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({
                        "model": "neon",
                        "max_tokens": 64,
                        "messages": [{"role": "user", "content": "hello"}]
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let value: Value = serde_json::from_slice(&bytes).unwrap();
    assert!(
        value["error"]["message"]
            .as_str()
            .unwrap()
            .contains("gemini.enabled")
    );
}

#[tokio::test]
async fn models_endpoint_lists_gemini_aliases_for_claude_code_discovery() {
    let _gemini = EnvGuard::set("DUOLANE_GEMINI", "1");
    let registry = Arc::new(Registry::new(AliasProvider::Anthropic));
    let response = app(registry)
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri("/v1/models")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let value: Value = serde_json::from_slice(&bytes).unwrap();
    let ids: Vec<&str> = value["data"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|entry| entry["id"].as_str())
        .collect();
    for expected in [
        "gemini-4-neon",
        "claude-carbon",
        "claude-neon",
        "claude-hydrogen",
        "claude-helium",
    ] {
        assert!(ids.contains(&expected), "{expected}");
    }
}

fn _response_type(_: Response) {}
