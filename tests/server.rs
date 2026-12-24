#[path = "support/hermetic.rs"]
mod hermetic;

#[path = "support/isolated_codex.rs"]
mod isolated_codex;

use async_trait::async_trait;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use axum::response::IntoResponse;
use duolane::{
    MessagesRequest,
    anthropic::MAX_ANTHROPIC_REQUEST_BYTES,
    config::AliasProvider,
    monitor::{MonitorHandle, RequestStatus},
    provider::{CliHandlers, Provider, RequestContext},
    registry::Registry,
    request_identity::ConversationIdentity,
    server::{
        AppFeatures, app, app_with_features, app_with_monitor, app_with_options,
        bind_proxy_listener,
    },
};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use tower::util::ServiceExt;

fn body_string(json: &str) -> Body {
    Body::from(json.to_string())
}

struct FakeCli;

impl CliHandlers for FakeCli {
    fn login(&self) -> anyhow::Result<()> {
        Ok(())
    }

    fn device(&self) -> anyhow::Result<()> {
        Ok(())
    }

    fn status(&self) -> anyhow::Result<()> {
        Ok(())
    }

    fn logout(&self) -> anyhow::Result<()> {
        Ok(())
    }
}

static FAKE_CLI: FakeCli = FakeCli;

struct FakeProvider {
    name: &'static str,
    models: Vec<String>,
}

#[async_trait]
impl Provider for FakeProvider {
    fn name(&self) -> &'static str {
        self.name
    }

    fn supported_models(&self) -> Vec<String> {
        self.models.clone()
    }

    fn cli(&self) -> &'static dyn CliHandlers {
        &FAKE_CLI
    }

    async fn handle_messages(
        &self,
        _body: MessagesRequest,
        _ctx: RequestContext,
    ) -> axum::response::Response {
        (StatusCode::NOT_IMPLEMENTED, "unused").into_response()
    }

    async fn handle_count_tokens(
        &self,
        _body: MessagesRequest,
        _ctx: RequestContext,
    ) -> axum::response::Response {
        (StatusCode::NOT_IMPLEMENTED, "unused").into_response()
    }
}

type CapturedIdentity = (Option<ConversationIdentity>, Option<String>);

struct IdentityCaptureProvider {
    captured: Arc<Mutex<Vec<CapturedIdentity>>>,
}

struct RequestCaptureProvider {
    name: &'static str,
    captured: Arc<Mutex<Vec<MessagesRequest>>>,
}

#[async_trait]
impl Provider for RequestCaptureProvider {
    fn name(&self) -> &'static str {
        self.name
    }

    fn supported_models(&self) -> Vec<String> {
        vec!["gpt-5.5".to_string()]
    }

    fn cli(&self) -> &'static dyn CliHandlers {
        &FAKE_CLI
    }

    async fn handle_messages(
        &self,
        body: MessagesRequest,
        _ctx: RequestContext,
    ) -> axum::response::Response {
        let lookalike_error = body.extra.get("mock_lookalike_error") == Some(&Value::Bool(true));
        self.captured.lock().unwrap().push(body);
        if lookalike_error {
            return (
                StatusCode::BAD_REQUEST,
                axum::Json(json!({
                    "type": "error",
                    "error": {
                        "type": "invalid_request_error",
                        "message": "capability_rejected: beta_header:message-threads-2026-08-12"
                    }
                })),
            )
                .into_response();
        }
        (StatusCode::OK, "captured").into_response()
    }

    async fn handle_count_tokens(
        &self,
        body: MessagesRequest,
        ctx: RequestContext,
    ) -> axum::response::Response {
        self.handle_messages(body, ctx).await
    }
}

#[async_trait]
impl Provider for IdentityCaptureProvider {
    fn name(&self) -> &'static str {
        "codex"
    }

    fn supported_models(&self) -> Vec<String> {
        vec!["gpt-5.5".to_string(), "gpt-6-luna".to_string()]
    }

    fn cli(&self) -> &'static dyn CliHandlers {
        &FAKE_CLI
    }

    async fn handle_messages(
        &self,
        _body: MessagesRequest,
        _ctx: RequestContext,
    ) -> axum::response::Response {
        (StatusCode::INTERNAL_SERVER_ERROR, "legacy path").into_response()
    }

    async fn handle_messages_with_conversation_identity(
        &self,
        _body: MessagesRequest,
        ctx: RequestContext,
        conversation_identity: Option<ConversationIdentity>,
    ) -> axum::response::Response {
        self.captured
            .lock()
            .unwrap()
            .push((conversation_identity, ctx.session_id));
        (StatusCode::OK, "captured").into_response()
    }

    async fn handle_count_tokens(
        &self,
        _body: MessagesRequest,
        _ctx: RequestContext,
    ) -> axum::response::Response {
        (StatusCode::OK, "counted").into_response()
    }
}

fn routed_registry() -> Arc<Registry> {
    Arc::new(Registry::from_providers(
        AliasProvider::Anthropic,
        vec![Arc::new(FakeProvider {
            name: "anthropic",
            models: vec!["claude-toy".to_string()],
        }) as Arc<dyn Provider>],
    ))
}

async fn call_identity_ingress(
    app: &axum::Router,
    path: &str,
    headers: &[(&str, &str)],
    body: Value,
) -> StatusCode {
    let mut request = Request::builder()
        .method(Method::POST)
        .uri(path)
        .header("content-type", "application/json");
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    app.clone()
        .oneshot(request.body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap()
        .status()
}

#[tokio::test]
async fn messages_ingress_forwards_only_strict_conversation_identity() {
    let captured = Arc::new(Mutex::new(Vec::new()));
    let provider = Arc::new(IdentityCaptureProvider {
        captured: captured.clone(),
    }) as Arc<dyn Provider>;
    let app = app(Arc::new(Registry::from_providers(
        AliasProvider::Codex,
        [provider],
    )));
    let normal_body = || {
        json!({
            "model": "gpt-5.5",
            "max_tokens": 32,
            "messages": [{"role": "user", "content": "hello"}]
        })
    };

    let cases = [
        (
            vec![("x-claude-code-session-id", "session-main")],
            normal_body(),
        ),
        (
            vec![
                ("x-claude-code-session-id", "session-agent"),
                ("x-claude-code-agent-id", "agent-direct"),
            ],
            normal_body(),
        ),
        (
            vec![
                ("x-claude-code-session-id", "session-nested"),
                ("x-claude-code-agent-id", "agent-child"),
                ("x-claude-code-parent-agent-id", "agent-parent"),
            ],
            normal_body(),
        ),
        (
            vec![
                ("x-claude-code-session-id", "session-malformed-agent"),
                ("x-claude-code-agent-id", "malformed agent"),
            ],
            normal_body(),
        ),
        (vec![], normal_body()),
        (
            vec![("x-claude-code-session-id", " \tsession-trimmed\t ")],
            normal_body(),
        ),
        (
            vec![
                ("x-claude-code-session-id", "session-auto-review"),
                ("x-claude-code-agent-id", "agent-auto-review"),
            ],
            json!({
                "model": "gpt-5.5",
                "max_tokens": 32,
                "messages": [{"role": "user", "content": "review"}],
                "system": [{
                    "type": "text",
                    "text": "You are a security monitor for autonomous AI coding agents. Review this turn."
                }]
            }),
        ),
    ];

    for (headers, body) in cases {
        assert_eq!(
            call_identity_ingress(&app, "/v1/messages", &headers, body).await,
            StatusCode::OK
        );
    }
    assert_eq!(
        call_identity_ingress(
            &app,
            "/v1/messages/count_tokens",
            &[("x-claude-code-session-id", "session-count")],
            normal_body(),
        )
        .await,
        StatusCode::OK
    );

    assert_eq!(
        *captured.lock().unwrap(),
        vec![
            (
                Some(ConversationIdentity::Main("session-main".to_string())),
                Some("session-main".to_string()),
            ),
            (
                Some(ConversationIdentity::Agent(
                    "session-agent".to_string(),
                    "agent-direct".to_string(),
                )),
                Some("session-agent".to_string()),
            ),
            (
                Some(ConversationIdentity::Agent(
                    "session-nested".to_string(),
                    "agent-child".to_string(),
                )),
                Some("session-nested".to_string()),
            ),
            (None, Some("session-malformed-agent".to_string())),
            (None, None),
            (
                Some(ConversationIdentity::Main("session-trimmed".to_string())),
                Some(" \tsession-trimmed\t ".to_string()),
            ),
            (None, Some("session-auto-review".to_string())),
        ]
    );
}

#[tokio::test]
async fn bind_error_names_address_and_port() {
    let occupied = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = occupied.local_addr().unwrap().port();

    let err = bind_proxy_listener("127.0.0.1", port)
        .await
        .unwrap_err()
        .to_string();

    assert!(err.contains(&format!("127.0.0.1:{port}")));
    assert!(err.contains("failed to bind proxy listener"));
}

#[tokio::test]
async fn configurable_bind_address_accepts_all_interfaces() {
    let listener = bind_proxy_listener("0.0.0.0", 0).await.unwrap();
    assert_eq!(listener.local_addr().unwrap().ip().to_string(), "0.0.0.0");
}

#[tokio::test]
async fn invalid_bind_address_is_actionable() {
    let err = bind_proxy_listener("not-an-ip", 18765)
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("invalid proxy bind address"));
    assert!(err.contains("not-an-ip"));
}

