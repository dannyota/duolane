use std::net::SocketAddr;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Body;
use axum::http::StatusCode;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use crate::anthropic::schema::MessagesRequest;
use crate::config::AliasProvider;
use crate::provider::{Provider, RequestContext};
use crate::providers::reasoning_signature::ReasoningAccount;
use crate::registry::{Registry, normalize_incoming_model};

use super::auth::AuthManager;
use super::catalog::EffortSelection;
use super::client::{GeminiClient, GeminiSession};
use super::translate::{estimate_tokens, translate_request};

static ENV_LOCK: Mutex<()> = Mutex::new(());

struct EnvGuard {
    saved: Vec<(String, Option<std::ffi::OsString>)>,
}

impl EnvGuard {
    fn set(vars: &[(&str, Option<&str>)]) -> Self {
        let mut saved = Vec::new();
        for (key, value) in vars {
            saved.push(((*key).to_string(), std::env::var_os(key)));
            unsafe {
                match value {
                    Some(value) => std::env::set_var(key, value),
                    None => std::env::remove_var(key),
                }
            }
        }
        Self { saved }
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        for (key, value) in self.saved.drain(..) {
            unsafe {
                match value {
                    Some(value) => std::env::set_var(&key, value),
                    None => std::env::remove_var(&key),
                }
            }
        }
    }
}

fn test_home(login: Option<&str>) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for path in [
        dir.path().join(".gemini"),
        dir.path().join(".gemini/antigravity-cli"),
    ] {
        std::fs::create_dir_all(&path).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    if let Some(login) = login {
        let path = dir
            .path()
            .join(".gemini/antigravity-cli/antigravity-oauth-token");
        std::fs::write(&path, login).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    dir
}

fn toy_login(token: &str) -> String {
    let expiry = time::OffsetDateTime::now_utc() + time::Duration::hours(1);
    serde_json::json!({
        "token": {
            "access_token": token,
            "token_type": "Bearer",
            "refresh_token": "toy-refresh",
            "expiry": expiry.format(&time::format_description::well_known::Rfc3339).unwrap(),
            "expires_in": 3599
        },
        "auth_method": "consumer"
    })
    .to_string()
}

fn login_dir(dir: &tempfile::TempDir) -> PathBuf {
    dir.path().join(".gemini/antigravity-cli")
}

fn test_http() -> reqwest::Client {
    crate::tls::client_builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap()
}

fn test_client(dir: &tempfile::TempDir, base_url: String) -> GeminiClient {
    GeminiClient::with_parts(
        test_http(),
        base_url,
        AuthManager::with_dir(login_dir(dir), None),
    )
}

#[derive(Clone)]
struct MockResponse {
    status: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl MockResponse {
    fn json(value: Value) -> Self {
        Self {
            status: "200 OK".to_string(),
            headers: vec![("content-type".into(), "application/json".into())],
            body: serde_json::to_vec(&value).unwrap(),
        }
    }

    fn sse(events: &[Value]) -> Self {
        let mut body = String::new();
        for event in events {
            body.push_str("data: ");
            body.push_str(&serde_json::to_string(event).unwrap());
            body.push_str("\n\n");
        }
        Self {
            status: "200 OK".to_string(),
            headers: vec![("content-type".into(), "text/event-stream".into())],
            body: body.into_bytes(),
        }
    }

    fn error(status: &str, value: Value) -> Self {
        Self {
            status: status.to_string(),
            headers: vec![("content-type".into(), "application/json".into())],
            body: serde_json::to_vec(&value).unwrap(),
        }
    }
}

#[derive(Debug, Clone)]
struct Captured {
    request_line: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Captured {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap()
    }
}

struct Mock {
    addr: SocketAddr,
    captured: Arc<Mutex<Vec<Captured>>>,
}

async fn start_mock(responses: Vec<MockResponse>) -> Mock {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let captured = Arc::new(Mutex::new(Vec::new()));
    let sink = captured.clone();
    tokio::spawn(async move {
        for response in responses {
            let Ok((mut stream, _)) = listener.accept().await else {
                return;
            };
            let request = read_request(&mut stream).await;
            sink.lock().unwrap().push(request);
            let mut head = format!(
                "HTTP/1.1 {}\r\ncontent-length: {}\r\nconnection: close\r\n",
                response.status,
                response.body.len()
            );
            for (name, value) in &response.headers {
                head.push_str(&format!("{name}: {value}\r\n"));
            }
            head.push_str("\r\n");
            let _ = stream.write_all(head.as_bytes()).await;
            let _ = stream.write_all(&response.body).await;
            let _ = stream.shutdown().await;
        }
    });
    Mock { addr, captured }
}

async fn read_request(stream: &mut TcpStream) -> Captured {
    let mut request = Vec::new();
    let mut buffer = [0u8; 4096];
    loop {
        let read = stream.read(&mut buffer).await.unwrap();
        assert!(read > 0, "request ended before its body was complete");
        request.extend_from_slice(&buffer[..read]);
        let Some(header_end) = request.windows(4).position(|part| part == b"\r\n\r\n") else {
            continue;
        };
        let head = String::from_utf8_lossy(&request[..header_end]).into_owned();
        let content_length = head
            .lines()
            .find_map(|line| {
                let (name, value) = line.split_once(':')?;
                name.eq_ignore_ascii_case("content-length")
                    .then(|| value.trim().parse::<usize>().ok())
                    .flatten()
            })
            .unwrap_or(0);
        if request.len() >= header_end + 4 + content_length {
            let mut lines = head.lines();
            let request_line = lines.next().unwrap_or("").to_string();
            let headers = lines
                .filter_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    Some((name.to_string(), value.trim().to_string()))
                })
                .collect();
            return Captured {
                request_line,
                headers,
                body: request[header_end + 4..].to_vec(),
            };
        }
    }
}

