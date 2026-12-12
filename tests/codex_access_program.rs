#[path = "support/hermetic.rs"]
mod hermetic;

use axum::{
    Json, Router,
    body::Body,
    http::{Request, StatusCode},
};
use duolane::{
    config::AliasProvider,
    providers::codex::source_startup::StartupInput,
    registry::Registry,
    server::{AppFeatures, app, app_with_features},
};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use tokio::net::TcpListener;
use tower::ServiceExt;

const SSE: &str = "data: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"type\":\"message\"}}\n\ndata: {\"type\":\"response.output_text.delta\",\"output_index\":0,\"delta\":\"hello\"}\n\ndata: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"type\":\"message\"}}\n\ndata: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_1\",\"usage\":{\"input_tokens\":1,\"output_tokens\":1}}}\n\n";

fn setup(dir: &std::path::Path, base: &str, transport: &str) {
    std::fs::write(dir.join("models_cache.json"), json!({"models":[
        {"slug":"gpt-99-full","supported_in_api":true,"visibility":"list","use_responses_lite":false,"available_access_programs":{"cyber":["standard","daybreak_blue"]}},
        {"slug":"gpt-99-lite","supported_in_api":true,"visibility":"list","use_responses_lite":true,"available_access_programs":{"cyber":["standard","daybreak_blue"]}}
    ]}).to_string()).unwrap();
    let auth = dir.join("auth.json");
    std::fs::write(&auth, json!({"tokens":{"access_token":"toy-access","refresh_token":"toy-refresh","account_id":"toy-account"}}).to_string()).unwrap();
    unsafe {
        std::env::set_var("DUOLANE_CODEX_AUTH_FILE", auth);
        std::env::set_var("DUOLANE_CODEX_BASE_URL", base);
        std::env::set_var("DUOLANE_CODEX_TRANSPORT", transport);
        std::env::set_var("NO_PROXY", "127.0.0.1,localhost");
    }
}

async fn router(dir: &std::path::Path) -> Router {
    app(Arc::new(
        Registry::for_serve_with_input(
            AliasProvider::Anthropic,
            StartupInput {
                config_dir: dir.to_owned(),
                order: Some("chatgpt".into()),
                key: None,
                base_url: None,
            },
        )
        .await
        .unwrap(),
    ))
}

async fn messages(router: &Router, model: &str, stream: bool) {
    let request = Request::post("/v1/messages").header("content-type", "application/json").body(Body::from(json!({"model":model,"max_tokens":32,"stream":stream,"messages":[{"role":"user","content":"hello"}]}).to_string())).unwrap();
    let response = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        router.clone().oneshot(request),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let _ = axum::body::to_bytes(response.into_body(), 65536)
        .await
        .unwrap();
}