#[tokio::test]
async fn healthz_returns_ok() {
    let app = app(Arc::new(Registry::with_default_alias()));
    let response = app
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri("/healthz")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    let body: Value = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap();
    assert_eq!(body, json!({"ok": true}));
}

#[tokio::test]
async fn invalid_json_request_is_json_error() {
    let app = app(Arc::new(Registry::with_default_alias()));
    let response = app
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/messages")
                .body(body_string("{"))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let value: Value = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap();
    let error_type = value["error"]["type"].as_str().unwrap_or("");
    assert_eq!(error_type, "invalid_request_error");
}

async fn message_thread_response(
    alias: AliasProvider,
    name: &'static str,
    body: Value,
) -> (
    axum::response::Response,
    Vec<MessagesRequest>,
    MonitorHandle,
) {
    let captured = Arc::new(Mutex::new(Vec::new()));
    let registry = Arc::new(Registry::from_providers(
        alias,
        [Arc::new(RequestCaptureProvider {
            name,
            captured: captured.clone(),
        }) as Arc<dyn Provider>],
    ));
    let monitor = MonitorHandle::new(10);
    let response = app_with_monitor(registry, Some(monitor.clone()))
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/messages")
                .header("content-type", "application/json")
                .header("anthropic-beta", "message-threads-2026-08-12")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let requests = captured.lock().unwrap().clone();
    (response, requests, monitor)
}