fn messages_request(stream: bool) -> MessagesRequest {
    serde_json::from_value(json!({
        "model": "gemini-4-neon",
        "max_tokens": 1024,
        "stream": stream,
        "system": "You are a coding assistant.",
        "messages": [{"role": "user", "content": "hello"}]
    }))
    .unwrap()
}

fn context() -> RequestContext {
    RequestContext {
        recovery_budget: Default::default(),
        req_id: "gemini-test".into(),
        session_id: None,
        traffic: None,
        monitor: None,
        passthrough: None,
    }
}

fn translated() -> Value {
    translate_request(
        &messages_request(false),
        &EffortSelection {
            level: super::catalog::Level::High,
            include_thoughts: true,
        },
        &ReasoningAccount::for_gemini_project("proj-1"),
    )
    .unwrap()
}

fn event(text: &str) -> Value {
    json!({"response": {"candidates": [{"content": {"parts": [{"text": text}]}}]}, "traceId": "t1"})
}

fn finish() -> Value {
    json!({
        "response": {
            "candidates": [{"finishReason": "STOP"}],
            "usageMetadata": {
                "promptTokenCount": 10,
                "cachedContentTokenCount": 2,
                "candidatesTokenCount": 3
            }
        },
        "traceId": "t1"
    })
}

async fn body_json(response: axum::response::Response) -> Value {
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&bytes).unwrap()
}

async fn body_bytes(response: axum::response::Response) -> Vec<u8> {
    response
        .into_body()
        .collect()
        .await
        .unwrap()
        .to_bytes()
        .to_vec()
}