#[tokio::test]
async fn moved_sol_must_be_eligible() {
    let dir = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/responses", listener.local_addr().unwrap());
    setup(dir.path(), &base, "http");
    std::fs::write(dir.path().join("models_cache.json"), json!({"models":[
        {"slug":"gpt-6.3-sol","supported_in_api":false,"visibility":"list","use_responses_lite":false},
        {"slug":"gpt-6.9-luna","supported_in_api":true,"visibility":"list","use_responses_lite":true}
    ]}).to_string()).unwrap();
    std::fs::write(
        dir.path().join("config.json"),
        r#"{"codex":{"pinVersion":{"sol":"6.3"}}}"#,
    )
    .unwrap();
    unsafe {
        std::env::set_var("CODEX_HOME", dir.path());
        std::env::set_var("DUOLANE_CONFIG_DIR", dir.path());
        std::env::remove_var("DUOLANE_CODEX_PIN_VERSION");
    }
    let router = router(dir.path()).await;
    let request = Request::post("/v1/messages")
        .header("content-type", "application/json")
        .body(Body::from(json!({"model":"luna","max_tokens":32,"messages":[{"role":"user","content":"hello"}],"tools":[{"type":"web_search_20250305","name":"web_search"}]}).to_string()))
        .unwrap();
    let response =
        tokio::time::timeout(std::time::Duration::from_secs(10), router.oneshot(request))
            .await
            .unwrap()
            .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        listener.into_std().unwrap().accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

#[tokio::test]
async fn denied_luna_is_not_rescued_by_search_move() {
    let dir = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/responses", listener.local_addr().unwrap());
    setup(dir.path(), &base, "http");
    std::fs::write(dir.path().join("models_cache.json"), json!({"models":[
        {"slug":"gpt-6.3-sol","supported_in_api":true,"visibility":"list","use_responses_lite":false},
        {"slug":"gpt-6.3-luna","supported_in_api":false,"visibility":"list","use_responses_lite":true}
    ]}).to_string()).unwrap();
    std::fs::write(
        dir.path().join("config.json"),
        r#"{"codex":{"pinVersion":{"luna":"6.3"}}}"#,
    )
    .unwrap();
    unsafe {
        std::env::set_var("CODEX_HOME", dir.path());
        std::env::set_var("DUOLANE_CONFIG_DIR", dir.path());
        std::env::remove_var("DUOLANE_CODEX_PIN_VERSION");
    }
    let router = router(dir.path()).await;
    let request = Request::post("/v1/messages")
        .header("content-type", "application/json")
        .body(Body::from(json!({"model":"luna","max_tokens":32,"messages":[{"role":"user","content":"hello"}],"tools":[{"type":"web_search_20250305","name":"web_search"}]}).to_string()))
        .unwrap();
    let response =
        tokio::time::timeout(std::time::Duration::from_secs(10), router.oneshot(request))
            .await
            .unwrap()
            .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        listener.into_std().unwrap().accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

#[tokio::test]
async fn access_program_http_wire() {
    let dir = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/responses", listener.local_addr().unwrap());
    let captured = Arc::new(Mutex::new(Vec::new()));
    let upstream = Router::new().fallback({
        let captured = captured.clone();
        move |headers: http::HeaderMap, Json(body): Json<Value>| {
            let captured = captured.clone();
            async move {
                captured.lock().unwrap().push((
                    headers.contains_key("x-openai-internal-codex-responses-lite"),
                    body,
                ));
                ([("content-type", "text/event-stream")], SSE)
            }
        }
    });
    let server = tokio::spawn(async move { axum::serve(listener, upstream).await.unwrap() });
    setup(dir.path(), &base, "http");
    let router = router(dir.path()).await;
    for (selection, model, stream) in [
        ("standard", "gpt-99-full", false),
        ("daybreak_blue", "gpt-99-lite", true),
        ("server-default", "gpt-99-full", false),
    ] {
        unsafe {
            std::env::set_var("DUOLANE_CODEX_ACCESS_PROGRAM", selection);
        }
        messages(&router, model, stream).await;
    }
    let seen = captured.lock().unwrap();
    assert_eq!(seen.len(), 3);
    assert!(!seen[0].0);
    assert_eq!(seen[0].1["access_programs"]["cyber"], "standard");
    assert!(seen[1].0);
    assert_eq!(seen[1].1["access_programs"]["cyber"], "daybreak_blue");
    assert!(seen[2].1.get("access_programs").is_none());
    server.abort();
}

#[tokio::test]
async fn access_program_websocket_wire() {
    let dir = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/responses", listener.local_addr().unwrap());
    let (tx, rx) = tokio::sync::oneshot::channel();
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
        let text = ws.next().await.unwrap().unwrap().into_text().unwrap();
        let body: Value = serde_json::from_str(&text).unwrap();
        tx.send(body).unwrap();
        for event in SSE
            .split("\n\n")
            .filter_map(|part| part.strip_prefix("data: "))
        {
            ws.send(tokio_tungstenite::tungstenite::Message::text(event))
                .await
                .unwrap();
        }
    });
    setup(dir.path(), &base, "websocket");
    unsafe {
        std::env::set_var("DUOLANE_CODEX_ACCESS_PROGRAM", "daybreak_blue");
    }
    let router = router(dir.path()).await;
    messages(&router, "gpt-99-full", false).await;
    let body = tokio::time::timeout(std::time::Duration::from_secs(10), rx)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(body["type"], "response.create");
    assert_eq!(body["access_programs"]["cyber"], "daybreak_blue");
    assert!(body.get("stream").is_none());
    server.await.unwrap();
}

#[tokio::test]
async fn access_program_native_and_excluded_routes() {
    let dir = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/responses", listener.local_addr().unwrap());
    let captured = Arc::new(Mutex::new(Vec::new()));
    let upstream = Router::new().fallback({let captured = captured.clone(); move |Json(body): Json<Value>| {let captured = captured.clone(); async move {
        captured.lock().unwrap().push(body);
        Json(json!({"id":"resp_1","object":"response","status":"completed","output":[],"usage":{"input_tokens":1,"output_tokens":1}}))
    }}});
    let server = tokio::spawn(async move { axum::serve(listener, upstream).await.unwrap() });
    setup(dir.path(), &base, "http");
    unsafe {
        std::env::set_var("DUOLANE_CODEX_ACCESS_PROGRAM", "daybreak_blue");
    }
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
    let router = app_with_features(
        Arc::new(registry),
        None,
        AppFeatures {
            responses_api: true,
            images_api: false,
            transcriptions_api: false,
        },
    );
    for field in [
        Some(json!({"cyber":"standard"})),
        Some(json!({"cyber":"daybreak_blue","future":{"value":1}})),
        None,
    ] {
        let mut body = json!({"model":"gpt-99-full","input":"hello"});
        if let Some(field) = field {
            body["access_programs"] = field;
        }
        let request = Request::post("/v1/responses")
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap();
        let response = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            router.clone().oneshot(request),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
    }
    let seen = captured.lock().unwrap();
    assert_eq!(seen.len(), 3);
    assert_eq!(seen[0]["access_programs"], json!({"cyber":"standard"}));
    assert_eq!(
        seen[1]["access_programs"],
        json!({"cyber":"daybreak_blue","future":{"value":1}})
    );
    assert!(seen[2].get("access_programs").is_none());
    server.abort();
}