async fn assert_message_thread_rejected(body: Value) {
    let (response, captured, monitor) =
        message_thread_response(AliasProvider::Codex, "codex", body).await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert!(!request_id(&response).is_empty());
    assert_eq!(captured.len(), 0);
    let state = monitor.snapshot();
    assert!(state.active.is_empty());
    assert_eq!(state.recent.len(), 1);
    assert_eq!(state.recent[0].status, RequestStatus::Failed);
    assert_eq!(state.recent[0].http_status, Some(400));
    let snapshot: duolane::monitor::snapshot::MonitorSnapshot = state.clone().into();
    assert_eq!(
        serde_json::to_value(&snapshot.recent[0]).unwrap()["retry_requested"],
        true
    );
    assert!(
        state.recent[0]
            .error
            .as_deref()
            .unwrap_or_default()
            .contains("capability_rejected: beta_header:message-threads-2026-08-12")
    );
    let body: Value = serde_json::from_slice(
        &axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(body["type"], "error");
    assert_eq!(body["error"]["type"], "invalid_request_error");
    assert!(
        body["error"]["message"]
            .as_str()
            .unwrap()
            .contains("capability_rejected: beta_header:message-threads-2026-08-12")
    );
}

async fn assert_message_thread_dispatched(mut body: Value) {
    let (response, captured, _) =
        message_thread_response(AliasProvider::Codex, "codex", body.clone()).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(captured.len(), 1);
    assert!(!captured[0].extra.contains_key("thread"));
    body.as_object_mut().unwrap().remove("thread");
    let expected: MessagesRequest = serde_json::from_value(body).unwrap();
    assert_eq!(
        serde_json::to_value(&captured[0]).unwrap(),
        serde_json::to_value(expected).unwrap()
    );
}

#[tokio::test]
async fn message_thread_lookalike_provider_error_is_not_a_retry() {
    let (response, captured, monitor) = message_thread_response(
        AliasProvider::Codex,
        "codex",
        json!({
            "model": "gpt-5.5",
            "messages": [{"role": "user", "content": "hello"}],
            "mock_lookalike_error": true
        }),
    )
    .await;
    assert_eq!(captured.len(), 1);
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let snapshot: duolane::monitor::snapshot::MonitorSnapshot = monitor.snapshot().into();
    assert_eq!(snapshot.recent.len(), 1);
    assert_eq!(snapshot.recent[0].status, RequestStatus::Failed);
    assert!(!snapshot.recent[0].retry_requested);
    assert_eq!(
        snapshot.recent[0].error.as_deref(),
        Some("capability_rejected: beta_header:message-threads-2026-08-12")
    );
}

#[tokio::test]
async fn message_thread_continue_tool_result_is_rejected_before_dispatch() {
    assert_message_thread_rejected(json!({
        "model": "gpt-5.5",
        "messages": [{"role": "user", "content": [{
            "type": "tool_result", "tool_use_id": "call_test", "content": "done"
        }]}],
        "thread": {"type": "continue", "previous_message_id": "msg_test"}
    }))
    .await;
}

#[tokio::test]
async fn message_thread_continue_text_is_rejected_before_dispatch() {
    assert_message_thread_rejected(json!({
        "model": "gpt-5.5",
        "messages": [{"role": "user", "content": "next question"}],
        "thread": {"type": "continue", "previous_message_id": "msg_test"}
    }))
    .await;
}

#[tokio::test]
async fn message_thread_unknown_type_is_rejected_before_dispatch() {
    assert_message_thread_rejected(json!({
        "model": "gpt-5.5",
        "messages": [{"role": "user", "content": "hello"}],
        "thread": {"type": "fork"}
    }))
    .await;
}

#[tokio::test]
async fn message_thread_missing_type_is_rejected_before_dispatch() {
    assert_message_thread_rejected(json!({
        "model": "gpt-5.5",
        "messages": [{"role": "user", "content": "hello"}],
        "thread": {}
    }))
    .await;
}

#[tokio::test]
async fn message_thread_create_tool_result_dispatches_without_thread() {
    assert_message_thread_dispatched(json!({
        "model": "gpt-5.5",
        "max_tokens": 32,
        "system": "Keep the full history.",
        "messages": [
            {"role": "user", "content": "run the tool"},
            {"role": "assistant", "content": [{
                "type": "tool_use", "id": "call_test", "name": "test", "input": {}
            }]},
            {"role": "user", "content": [{
                "type": "tool_result", "tool_use_id": "call_test", "content": "done"
            }]}
        ],
        "thread": {"type": "create"}
    }))
    .await;
}

#[tokio::test]
async fn message_thread_create_text_dispatches_without_thread() {
    assert_message_thread_dispatched(json!({
        "model": "gpt-5.5",
        "max_tokens": 32,
        "system": "Keep the full history.",
        "messages": [
            {"role": "user", "content": "hello"},
            {"role": "assistant", "content": "hi"},
            {"role": "user", "content": "next question"}
        ],
        "thread": {"type": "create"}
    }))
    .await;
}

#[tokio::test]
async fn message_thread_continue_reaches_anthropic_passthrough() {
    let thread = json!({"type": "continue", "previous_message_id": "msg_test"});
    let (response, captured, _) = message_thread_response(
        AliasProvider::Anthropic,
        "anthropic",
        json!({
            "model": "claude-opus-4-8",
            "messages": [{"role": "user", "content": "next"}],
            "thread": thread
        }),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(captured[0].extra["thread"], thread);
}

#[tokio::test]
async fn message_thread_absent_text_dispatches_unchanged() {
    assert_message_thread_dispatched(json!({
        "model": "gpt-5.5",
        "max_tokens": 32,
        "system": "Keep the full history.",
        "messages": [{"role": "user", "content": "hello"}]
    }))
    .await;
}

#[tokio::test]
async fn message_thread_absent_tool_result_dispatches_unchanged() {
    assert_message_thread_dispatched(json!({
        "model": "gpt-5.5",
        "max_tokens": 32,
        "messages": [{"role": "user", "content": [{
            "type": "tool_result", "tool_use_id": "call_test", "content": "done"
        }]}]
    }))
    .await;
}

#[tokio::test]
async fn empty_body_is_invalid_json() {
    let app = app(Arc::new(Registry::with_default_alias()));
    let response = app
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/messages")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn unknown_model_returns_400_with_summary() {
    let app = app(Arc::new(Registry::with_default_alias()));
    let response = app
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/messages")
                .header("content-type", "application/json")
                .body(body_string(
                    r#"{"messages":[{"role":"user","content":"hello"}],"model":"not-a-model"}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let body: Value = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap();
    let message = body["error"]["message"].as_str().unwrap_or("");
    assert!(message.contains("Unknown model \"not-a-model\""));
    assert!(message.contains("Supported:"));
}

fn request_id(response: &axum::response::Response) -> &str {
    response
        .headers()
        .get("request-id")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
}

async fn messages_response(app: axum::Router, model: &str) -> axum::response::Response {
    app.oneshot(
        Request::builder()
            .method(Method::POST)
            .uri("/v1/messages")
            .header("content-type", "application/json")
            .body(body_string(
                &json!({"model": model, "messages": [{"role": "user", "content": "hello"}]})
                    .to_string(),
            ))
            .unwrap(),
    )
    .await
    .unwrap()
}

#[tokio::test]
async fn successful_response_carries_a_request_id() {
    let registry = || {
        Arc::new(Registry::from_providers(
            AliasProvider::Codex,
            [Arc::new(IdentityCaptureProvider {
                captured: Arc::new(Mutex::new(Vec::new())),
            }) as Arc<dyn Provider>],
        ))
    };
    let first = messages_response(app(registry()), "gpt-5.5").await;
    let second = messages_response(app(registry()), "gpt-5.5").await;

    assert_eq!(first.status(), StatusCode::OK);
    assert!(!request_id(&first).is_empty());
    assert_ne!(request_id(&first), request_id(&second));
}

#[tokio::test]
async fn rejected_request_carries_a_request_id() {
    let response =
        messages_response(app(Arc::new(Registry::with_default_alias())), "not-a-model").await;

    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert!(!request_id(&response).is_empty());
}

#[tokio::test]
async fn provider_failure_response_carries_a_request_id() {
    let response = messages_response(app(routed_registry()), "claude-toy").await;

    assert_eq!(response.status(), StatusCode::NOT_IMPLEMENTED);
    assert!(!request_id(&response).is_empty());
}

#[tokio::test]
async fn missing_model_returns_400() {
    let app = app(Arc::new(Registry::with_default_alias()));
    let response = app
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/messages/count_tokens")
                .header("content-type", "application/json")
                .body(body_string(
                    r#"{"messages":[{"role":"user","content":"hello"}]}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let body: Value = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap();
    let error_type = body["error"]["type"].as_str().unwrap_or("");
    assert_eq!(error_type, "invalid_request_error");
}

async fn error_body(response: axum::response::Response) -> Value {
    axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap()
}

fn padded_messages_body_without_model(total_len: usize) -> String {
    let prefix = r#"{"messages":[{"role":"user","content":"hello"}],"padding":""#;
    let suffix = r#""}"#;
    let padding = total_len - prefix.len() - suffix.len();
    let mut body = String::with_capacity(total_len);
    body.push_str(prefix);
    body.extend(std::iter::repeat_n('a', padding));
    body.push_str(suffix);
    assert_eq!(body.len(), total_len);
    body
}

#[tokio::test]
async fn messages_body_over_16mib_clears_size_gate() {
    const OLD_LIMIT: usize = 16 * 1024 * 1024;
    const { assert!(MAX_ANTHROPIC_REQUEST_BYTES > OLD_LIMIT) };
    let app = app(Arc::new(Registry::with_default_alias()));
    let response = app
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/messages")
                .header("content-type", "application/json")
                .body(Body::from(padded_messages_body_without_model(
                    OLD_LIMIT + 1,
                )))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let body = error_body(response).await;
    let message = body["error"]["message"].as_str().unwrap_or("");
    assert!(
        message.starts_with("Missing \"model\""),
        "body over 16 MiB should reach model validation, got: {message}"
    );
}

#[tokio::test]
async fn messages_body_at_limit_clears_size_gate() {
    let app = app(Arc::new(Registry::with_default_alias()));
    let response = app
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/messages")
                .header("content-type", "application/json")
                .body(Body::from(padded_messages_body_without_model(
                    MAX_ANTHROPIC_REQUEST_BYTES,
                )))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let body = error_body(response).await;
    let message = body["error"]["message"].as_str().unwrap_or("");
    assert!(
        message.starts_with("Missing \"model\""),
        "body at the limit should reach model validation, got: {message}"
    );
}

#[tokio::test]
async fn anthropic_bodies_over_limit_return_request_too_large() {
    for path in ["/v1/messages", "/v1/messages/count_tokens"] {
        let response = app(Arc::new(Registry::with_default_alias()))
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri(path)
                    .header("content-type", "application/json")
                    .body(Body::from(padded_messages_body_without_model(
                        MAX_ANTHROPIC_REQUEST_BYTES + 1,
                    )))
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);
        let body = error_body(response).await;
        assert_eq!(body["error"]["type"], "request_too_large");
    }
}

#[tokio::test]
async fn known_model_reaches_codex_provider() {
    if isolated_codex::rerun_without_credentials("known_model_reaches_codex_provider") {
        return;
    }
    let app = app(Arc::new(Registry::with_default_alias()));
    let response = app
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/messages")
                .header("content-type", "application/json")
                .body(body_string(
                    r#"{"model":"gpt-5.4","messages":[{"role":"user","content":"hello"}]}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    let body = error_body(response).await;
    assert!(
        body["error"]["message"]
            .as_str()
            .unwrap()
            .contains("No Codex credentials")
    );
}

#[tokio::test]
async fn count_tokens_routes_to_provider() {
    let app = app(Arc::new(Registry::with_default_alias()));
    let response = app
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/messages/count_tokens")
                .header("content-type", "application/json")
                .body(body_string(
                    r#"{"model":"gpt-5.4","messages":[{"role":"user","content":"hello"}]}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();

    let status = response.status();
    assert!(
        status != StatusCode::NOT_IMPLEMENTED,
        "count_tokens should no longer return 501 for codex models"
    );
}

#[tokio::test]
async fn context_window_hint_is_removed_before_provider_dispatch() {
    let app = app(Arc::new(Registry::with_default_alias()));
    let response = app
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/messages/count_tokens")
                .header("content-type", "application/json")
                .body(body_string(
                    r#"{"model":"gpt-5.6-luna[1m]","messages":[{"role":"user","content":"hello"}]}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
}

#[tokio::test]
async fn opus_5_alias_routes_to_provider() {
    let app = app(Arc::new(Registry::new(AliasProvider::Codex)));
    let response = app
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/messages/count_tokens")
                .header("content-type", "application/json")
                .body(body_string(
                    r#"{"model":"claude-opus-5","messages":[{"role":"user","content":"hello"}]}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
}

#[tokio::test]
async fn image_routes_reject_variations_wrong_media_and_oversized_generation() {
    let features = AppFeatures {
        responses_api: false,
        images_api: true,
        transcriptions_api: false,
    };
    let variation = app_with_features(Arc::new(Registry::with_default_alias()), None, features)
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/images/variations")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(variation.status(), StatusCode::NOT_FOUND);

    let wrong_media = app_with_features(Arc::new(Registry::with_default_alias()), None, features)
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/images/generations")
                .header("content-type", "multipart/form-data; boundary=x")
                .body(Body::from("--x--\r\n"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(wrong_media.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);

    let oversized = app_with_features(Arc::new(Registry::with_default_alias()), None, features)
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/images/generations")
                .header("content-type", "application/json")
                .body(Body::from(vec![b'x'; 256 * 1024 + 1]))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(oversized.status(), StatusCode::PAYLOAD_TOO_LARGE);
}

#[tokio::test]
async fn monitor_tracks_image_endpoint_without_session_affinity() {
    let monitor = MonitorHandle::new(10);
    let app = app_with_features(
        Arc::new(Registry::with_default_alias()),
        Some(monitor.clone()),
        AppFeatures {
            responses_api: false,
            images_api: true,
            transcriptions_api: false,
        },
    );
    let response = app
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/images/generations")
                .header("content-type", "application/json")
                .body(body_string("{"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let _ = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();

    let state = monitor.snapshot();
    assert_eq!(state.recent.len(), 1);
    assert_eq!(state.recent[0].endpoint.label(), "images");
    assert_eq!(state.recent[0].codex_source.as_deref(), Some("chatgpt"));
    assert_eq!(state.recent[0].status, RequestStatus::Failed);
    assert!(state.recent[0].session_seq.is_none());
    assert!(state.recent[0].traffic_capture_path.is_none());
}

#[tokio::test]
async fn image_edit_accepts_multipart_and_validates_fields() {
    let app = app_with_features(
        Arc::new(Registry::with_default_alias()),
        None,
        AppFeatures {
            responses_api: false,
            images_api: true,
            transcriptions_api: false,
        },
    );
    let boundary = "ccp-image-test";
    let mut body = Vec::new();
    body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"image\"; filename=\"input.png\"\r\nContent-Type: image/png\r\n\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(b"\x89PNG\r\n\x1a\n");
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());

    let response = app
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/images/edits")
                .header(
                    "content-type",
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .body(Body::from(body))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let body: Value = serde_json::from_slice(
        &axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(body["error"]["param"], "prompt");
}

#[tokio::test]
async fn image_routes_are_independently_opt_in() {
    let disabled = app_with_features(
        Arc::new(Registry::with_default_alias()),
        None,
        AppFeatures {
            responses_api: false,
            images_api: false,
            transcriptions_api: false,
        },
    );
    let response = disabled
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/images/generations")
                .header("content-type", "application/json")
                .body(body_string("{"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);

    let enabled = app_with_features(
        Arc::new(Registry::with_default_alias()),
        None,
        AppFeatures {
            responses_api: false,
            images_api: true,
            transcriptions_api: false,
        },
    );
    let response = enabled
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/images/generations")
                .header("content-type", "application/json")
                .body(body_string("{"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn transcription_route_is_independently_opt_in_and_validates_multipart() {
    let disabled = app_with_features(
        Arc::new(Registry::with_default_alias()),
        None,
        AppFeatures {
            responses_api: false,
            images_api: false,
            transcriptions_api: false,
        },
    );
    let response = disabled
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/audio/transcriptions")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);

    let enabled = app_with_features(
        Arc::new(Registry::with_default_alias()),
        None,
        AppFeatures {
            responses_api: false,
            images_api: false,
            transcriptions_api: true,
        },
    );
    let boundary = "ccp-transcription-test";
    let body = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"model\"\r\n\r\ngpt-4o-mini-transcribe\r\n--{boundary}--\r\n"
    );
    let response = enabled
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/audio/transcriptions")
                .header(
                    "content-type",
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .body(Body::from(body))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let body: Value = serde_json::from_slice(
        &axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(body["error"]["param"], "file");
}

#[tokio::test]
async fn transcription_route_rejects_non_audio_uploads() {
    let app = app_with_features(
        Arc::new(Registry::with_default_alias()),
        None,
        AppFeatures {
            responses_api: false,
            images_api: false,
            transcriptions_api: true,
        },
    );
    let boundary = "ccp-transcription-type-test";
    let body = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"notes.txt\"\r\nContent-Type: text/plain\r\n\r\nnot audio\r\n--{boundary}--\r\n"
    );
    let response = app
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/audio/transcriptions")
                .header(
                    "content-type",
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .body(Body::from(body))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn native_responses_route_is_disabled_by_default_option() {
    let app = app_with_options(Arc::new(Registry::with_default_alias()), None, false);
    let response = app
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/responses")
                .header("content-type", "application/json")
                .body(body_string(r#"{"model":"gpt-5.4","input":"hello"}"#))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn enabled_native_responses_route_uses_openai_errors() {
    let app = app_with_options(Arc::new(Registry::with_default_alias()), None, true);
    let response = app
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/responses")
                .header("content-type", "application/json")
                .body(body_string("{"))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let body: Value = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap();
    assert!(body.get("type").is_none());
    assert_eq!(body["error"]["type"], "invalid_request_error");
    assert_eq!(body["error"]["code"], "invalid_json");
}

#[tokio::test]
async fn chat_completions_route_uses_responses_api_gate() {
    let disabled = app_with_options(Arc::new(Registry::with_default_alias()), None, false);
    let response = disabled
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/chat/completions")
                .header("content-type", "application/json")
                .body(body_string(
                    r#"{"model":"gpt-5.6-sol","messages":[{"role":"user","content":"hello"}]}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);

    let enabled = app_with_options(Arc::new(Registry::with_default_alias()), None, true);
    let response = enabled
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/chat/completions")
                .header("content-type", "application/json")
                .body(body_string("{"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let body: Value = serde_json::from_slice(
        &axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(body["error"]["type"], "invalid_request_error");
    assert_eq!(body["error"]["code"], "invalid_json");
}

#[tokio::test]
async fn openai_routes_reject_the_anthropic_provider_before_recording_a_session() {
    for (uri, session, request) in [
        (
            "/v1/chat/completions",
            "anthropic-chat-completions",
            json!({"model":"claude-toy","messages":[{"role":"user","content":"hello"}]}),
        ),
        (
            "/v1/responses",
            "anthropic-responses",
            json!({"model":"sonnet","input":"hello"}),
        ),
    ] {
        let monitor = MonitorHandle::new(10);
        let response = app_with_options(routed_registry(), Some(monitor.clone()), true)
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri(uri)
                    .header("content-type", "application/json")
                    .header("x-client-request-id", session)
                    .body(body_string(&request.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{uri}");
        let value: Value = serde_json::from_slice(
            &axum::body::to_bytes(response.into_body(), usize::MAX)
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(value["error"]["type"], "invalid_request_error");
        assert_eq!(
            value["error"]["message"],
            "provider 'anthropic' does not support OpenAI-compatible generation"
        );
        assert!(duolane::session::existing_session_now(Some(session)).is_none());
        let snapshot = monitor.snapshot();
        assert_eq!(snapshot.recent[0].session_seq, None);
        assert_eq!(snapshot.recent[0].provider, None);
    }
}

#[tokio::test]
async fn removed_backend_models_return_400_listing_supported_models() {
    for model in [
        "kimi-for-coding",
        "kimi-k2.6",
        "kimi-k3",
        "k2.6",
        "k3",
        "grok-4.5",
        "grok-4.7",
        "grok-composer-2.5-fast",
        "cursor",
        "cursor-agent",
        "cursor:gpt-5.5",
        "cursor-plan:gpt-5.5",
        "cursor-ask:gpt-5.5",
        "composer-2.5",
    ] {
        for (uri, request) in [
            (
                "/v1/messages",
                json!({"model":model,"messages":[{"role":"user","content":"hello"}]}),
            ),
            (
                "/v1/chat/completions",
                json!({"model":model,"messages":[{"role":"user","content":"hello"}]}),
            ),
            ("/v1/responses", json!({"model":model,"input":"hello"})),
        ] {
            let app = app_with_options(
                Arc::new(Registry::new(AliasProvider::Anthropic)),
                None,
                true,
            );
            let response = app
                .oneshot(
                    Request::builder()
                        .method(Method::POST)
                        .uri(uri)
                        .header("content-type", "application/json")
                        .body(body_string(&request.to_string()))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{uri} {model}");
            let body = error_body(response).await;
            let message = body["error"]["message"].as_str().unwrap_or("");
            assert!(
                message.contains(&format!("Unknown model \"{model}\"")),
                "{uri} {message}"
            );
            if uri == "/v1/messages" {
                assert!(message.contains("Supported:"), "{uri} {message}");
                assert!(message.contains("claude-opus-5-5"), "{uri} {message}");
            } else {
                assert!(
                    message.contains("Supported: codex:")
                        || message.contains("Not signed in: codex"),
                    "{uri} {message}"
                );
                assert!(!message.contains("anthropic:"), "{uri} {message}");
                assert!(!message.contains("claude-opus-5-5"), "{uri} {message}");
            }
        }
    }
}

#[tokio::test]
async fn chat_completions_validation_returns_openai_parameter_errors() {
    let app = app_with_options(Arc::new(Registry::with_default_alias()), None, true);
    let response = app
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/chat/completions")
                .header("content-type", "application/json")
                .body(body_string(
                    r#"{"model":"gpt-5.6-sol","messages":[{"role":"user","content":"hello"}],"max_tokens":100}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let body: Value = serde_json::from_slice(
        &axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(body["error"]["param"], "max_tokens");
    assert_eq!(body["error"]["code"], "unsupported_parameter");
}

#[tokio::test]
async fn unknown_routes_use_anthropic_not_found_error() {
    let app = app(Arc::new(Registry::with_default_alias()));
    let response = app
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri("/nope")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    let body: Value = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap();
    assert_eq!(body["type"].as_str().unwrap_or(""), "error");
}

#[tokio::test]
async fn monitor_records_successful_request_events() {
    let monitor = MonitorHandle::new(10);
    let app = app_with_monitor(
        Arc::new(Registry::with_default_alias()),
        Some(monitor.clone()),
    );
    let response = app
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/messages/count_tokens")
                .header("content-type", "application/json")
                .header("x-claude-code-session-id", "project-session")
                .body(body_string(
                    r##"{"model":"gpt-5.4","messages":[{"role":"user","content":"hello"}],"system":[{"type":"text","text":"x-anthropic-billing-header: cc_version=2.1.177.45c"},{"type":"text","text":"You are a Claude agent, built on Anthropic's Claude Agent SDK.","cache_control":{"type":"ephemeral"}},{"type":"text","text":"\nYou are an interactive agent.\n\n# Environment\nYou have been invoked in the following environment: \n - Primary working directory: /projects/example\n - Is a git repository: true","cache_control":{"type":"ephemeral"}}],"output_config":{"effort":"high"}}"##,
                ))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    let state = monitor.snapshot();
    assert_eq!(state.active.len(), 1);
    assert!(state.recent.is_empty());

    let _body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    let state = monitor.snapshot();
    assert!(state.active.is_empty());
    assert_eq!(state.recent.len(), 1);
    assert_eq!(state.recent[0].status, RequestStatus::Completed);
    assert_eq!(state.recent[0].http_status, Some(200));
    assert_eq!(
        state.recent[0].session_id.as_deref(),
        Some("project-session")
    );
    assert!(state.recent[0].session_seq.is_some());
    assert_eq!(state.recent[0].project.as_deref(), Some("example"));
    assert_eq!(state.sessions[0].project.as_deref(), Some("example"));
    assert_eq!(state.recent[0].provider.as_deref(), Some("codex"));
    assert_eq!(state.recent[0].model.as_deref(), Some("gpt-5.4"));
    assert_eq!(state.recent[0].effort.as_deref(), Some("high"));
    assert!(state.recent[0].input_tokens.is_some());
}

#[tokio::test]
async fn monitor_records_invalid_json_failure() {
    let monitor = MonitorHandle::new(10);
    let app = app_with_monitor(
        Arc::new(Registry::with_default_alias()),
        Some(monitor.clone()),
    );
    let response = app
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/messages")
                .body(body_string("{"))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let state = monitor.snapshot();
    assert!(state.active.is_empty());
    assert_eq!(state.recent[0].status, RequestStatus::Failed);
    assert_eq!(state.recent[0].http_status, Some(400));
    let error = state.recent[0].error.as_deref().unwrap_or("");
    assert!(error.starts_with("Invalid JSON:"));
}

#[tokio::test]
async fn monitor_records_unknown_model_failure() {
    let monitor = MonitorHandle::new(10);
    let app = app_with_monitor(
        Arc::new(Registry::with_default_alias()),
        Some(monitor.clone()),
    );
    let response = app
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/messages")
                .header("content-type", "application/json")
                .body(body_string(
                    r#"{"messages":[{"role":"user","content":"hello"}],"model":"not-a-model"}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let state = monitor.snapshot();
    assert!(state.active.is_empty());
    assert_eq!(state.recent[0].status, RequestStatus::Failed);
    assert_eq!(state.recent[0].http_status, Some(400));
    let error = state.recent[0].error.as_deref().unwrap_or("");
    assert!(error.starts_with("Unknown model \"not-a-model\""));
    assert!(error.contains("Supported:"));
}

async fn get_models(app: axum::Router, uri: &str) -> (StatusCode, Value) {
    let response = app
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri(uri)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    let value: Value = serde_json::from_slice(&bytes).unwrap();
    (status, value)
}

#[tokio::test]
async fn models_endpoint_lists_supported_models() {
    let app = app(Arc::new(Registry::with_default_alias()));
    let (status, value) = get_models(app, "/v1/models").await;

    assert_eq!(status, StatusCode::OK);
    let data = value["data"].as_array().unwrap();
    assert!(!data.is_empty());
    let ids: Vec<&str> = data.iter().map(|m| m["id"].as_str().unwrap()).collect();
    assert!(ids.contains(&"gpt-5.6-sol"));
    assert!(ids.contains(&"gpt-6.1-sol"));
    assert!(ids.contains(&"gpt-6.1-sol-fast"));
    assert!(ids.contains(&"gpt-6.1-terra"));
    assert!(ids.contains(&"gpt-6.1-terra-fast"));
    assert!(ids.contains(&"gpt-6-astra-ultrafast"));
    assert!(ids.contains(&"gpt-6.1-sol-ultrafast"));
    assert!(!ids.contains(&"gpt-6-sol-ultrafast"));
    for entry in data {
        assert_eq!(entry["type"], "model");
        assert!(entry["display_name"].as_str().is_some());
    }
    assert_eq!(value["has_more"], json!(false));
    assert_eq!(value["first_id"], data[0]["id"]);
    assert_eq!(value["last_id"], data[data.len() - 1]["id"]);
}

#[tokio::test]
async fn models_endpoint_lists_only_claude_and_codex_models() {
    let app = app(Arc::new(Registry::with_default_alias()));
    let (status, value) = get_models(app, "/v1/models").await;

    assert_eq!(status, StatusCode::OK);
    let data = value["data"].as_array().unwrap();
    let mut providers = std::collections::BTreeSet::new();
    for entry in data {
        let id = entry["id"].as_str().unwrap();
        let display_name = entry["display_name"].as_str().unwrap();
        let provider = display_name
            .strip_prefix(id)
            .and_then(|rest| rest.strip_prefix(" ("))
            .and_then(|rest| rest.strip_suffix(')'))
            .unwrap();
        providers.insert(provider.to_string());
    }
    assert_eq!(
        providers.into_iter().collect::<Vec<_>>(),
        ["anthropic", "codex"]
    );
}

#[tokio::test]
async fn models_endpoint_includes_claude_prefixed_aliases_for_discovery() {
    let app = app(Arc::new(Registry::with_default_alias()));
    let (status, value) = get_models(app, "/v1/models?limit=1000").await;

    assert_eq!(status, StatusCode::OK);
    let ids: Vec<&str> = value["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["id"].as_str().unwrap())
        .collect();
    assert!(ids.iter().any(|id| id.starts_with("claude-")));
    assert!(ids.contains(&"claude-opus-5"));
}

#[tokio::test]
async fn models_endpoint_respects_limit() {
    let app = app(Arc::new(Registry::with_default_alias()));
    let (status, value) = get_models(app, "/v1/models?limit=2").await;

    assert_eq!(status, StatusCode::OK);
    let data = value["data"].as_array().unwrap();
    assert_eq!(data.len(), 2);
    assert_eq!(value["has_more"], json!(true));
    assert_eq!(value["last_id"], data[1]["id"]);
}

#[tokio::test]
async fn models_endpoint_tolerates_unknown_query_params() {
    let app = app(Arc::new(Registry::with_default_alias()));
    let (status, _) = get_models(app, "/v1/models?limit=1000&after_id=x").await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn models_endpoint_chatgpt_order_lists_codex_when_signed_out() {
    use duolane::providers::codex::source_startup::StartupInput;
    let dir = tempfile::tempdir().unwrap();
    let registry = Registry::for_serve_with_input(
        AliasProvider::Anthropic,
        StartupInput {
            config_dir: dir.path().to_owned(),
            order: Some("chatgpt".into()),
            key: None,
            base_url: None,
        },
    )
    .await
    .unwrap();
    let (_, value) = get_models(app(Arc::new(registry)), "/v1/models").await;
    assert!(
        value["data"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["id"] == "gpt-6.1-sol")
    );
}

#[tokio::test]
async fn models_endpoint_uses_selected_api_catalog() {
    use duolane::providers::codex::source_startup::StartupInput;
    let dir = tempfile::tempdir().unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/v1", listener.local_addr().unwrap());
    let upstream = axum::Router::new().route(
        "/v1/models",
        axum::routing::get(|| async { axum::Json(json!({"data": [{"id": "gpt-99-sol"}]})) }),
    );
    let server = tokio::spawn(async move { axum::serve(listener, upstream).await.unwrap() });
    let registry = Registry::for_serve_with_input(
        AliasProvider::Anthropic,
        StartupInput {
            config_dir: dir.path().to_owned(),
            order: Some("api-key".into()),
            key: Some("toy-key".into()),
            base_url: Some(base.into()),
        },
    )
    .await
    .unwrap();
    assert_eq!(
        registry
            .provider_for_model("gpt-99-sol", None)
            .unwrap()
            .name(),
        "codex"
    );
    assert_eq!(
        registry
            .translated_provider_for_model("gpt-99-sol", None)
            .unwrap()
            .name(),
        "codex"
    );
    assert!(
        registry
            .translated_provider_for_model("gpt-98-sol", None)
            .is_some()
    );
    let (_, value) = get_models(app(Arc::new(registry)), "/v1/models").await;
    let ids: Vec<_> = value["data"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v["id"].as_str())
        .collect();
    assert!(ids.contains(&"gpt-99-sol"));
    assert!(!ids.contains(&"gpt-5.5"));
    server.abort();
}

#[tokio::test]
async fn models_endpoint_distinguishes_empty_unknown_and_excluded_catalogs() {
    use duolane::providers::codex::source_startup::StartupInput;
    use std::sync::atomic::{AtomicUsize, Ordering};
    let dir = tempfile::tempdir().unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/v1", listener.local_addr().unwrap());
    let count = Arc::new(AtomicUsize::new(0));
    let seen = count.clone();
    let upstream = axum::Router::new().route(
        "/v1/models",
        axum::routing::get(move || {
            let seen = seen.clone();
            async move {
                let n = seen.fetch_add(1, Ordering::SeqCst);
                if n == 0 {
                    (StatusCode::OK, axum::Json(json!({"data": []})))
                } else {
                    (StatusCode::SERVICE_UNAVAILABLE, axum::Json(json!({})))
                }
            }
        }),
    );
    let server = tokio::spawn(async move { axum::serve(listener, upstream).await.unwrap() });
    for (order, key, expected, requests) in [
        ("api-key", Some("toy-key"), false, 1),
        ("api-key", Some("toy-key"), true, 2),
        ("chatgpt", Some("toy-key"), true, 2),
        ("api-key", None, false, 2),
    ] {
        let registry = Registry::for_serve_with_input(
            AliasProvider::Anthropic,
            StartupInput {
                config_dir: dir.path().to_owned(),
                order: Some(order.into()),
                key: key.map(Into::into),
                base_url: Some(base.clone().into()),
            },
        )
        .await
        .unwrap();
        assert!(
            registry
                .translated_provider_for_model("gpt-99-sol", None)
                .is_some()
        );
        let (_, value) = get_models(app(Arc::new(registry)), "/v1/models").await;
        let found = value["data"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v["id"] == "gpt-5.5");
        assert_eq!(found, expected);
        assert_eq!(count.load(Ordering::SeqCst), requests);
    }
    server.abort();
}

#[tokio::test]
async fn models_endpoint_codex_claude_aliases_require_a_usable_source() {
    use duolane::providers::codex::source_startup::StartupInput;
    let dir = tempfile::tempdir().unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/v1", listener.local_addr().unwrap());
    use std::sync::atomic::{AtomicUsize, Ordering};
    let count = Arc::new(AtomicUsize::new(0));
    let upstream = axum::Router::new().route(
        "/v1/models",
        axum::routing::get(move || {
            let count = count.clone();
            async move {
                let ids = if count.fetch_add(1, Ordering::SeqCst) == 0 {
                    json!([])
                } else {
                    json!([{"id": "gpt-6-sol"}])
                };
                axum::Json(json!({"data": ids}))
            }
        }),
    );
    let server = tokio::spawn(async move { axum::serve(listener, upstream).await.unwrap() });
    for expected in [false, true] {
        let registry = Registry::for_serve_with_input(
            AliasProvider::Codex,
            StartupInput {
                config_dir: dir.path().to_owned(),
                order: Some("api-key".into()),
                key: Some("toy-key".into()),
                base_url: Some(base.clone().into()),
            },
        )
        .await
        .unwrap();
        let (_, value) = get_models(app(Arc::new(registry)), "/v1/models").await;
        let data = value["data"].as_array().unwrap();
        assert!(
            data.iter()
                .any(|v| v["id"] == "opus" && v["display_name"] == "opus (anthropic)")
        );
        assert_eq!(
            data.iter()
                .any(|v| v["id"] == "opus" && v["display_name"] == "opus (codex)"),
            expected
        );
        assert!(
            !data
                .iter()
                .any(|v| v["id"] == "sonnet" && v["display_name"] == "sonnet (codex)")
        );
    }
    server.abort();
}

#[tokio::test]
async fn api_only_messages_selects_api_and_never_chatgpt_without_key() {
    use duolane::providers::codex::source_startup::StartupInput;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    let dir = tempfile::tempdir().unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/v1", listener.local_addr().unwrap());
    let calls = Arc::new(AtomicUsize::new(0));
    let valid = Arc::new(AtomicBool::new(true));
    let upstream = axum::Router::new()
        .route("/v1/models", axum::routing::get(|| async { axum::Json(json!({"data":[{"id":"gpt-99-sol"},{"id":"gpt-99-luna"}]})) }))
        .route("/v1/responses", axum::routing::post({
            let calls = calls.clone();
            let valid = valid.clone();
            move |headers: axum::http::HeaderMap, axum::Json(body): axum::Json<Value>| {
                let calls = calls.clone();
                let valid = valid.clone();
                async move {
                    calls.fetch_add(1, Ordering::SeqCst);
                    let expected = if calls.load(Ordering::SeqCst) == 1 { "gpt-99-sol" } else { "gpt-99-luna" };
                    valid.fetch_and(headers.get("authorization").and_then(|v| v.to_str().ok()) == Some("Bearer toy-key") && body["model"] == expected, Ordering::SeqCst);
                    concat!(
                        "data: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"type\":\"message\"}}\n\n",
                        "data: {\"type\":\"response.output_text.delta\",\"output_index\":0,\"delta\":\"hello\"}\n\n",
                        "data: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"type\":\"message\"}}\n\n",
                        "data: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\",\"usage\":{\"input_tokens\":5,\"output_tokens\":2}}}\n\n")
                }
            }
        }));
    let server = tokio::spawn(async move { axum::serve(listener, upstream).await.unwrap() });
    for (key, model, expected) in [
        (Some("toy-key"), "gpt-99-sol", StatusCode::OK),
        (None, "gpt-99-sol", StatusCode::UNAUTHORIZED),
    ] {
        let registry = Registry::for_serve_with_input(
            AliasProvider::Anthropic,
            StartupInput {
                config_dir: dir.path().to_owned(),
                order: Some("api-key".into()),
                key: key.map(Into::into),
                base_url: Some(base.clone().into()),
            },
        )
        .await
        .unwrap();
        let router = app(Arc::new(registry));
        if key.is_some() {
            let request = Request::builder().method(Method::POST).uri("/v1/messages").header("content-type", "application/json").body(Body::from(json!({"model":"gpt-99-sol", "messages":[{"role":"user","content":"hello"}], "system":[{"type":"text","text":"You are a security monitor for autonomous AI coding agents."}]}).to_string())).unwrap();
            let unavailable = messages_response(router.clone(), "gpt-98-sol").await;
            assert_eq!(unavailable.status(), StatusCode::BAD_REQUEST);
            let regular = messages_response(router.clone(), model).await;
            assert_eq!(regular.status(), StatusCode::OK);
            let response = router.oneshot(request).await.unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            continue;
        }
        let response = messages_response(router, model).await;
        assert_eq!(response.status(), expected);
        if key.is_none() {
            let bytes = axum::body::to_bytes(response.into_body(), 4096)
                .await
                .unwrap();
            let value: Value = serde_json::from_slice(&bytes).unwrap();
            assert!(
                value["error"]["message"]
                    .as_str()
                    .is_some_and(|message| message.contains("duolane codex auth key set"))
            );
        }
    }
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert!(valid.load(Ordering::SeqCst));
    server.abort();
}

#[tokio::test]
async fn mixed_order_api_context_error_is_final() {
    use duolane::providers::codex::source_startup::StartupInput;
    use std::sync::atomic::{AtomicUsize, Ordering};
    let dir = tempfile::tempdir().unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/v1", listener.local_addr().unwrap());
    let calls = Arc::new(AtomicUsize::new(0));
    let upstream = axum::Router::new()
        .route("/v1/models", axum::routing::get(|| async { axum::Json(json!({"data":[{"id":"gpt-99-sol"}]})) }))
        .route("/v1/responses", axum::routing::post({
            let calls = calls.clone();
            move || {
                let calls = calls.clone();
                async move {
                    calls.fetch_add(1, Ordering::SeqCst);
                    (StatusCode::BAD_REQUEST, axum::Json(json!({"error":{"code":"context_length_exceeded","message":"context length exceeded"}})))
                }
            }
        }));
    let server = tokio::spawn(async move { axum::serve(listener, upstream).await.unwrap() });
    let registry = Registry::for_serve_with_input(
        AliasProvider::Anthropic,
        StartupInput {
            config_dir: dir.path().to_owned(),
            order: Some("api-key,chatgpt".into()),
            key: Some("toy-key".into()),
            base_url: Some(base.into()),
        },
    )
    .await
    .unwrap();
    let response = messages_response(app(Arc::new(registry)), "gpt-99-sol").await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    server.abort();
}

#[tokio::test]
async fn missing_selected_credentials_give_order_appropriate_commands() {
    use duolane::providers::codex::source_startup::StartupInput;
    for (order, login) in [("api-key", false), ("chatgpt,api-key", true)] {
        let dir = tempfile::tempdir().unwrap();
        let registry = Registry::for_serve_with_input(
            AliasProvider::Anthropic,
            StartupInput {
                config_dir: dir.path().to_owned(),
                order: Some(order.into()),
                key: None,
                base_url: Some("http://127.0.0.1:1/v1".into()),
            },
        )
        .await
        .unwrap();
        let response = messages_response(app(Arc::new(registry)), "sol").await;
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        let bytes = axum::body::to_bytes(response.into_body(), 4096)
            .await
            .unwrap();
        let value: Value = serde_json::from_slice(&bytes).unwrap();
        let message = value["error"]["message"].as_str().unwrap();
        assert!(message.contains("duolane codex auth key set"));
        assert!(message.contains("duolane codex auth order"));
        assert_eq!(message.contains("codex login"), login);
    }
}

#[tokio::test]
async fn api_only_chat_routes_exact_model_and_rejects_missing_key_and_invalid_fields() {
    use duolane::providers::codex::source_startup::StartupInput;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    let dir = tempfile::tempdir().unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/v1", listener.local_addr().unwrap());
    let calls = Arc::new(AtomicUsize::new(0));
    let valid = Arc::new(AtomicBool::new(true));
    let upstream = axum::Router::new()
        .route("/v1/models", axum::routing::get(|| async { axum::Json(json!({"data":[{"id":"gpt-99-sol"}]})) }))
        .route("/v1/responses", axum::routing::post({
            let calls = calls.clone();
            let valid = valid.clone();
            move |headers: axum::http::HeaderMap, axum::Json(body): axum::Json<Value>| {
                let calls = calls.clone();
                let valid = valid.clone();
                async move {
                    calls.fetch_add(1, Ordering::SeqCst);
                    valid.fetch_and(headers.get("authorization").and_then(|v| v.to_str().ok()) == Some("Bearer toy-key") && body["model"] == "gpt-99-sol", Ordering::SeqCst);
                    concat!("data: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"type\":\"message\"}}\n\n", "data: {\"type\":\"response.output_text.delta\",\"output_index\":0,\"delta\":\"hello\"}\n\n", "data: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"type\":\"message\"}}\n\n", "data: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\",\"usage\":{\"input_tokens\":5,\"output_tokens\":2}}}\n\n")
                }
            }
        }));
    let server = tokio::spawn(async move { axum::serve(listener, upstream).await.unwrap() });
    for key in [Some("toy-key"), None] {
        let registry = Registry::for_serve_with_input(
            AliasProvider::Anthropic,
            StartupInput {
                config_dir: dir.path().to_owned(),
                order: Some("api-key".into()),
                key: key.map(Into::into),
                base_url: Some(base.clone().into()),
            },
        )
        .await
        .unwrap();
        let router = app_with_options(Arc::new(registry), None, true);
        for (invalid, streaming) in [(false, false), (true, false), (false, true)] {
            if key.is_none() && (invalid || streaming) {
                continue;
            }
            let mut body =
                json!({"model":"gpt-99-sol","messages":[{"role":"user","content":"hello"}]});
            if invalid {
                body["max_tokens"] = json!(5);
            }
            if streaming {
                body["stream"] = json!(true);
            }
            let response = router
                .clone()
                .oneshot(
                    Request::builder()
                        .method(Method::POST)
                        .uri("/v1/chat/completions")
                        .header("content-type", "application/json")
                        .body(Body::from(body.to_string()))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(
                response.status(),
                if key.is_none() {
                    StatusCode::UNAUTHORIZED
                } else if invalid {
                    StatusCode::BAD_REQUEST
                } else {
                    StatusCode::OK
                }
            );
            let bytes = axum::body::to_bytes(response.into_body(), 65536)
                .await
                .unwrap();
            if streaming {
                let text = std::str::from_utf8(&bytes).unwrap();
                assert!(text.contains("chat.completion.chunk"));
                assert!(text.contains("data: [DONE]"));
            } else {
                let value: Value = serde_json::from_slice(&bytes).unwrap();
                if key.is_none() {
                    assert_eq!(value["error"]["type"], "authentication_error");
                    let message = value["error"]["message"].as_str().unwrap();
                    assert!(message.contains("duolane codex auth key set"));
                    assert!(message.contains("duolane codex auth order"));
                } else if !invalid {
                    assert_eq!(value["object"], "chat.completion");
                }
            }
        }
    }
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert!(valid.load(Ordering::SeqCst));
    server.abort();
}

#[tokio::test]
async fn api_only_chat_quota_cache_and_exhausted_retry_are_safe() {
    use duolane::providers::codex::source_startup::StartupInput;
    use std::sync::atomic::{AtomicUsize, Ordering};
    for quota in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/v1", listener.local_addr().unwrap());
        let calls = Arc::new(AtomicUsize::new(0));
        let count = calls.clone();
        let upstream = axum::Router::new()
            .route(
                "/v1/models",
                axum::routing::get(|| async { axum::Json(json!({"data":[{"id":"gpt-99-sol"}]})) }),
            )
            .route(
                "/v1/responses",
                axum::routing::post(move || {
                    let count = count.clone();
                    async move {
                        count.fetch_add(1, Ordering::SeqCst);
                        if quota {
                            (
                                StatusCode::TOO_MANY_REQUESTS,
                                [("retry-after", "120")],
                                axum::Json(json!({"error":{"code":"insufficient_quota"}})),
                            )
                        } else {
                            (
                                StatusCode::BAD_GATEWAY,
                                [("retry-after", "120")],
                                axum::Json(json!({"error":{"type":"server_error"}})),
                            )
                        }
                    }
                }),
            );
        let server = tokio::spawn(async move { axum::serve(listener, upstream).await.unwrap() });
        let registry = Registry::for_serve_with_input(
            AliasProvider::Anthropic,
            StartupInput {
                config_dir: dir.path().to_owned(),
                order: Some("api-key".into()),
                key: Some("toy-key".into()),
                base_url: Some(base.into()),
            },
        )
        .await
        .unwrap();
        let router = app_with_options(Arc::new(registry), None, true);
        for request_number in 0..if quota { 2 } else { 1 } {
            let response = router.clone().oneshot(Request::builder().method(Method::POST).uri("/v1/chat/completions").header("content-type", "application/json").body(Body::from(json!({"model":"gpt-99-sol","messages":[{"role":"user","content":"hello"}]}).to_string())).unwrap()).await.unwrap();
            assert_eq!(
                response.status(),
                if quota {
                    StatusCode::TOO_MANY_REQUESTS
                } else {
                    StatusCode::SERVICE_UNAVAILABLE
                }
            );
            if !quota || request_number == 1 {
                assert_eq!(response.headers()["x-should-retry"], "false");
            }
            if quota && request_number == 1 {
                assert_eq!(
                    response.headers()["anthropic-ratelimit-unified-status"],
                    "rejected"
                );
                assert!(
                    response
                        .headers()
                        .contains_key("anthropic-ratelimit-unified-reset")
                );
                assert!(!response.headers().contains_key("retry-after"));
                assert!(
                    !response
                        .headers()
                        .contains_key("anthropic-ratelimit-unified-representative-claim")
                );
            }
        }
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        server.abort();
    }
}

#[tokio::test]
async fn api_only_chat_empty_catalog_and_typed_upstream_errors_are_safe() {
    use duolane::providers::codex::source_startup::StartupInput;
    use std::sync::atomic::{AtomicUsize, Ordering};
    for case in 0..3 {
        let dir = tempfile::tempdir().unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/v1", listener.local_addr().unwrap());
        let calls = Arc::new(AtomicUsize::new(0));
        let count = calls.clone();
        let upstream = axum::Router::new()
            .route("/v1/models", axum::routing::get(move || async move { axum::Json(json!({"data": if case == 0 { json!([]) } else { json!([{"id":"gpt-99-sol"}]) }})) }))
            .route("/v1/responses", axum::routing::post(move || {
                let count = count.clone();
                async move {
                    count.fetch_add(1, Ordering::SeqCst);
                    if case == 1 { (StatusCode::BAD_REQUEST, axum::Json(json!({"error":{"code":"context_length_exceeded", "message":"private upstream sentinel"}}))) }
                    else { (StatusCode::FORBIDDEN, axum::Json(json!({"error":{"type":"invalid_request_error", "message":"private upstream sentinel"}}))) }
                }
            }));
        let server = tokio::spawn(async move { axum::serve(listener, upstream).await.unwrap() });
        let registry = Registry::for_serve_with_input(
            AliasProvider::Anthropic,
            StartupInput {
                config_dir: dir.path().to_owned(),
                order: Some("api-key".into()),
                key: Some("toy-key".into()),
                base_url: Some(base.into()),
            },
        )
        .await
        .unwrap();
        let response = app_with_options(Arc::new(registry), None, true).oneshot(Request::builder().method(Method::POST).uri("/v1/chat/completions").header("content-type", "application/json").body(Body::from(json!({"model":"gpt-99-sol","messages":[{"role":"user","content":"hello"}]}).to_string())).unwrap()).await.unwrap();
        assert_eq!(
            response.status(),
            if case == 2 {
                StatusCode::FORBIDDEN
            } else {
                StatusCode::BAD_REQUEST
            }
        );
        let bytes = axum::body::to_bytes(response.into_body(), 4096)
            .await
            .unwrap();
        let value: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(
            value["error"]["type"],
            if case == 2 {
                "permission_error"
            } else {
                "invalid_request_error"
            }
        );
        assert!(
            !value["error"]["message"]
                .as_str()
                .unwrap()
                .contains("private upstream sentinel")
        );
        assert_eq!(calls.load(Ordering::SeqCst), usize::from(case != 0));
        server.abort();
    }
}