#[tokio::test]
async fn stream_request_uses_own_identity_exact_envelope_and_project_lookup() {
    let dir = test_home(Some(&toy_login("toy-access")));
    let mock = start_mock(vec![
        MockResponse::json(json!({"cloudaicompanionProject": "proj-1"})),
        MockResponse::sse(&[event("hello"), finish()]),
    ])
    .await;
    let client = test_client(&dir, format!("http://{}", mock.addr));
    let mut session = client.prepare().await.unwrap();
    assert_eq!(session.project, "proj-1");
    assert_eq!(session.login.access_token(), "toy-access");
    let response = client
        .execute(
            &mut session,
            "gemini-4-neon-high",
            translated(),
            "msg_1",
            "gemini-4-neon",
            true,
            &context(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["content-type"], "text/event-stream");
    let body = String::from_utf8(body_bytes(response).await).unwrap();
    assert!(body.contains("message_start"));
    assert!(body.contains("text_delta"));
    assert!(body.contains("message_stop"));
    assert!(body.contains("\"input_tokens\":8"));

    let captured = mock.captured.lock().unwrap().clone();
    assert_eq!(captured.len(), 2);
    let load = &captured[0];
    assert_eq!(
        load.request_line,
        "POST /v1internal:loadCodeAssist HTTP/1.1"
    );
    assert_eq!(load.header("authorization"), Some("Bearer toy-access"));
    assert_eq!(
        load.header("user-agent"),
        Some(concat!("duolane/", env!("CARGO_PKG_VERSION")))
    );
    assert_eq!(load.header("content-type"), Some("application/json"));
    for forbidden in [
        "x-client-name",
        "x-client-version",
        "x-goog-api-client",
        "x-machine-session-id",
    ] {
        assert!(load.header(forbidden).is_none(), "{forbidden}");
    }
    assert_eq!(
        load.json(),
        json!({
            "metadata": {
                "ideType": "IDE_UNSPECIFIED",
                "platform": "PLATFORM_UNSPECIFIED",
                "pluginType": "PLUGIN_UNSPECIFIED"
            }
        })
    );

    let stream = &captured[1];
    assert_eq!(
        stream.request_line,
        "POST /v1internal:streamGenerateContent?alt=sse HTTP/1.1"
    );
    assert_eq!(stream.header("authorization"), Some("Bearer toy-access"));
    assert_eq!(
        stream.header("user-agent"),
        Some(concat!("duolane/", env!("CARGO_PKG_VERSION")))
    );
    let envelope = stream.json();
    let keys: Vec<&String> = envelope.as_object().unwrap().keys().collect();
    assert_eq!(keys, ["model", "project", "request"]);
    assert_eq!(envelope["model"], "gemini-4-neon-high");
    assert_eq!(envelope["project"], "proj-1");
    let serialized = envelope.to_string();
    for forbidden in [
        "userAgent",
        "requestType",
        "requestId",
        "enabled_credit_types",
        "X-Client-Name",
        "X-Goog-Api-Client",
    ] {
        assert!(!serialized.contains(forbidden), "{forbidden}");
    }
}

#[tokio::test]
async fn buffered_request_collects_the_gemini_stream_into_an_anthropic_message() {
    let dir = test_home(Some(&toy_login("toy-access")));
    let mock = start_mock(vec![
        MockResponse::json(json!({"cloudaicompanionProject": "proj-1"})),
        MockResponse::sse(&[event("hello"), finish()]),
    ])
    .await;
    let client = test_client(&dir, format!("http://{}", mock.addr));
    let mut session = client.prepare().await.unwrap();
    let response = client
        .execute(
            &mut session,
            "gemini-4-neon-high",
            translated(),
            "msg_1",
            "gemini-4-neon",
            false,
            &context(),
        )
        .await
        .unwrap();
    assert_eq!(response.headers()["content-type"], "application/json");
    let value = body_json(response).await;
    assert_eq!(value["type"], "message");
    assert_eq!(value["content"][0]["type"], "text");
    assert_eq!(value["content"][0]["text"], "hello");
    assert_eq!(value["stop_reason"], "end_turn");
    assert_eq!(value["usage"]["input_tokens"], 8);
    assert_eq!(value["usage"]["output_tokens"], 3);
}

#[tokio::test]
async fn unauthorized_request_rereads_a_changed_login_and_rejects_a_different_project() {
    let dir = test_home(Some(&toy_login("toy-old")));
    let mock = start_mock(vec![
        MockResponse::json(json!({"cloudaicompanionProject": "proj-1"})),
        MockResponse::error(
            "401 Unauthorized",
            json!({"error": {"code": 401, "message": "unauthenticated"}}),
        ),
        MockResponse::json(json!({"cloudaicompanionProject": "proj-2"})),
    ])
    .await;
    let client = test_client(&dir, format!("http://{}", mock.addr));
    let mut session = client.prepare().await.unwrap();
    std::fs::write(
        dir.path()
            .join(".gemini/antigravity-cli/antigravity-oauth-token"),
        toy_login("toy-new"),
    )
    .unwrap();
    std::fs::set_permissions(
        dir.path()
            .join(".gemini/antigravity-cli/antigravity-oauth-token"),
        std::fs::Permissions::from_mode(0o600),
    )
    .unwrap();
    let error = client
        .execute(
            &mut session,
            "gemini-4-neon-high",
            translated(),
            "msg_1",
            "gemini-4-neon",
            true,
            &context(),
        )
        .await
        .unwrap_err();
    assert_eq!(error.status, 409);
    let captured = mock.captured.lock().unwrap().clone();
    assert_eq!(captured.len(), 3);
    assert_eq!(
        captured[2].request_line,
        "POST /v1internal:loadCodeAssist HTTP/1.1"
    );
    assert_eq!(captured[2].header("authorization"), Some("Bearer toy-new"));
}

#[tokio::test]
async fn terms_violation_403_is_latched_until_login_changes() {
    let dir = test_home(Some(&toy_login("toy-access")));
    let mock = start_mock(vec![
        MockResponse::json(json!({"cloudaicompanionProject": "proj-1"})),
        MockResponse::error(
            "403 Forbidden",
            json!({"error": {"code": 403, "message": "suspended", "details": [{"reason": "TOS_VIOLATION"}]}}),
        ),
        MockResponse::json(json!({"cloudaicompanionProject": "proj-1"})),
    ])
    .await;
    let client = test_client(&dir, format!("http://{}", mock.addr));
    let mut session = client.prepare().await.unwrap();
    let error = client
        .execute(
            &mut session,
            "gemini-4-neon-high",
            translated(),
            "msg_1",
            "gemini-4-neon",
            true,
            &context(),
        )
        .await
        .unwrap_err();
    assert_eq!(error.status, 403);
    assert!(error.tos_violation);
    let response = error.response();
    assert_eq!(response.headers()["x-should-retry"], "false");
    let second = client
        .execute(
            &mut session,
            "gemini-4-neon-high",
            translated(),
            "msg_2",
            "gemini-4-neon",
            true,
            &context(),
        )
        .await
        .unwrap_err();
    assert_eq!(second.status, 403);
    assert!(second.message.contains("suspended"));
    assert_eq!(mock.captured.lock().unwrap().len(), 2);
    std::fs::write(
        dir.path()
            .join(".gemini/antigravity-cli/antigravity-oauth-token"),
        toy_login("toy-new"),
    )
    .unwrap();
    std::fs::set_permissions(
        dir.path()
            .join(".gemini/antigravity-cli/antigravity-oauth-token"),
        std::fs::Permissions::from_mode(0o600),
    )
    .unwrap();
    let prepared = client.prepare().await.unwrap();
    assert_eq!(prepared.login.access_token(), "toy-new");
    assert_eq!(mock.captured.lock().unwrap().len(), 3);
}

#[tokio::test]
async fn bare_429_is_not_retried_and_gives_the_refusal_message() {
    let dir = test_home(Some(&toy_login("toy-access")));
    let mock = start_mock(vec![
        MockResponse::json(json!({"cloudaicompanionProject": "proj-1"})),
        MockResponse::error(
            "429 Too Many Requests",
            json!({"error": {"code": 429, "message": "Resource has been exhausted"}}),
        ),
    ])
    .await;
    let client = test_client(&dir, format!("http://{}", mock.addr));
    let mut session = client.prepare().await.unwrap();
    let error = client
        .execute(
            &mut session,
            "gemini-4-neon-high",
            translated(),
            "msg_1",
            "gemini-4-neon",
            true,
            &context(),
        )
        .await
        .unwrap_err();
    assert_eq!(error.status, 429);
    assert!(error.message.contains("without a quota reset time"));
    assert_eq!(mock.captured.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn missing_login_is_a_401_with_the_agy_login_message() {
    let dir = test_home(None);
    let client = test_client(&dir, "http://127.0.0.1:1".to_string());
    let error = client.prepare().await.unwrap_err();
    assert_eq!(error.status, 401);
    assert_eq!(error.message, "Run duolane gemini auth login, then retry.");
}

#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn server_5xx_retries_before_output_then_gives_overloaded_error() {
    let _lock = ENV_LOCK.lock().unwrap();
    let _env = EnvGuard::set(&[("DUOLANE_ZERO_RETRY_DELAY_FOR_TESTS", Some("1"))]);
    let dir = test_home(Some(&toy_login("toy-access")));
    let mock = start_mock(vec![
        MockResponse::json(json!({"cloudaicompanionProject": "proj-1"})),
        MockResponse::error(
            "503 Service Unavailable",
            json!({"error": {"code": 503, "message": "try later"}}),
        ),
        MockResponse::error(
            "503 Service Unavailable",
            json!({"error": {"code": 503, "message": "try later"}}),
        ),
        MockResponse::error(
            "503 Service Unavailable",
            json!({"error": {"code": 503, "message": "try later"}}),
        ),
        MockResponse::error(
            "503 Service Unavailable",
            json!({"error": {"code": 503, "message": "try later"}}),
        ),
    ])
    .await;
    let client = test_client(&dir, format!("http://{}", mock.addr));
    let mut session = client.prepare().await.unwrap();
    let error = client
        .execute(
            &mut session,
            "gemini-4-neon-high",
            translated(),
            "msg_1",
            "gemini-4-neon",
            true,
            &context(),
        )
        .await
        .unwrap_err();
    assert_eq!(error.status, 529);
    assert_eq!(error.kind, "overloaded_error");
    assert_eq!(mock.captured.lock().unwrap().len(), 5);
}

#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn provider_off_answers_400_naming_the_setting_and_routes_models() {
    let _lock = ENV_LOCK.lock().unwrap();
    let _env = EnvGuard::set(&[("DUOLANE_GEMINI", Some("0"))]);
    let registry = Registry::new(AliasProvider::Anthropic);
    assert_eq!(
        registry.provider_for_model("carbon", None).unwrap().name(),
        "gemini"
    );
    assert_eq!(
        registry
            .provider_for_model("claude-carbon", None)
            .unwrap()
            .name(),
        "gemini"
    );
    assert_eq!(
        registry
            .provider_for_model("carbon-fast", None)
            .unwrap()
            .name(),
        "gemini"
    );
    assert_eq!(
        registry
            .provider_for_model("claude-opus-5-5", None)
            .unwrap()
            .name(),
        "anthropic"
    );
    assert!(registry.supported_models_for("gemini").is_empty());
    let provider = super::GeminiProvider::new();
    let response = provider
        .handle_messages(messages_request(false), context())
        .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let value = body_json(response).await;
    assert!(
        value["error"]["message"]
            .as_str()
            .unwrap()
            .contains("gemini.enabled")
    );
    assert_eq!(
        normalize_incoming_model("gemini-4-neon[1m]"),
        "gemini-4-neon"
    );
}

#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn enabled_provider_serves_streaming_and_count_tokens_without_google_counter() {
    let _lock = ENV_LOCK.lock().unwrap();
    let _env = EnvGuard::set(&[("DUOLANE_GEMINI", Some("1"))]);
    let dir = test_home(Some(&toy_login("toy-access")));
    let mock = start_mock(vec![
        MockResponse::json(json!({"cloudaicompanionProject": "proj-1"})),
        MockResponse::sse(&[event("hello"), finish()]),
    ])
    .await;
    let client = Arc::new(test_client(&dir, format!("http://{}", mock.addr)));
    let provider = super::GeminiProvider::with_client(client);
    let mut body = messages_request(true);
    body.model = Some("neon".into());
    let response = provider.handle_messages(body, context()).await;
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = body_bytes(response).await;
    assert!(String::from_utf8_lossy(&bytes).contains("text_delta"));

    let provider = super::GeminiProvider::new();
    let response = provider
        .handle_count_tokens(messages_request(false), context())
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    let value = body_json(response).await;
    assert!(value["input_tokens"].as_u64().unwrap() > 0);
}

#[test]
fn display_model_estimate_is_positive() {
    let request = translated();
    assert!(estimate_tokens(&request) > 0);
    let body = messages_request(false);
    assert!(
        super::probe_translation(
            &body,
            &EffortSelection {
                level: super::catalog::Level::High,
                include_thoughts: true,
            },
            "proj-1"
        )
        .is_ok()
    );
}

#[allow(dead_code)]
fn _keep_session_type(_: GeminiSession, _: Duration, _: Body) {}