#[tokio::test]
async fn access_program_claude_passthrough_preserves_bytes_and_header() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let (tx, rx) = tokio::sync::oneshot::channel();
    let tx = Arc::new(Mutex::new(Some(tx)));
    let upstream = Router::new().fallback(move |headers: http::HeaderMap, body: axum::body::Bytes| { let tx = tx.clone(); async move {
        tx.lock().unwrap().take().unwrap().send((headers, body)).unwrap();
        Json(json!({"id":"msg_1","type":"message","role":"assistant","content":[],"model":"claude-opus-4-8","stop_reason":"end_turn","usage":{"input_tokens":1,"output_tokens":1}}))
    }});
    let server = tokio::spawn(async move { axum::serve(listener, upstream).await.unwrap() });
    unsafe {
        std::env::set_var("DUOLANE_ANTHROPIC_BASE_URL", base);
        std::env::set_var("DUOLANE_CODEX_ACCESS_PROGRAM", "daybreak_blue");
        std::env::set_var("NO_PROXY", "127.0.0.1,localhost");
    }
    let body = r#"{ "model" : "claude-opus-4-8", "max_tokens": 32, "messages" : [ { "role":"user", "content":"hello" } ] }"#;
    let request = Request::post("/v1/messages")
        .header("content-type", "application/json")
        .header("authorization", "Bearer toy-claude")
        .body(Body::from(body))
        .unwrap();
    let response = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        app(Arc::new(Registry::with_default_alias())).oneshot(request),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let (headers, actual) = tokio::time::timeout(std::time::Duration::from_secs(10), rx)
        .await
        .unwrap()
        .unwrap();
    assert!(actual.as_ref() == body.as_bytes());
    assert!(
        headers
            .get("authorization")
            .is_some_and(|value| value == "Bearer toy-claude")
    );
    server.abort();
}

#[tokio::test]
async fn access_program_api_key_omits_field_and_excluded_routes_skip_blue_gate() {
    let dir = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/v1", listener.local_addr().unwrap());
    let captured = Arc::new(Mutex::new(Vec::new()));
    let upstream = Router::new()
        .route(
            "/v1/models",
            axum::routing::get(|| async { Json(json!({"data":[{"id":"gpt-99-sol"}]})) }),
        )
        .fallback({
            let captured = captured.clone();
            move |Json(body): Json<Value>| {
                let captured = captured.clone();
                async move {
                    captured.lock().unwrap().push(body);
                    ([("content-type", "text/event-stream")], SSE)
                }
            }
        });
    let server = tokio::spawn(async move { axum::serve(listener, upstream).await.unwrap() });
    setup(dir.path(), &format!("{base}/responses"), "http");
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
    let router = app_with_features(
        Arc::new(registry),
        None,
        AppFeatures {
            responses_api: true,
            images_api: false,
            transcriptions_api: false,
        },
    );
    for selection in ["standard", "server-default"] {
        unsafe {
            std::env::set_var("DUOLANE_CODEX_ACCESS_PROGRAM", selection);
        }
        messages(&router, "gpt-99-sol", false).await;
    }
    unsafe {
        std::env::set_var("DUOLANE_CODEX_ACCESS_PROGRAM", "daybreak_blue");
    }
    let request = Request::post("/v1/messages/count_tokens")
        .header("content-type", "application/json")
        .body(Body::from(
            json!({"model":"gpt-5.5","messages":[{"role":"user","content":"hello"}]}).to_string(),
        ))
        .unwrap();
    let response = router.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    for (path, body) in [
        (
            "/v1/messages",
            json!({"model":"gpt-99-sol","max_tokens":32,"messages":[{"role":"user","content":"find it"}],"tools":[{"type":"web_search_20250305","name":"web_search"}],"tool_choice":{"type":"tool","name":"web_search"}}),
        ),
        (
            "/v1/chat/completions",
            json!({"model":"gpt-99-sol","messages":[{"role":"user","content":"hello"}]}),
        ),
    ] {
        let request = Request::post(path)
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap();
        let response = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            router.clone().oneshot(request),
        )
        .await
        .unwrap()
        .unwrap();
        let _ = axum::body::to_bytes(response.into_body(), 65536)
            .await
            .unwrap();
    }
    let seen = captured.lock().unwrap();
    assert_eq!(seen.len(), 4);
    assert!(
        seen.iter()
            .all(|body| body.get("access_programs").is_none())
    );
    server.abort();
}
