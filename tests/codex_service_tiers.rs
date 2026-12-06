#[path = "support/hermetic.rs"]
mod hermetic;

use axum::{
    Json, Router,
    body::Body,
    http::{Method, Request, StatusCode},
};
use duolane::{
    config::AliasProvider, providers::codex::source_startup::StartupInput, registry::Registry,
    server::app_with_options,
};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use tower::ServiceExt;

const SSE_OK: &str = concat!(
    "data: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"type\":\"message\"}}\n\n",
    "data: {\"type\":\"response.output_text.delta\",\"output_index\":0,\"delta\":\"ok\"}\n\n",
    "data: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"type\":\"message\"}}\n\n",
    "data: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_1\",\"status\":\"completed\",\"usage\":{\"input_tokens\":5,\"output_tokens\":2}}}\n\n",
);

async fn post_messages(app: &Router, model: &str) -> StatusCode {
    let body = json!({
        "model": model,
        "messages": [{"role": "user", "content": "hi"}]
    });
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/messages")
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = resp.status();
    let _ = axum::body::to_bytes(resp.into_body(), 65536).await.unwrap();
    status
}

#[tokio::test]
async fn service_tiers_config_applies_to_codex_messages_and_rejects_invalid_entries() {
    let dir = tempfile::tempdir().unwrap();
    let auth = dir.path().join("auth.json");
    std::fs::write(
        &auth,
        serde_json::to_vec(&json!({
            "tokens": {
                "access_token": "toy-access",
                "refresh_token": "toy-refresh",
                "account_id": "toy-account"
            }
        }))
        .unwrap(),
    )
    .unwrap();

    let recorded = Arc::new(Mutex::new(Vec::<(String, Option<String>)>::new()));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let upstream_url = format!("http://{}/responses", listener.local_addr().unwrap());
    let router = Router::new().fallback({
        let recorded = recorded.clone();
        move |Json(body): Json<Value>| {
            let recorded = recorded.clone();
            async move {
                let model = body["model"].as_str().unwrap_or_default().to_string();
                let tier = body
                    .get("service_tier")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                recorded.lock().unwrap().push((model, tier));
                ([("content-type", "text/event-stream")], SSE_OK)
            }
        }
    });
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

    unsafe {
        std::env::set_var("CODEX_HOME", dir.path());
        std::env::set_var("DUOLANE_CONFIG_DIR", dir.path());
        std::env::set_var("DUOLANE_STATE_DIR", dir.path());
        std::env::set_var("DUOLANE_CODEX_AUTH_FILE", &auth);
        std::env::set_var("DUOLANE_CODEX_BASE_URL", &upstream_url);
        std::env::set_var("DUOLANE_CODEX_TRANSPORT", "http");
        std::env::set_var("NO_PROXY", "127.0.0.1,localhost");
        std::env::remove_var("DUOLANE_CODEX_SERVICE_TIER");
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
    let app = app_with_options(Arc::new(registry), None, true);

    std::fs::write(
        dir.path().join("config.json"),
        r#"{"codex":{"serviceTiers":{"terra":"fast"}}}"#,
    )
    .unwrap();
    assert_eq!(post_messages(&app, "terra").await, StatusCode::OK);
    assert_eq!(
        *recorded.lock().unwrap(),
        vec![("gpt-6.1-terra".to_string(), Some("priority".to_string()))]
    );

    std::fs::write(
        dir.path().join("config.json"),
        r#"{"codex":{"serviceTiers":{"claude-sol":"fast"}}}"#,
    )
    .unwrap();
    assert_eq!(
        post_messages(&app, "terra-fast").await,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(recorded.lock().unwrap().len(), 1);

    server.abort();
}
