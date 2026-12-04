#[path = "support/hermetic.rs"]
mod hermetic;

use axum::{
    Json, Router,
    body::Body,
    http::{Method, Request, StatusCode},
    routing::{get, post},
};
use duolane::{
    config::AliasProvider,
    providers::codex::source_startup::StartupInput,
    registry::Registry,
    server::{app_with_options, serve_listeners_with_registry},
};
use serde_json::{Value, json};
use std::path::Path;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};
use tower::ServiceExt;

const SSE_OK: &str = concat!(
    "data: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"type\":\"message\"}}\n\n",
    "data: {\"type\":\"response.output_text.delta\",\"output_index\":0,\"delta\":\"ok\"}\n\n",
    "data: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"type\":\"message\"}}\n\n",
    "data: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_1\",\"status\":\"completed\",\"usage\":{\"input_tokens\":5,\"output_tokens\":2}}}\n\n",
);

const SSE_QUOTA: &str = "data: {\"type\":\"error\",\"status_code\":429,\"error\":{\"type\":\"usage_limit_reached\",\"message\":\"limit\",\"resets_in_seconds\":90}}\n\n";

fn write_catalog(dir: &Path, entries: &[(&str, bool)]) {
    let models: Vec<Value> = entries
        .iter()
        .map(|(slug, lite)| {
            json!({
                "slug": slug,
                "supported_in_api": true,
                "visibility": "list",
                "use_responses_lite": lite,
            })
        })
        .collect();
    std::fs::write(
        dir.join("models_cache.json"),
        serde_json::to_vec(&json!({ "models": models })).unwrap(),
    )
    .unwrap();
}

fn write_auth(dir: &Path) -> std::path::PathBuf {
    let auth = dir.join("auth.json");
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
    auth
}

fn log_entries(state_dir: &Path) -> (String, Vec<Value>) {
    let path = state_dir.join("duolane.log");
    let raw = std::fs::read_to_string(path).unwrap_or_default();
    let entries = raw
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .collect();
    (raw, entries)
}

async fn post_json(app: &Router, uri: &str, body: Value) {
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(uri)
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let _ = axum::body::to_bytes(resp.into_body(), 65536).await.unwrap();
}

#[tokio::test]
async fn pin_applies_to_messages_chat_completions_native_responses_and_auto_review() {
    let dir = tempfile::tempdir().unwrap();
    write_catalog(
        dir.path(),
        &[
            ("gpt-6-sol", true),
            ("gpt-6.1-sol", false),
            ("gpt-6.2-sol", false),
            ("gpt-6.2-terra", false),
            ("gpt-99-luna", true),
        ],
    );
    let auth = write_auth(dir.path());
    let chat_recorded = Arc::new(Mutex::new(Vec::<(String, Option<String>)>::new()));
    let chat_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let chat_url = format!("http://{}/responses", chat_listener.local_addr().unwrap());
    let chat_router = Router::new().fallback({
        let recorded = chat_recorded.clone();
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
    let chat_server =
        tokio::spawn(async move { axum::serve(chat_listener, chat_router).await.unwrap() });

    let api_recorded: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let api_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let api_url = format!("http://{}/v1", api_listener.local_addr().unwrap());
    let api_router = Router::new()
        .route(
            "/v1/models",
            get(|| async { Json(json!({"data":[{"id":"gpt-6.1-sol"},{"id":"gpt-6.2-sol"}]})) }),
        )
        .route(
            "/v1/responses",
            post({
                let recorded = api_recorded.clone();
                move |Json(body): Json<Value>| {
                    let recorded = recorded.clone();
                    async move {
                        recorded
                            .lock()
                            .unwrap()
                            .push(body["model"].as_str().unwrap_or_default().to_string());
                        (StatusCode::OK, SSE_OK)
                    }
                }
            }),
        );
    let api_server =
        tokio::spawn(async move { axum::serve(api_listener, api_router).await.unwrap() });

    unsafe {
        std::env::set_var("CODEX_HOME", dir.path());
        std::env::set_var("DUOLANE_CONFIG_DIR", dir.path());
        std::env::set_var("DUOLANE_STATE_DIR", dir.path());
        std::env::set_var("DUOLANE_CODEX_AUTH_FILE", &auth);
        std::env::set_var("DUOLANE_CODEX_BASE_URL", &chat_url);
        std::env::set_var("DUOLANE_CODEX_TRANSPORT", "http");
        std::env::set_var("NO_PROXY", "127.0.0.1,localhost");
        std::env::remove_var("DUOLANE_CODEX_PIN_VERSION");
    }

    let chat_registry = Registry::for_serve_with_input(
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
    let chat_app = app_with_options(Arc::new(chat_registry), None, true);

    std::fs::write(
        dir.path().join("config.json"),
        r#"{"codex":{"pinVersion":"6.0"}}"#,
    )
    .unwrap();
    post_json(
        &chat_app,
        "/v1/messages",
        json!({
            "model": "claude-sol-ultrafast",
            "messages": [{"role": "user", "content": "hi"}]
        }),
    )
    .await;

    std::fs::write(
        dir.path().join("config.json"),
        r#"{"autoReviewModel":"terra","codex":{"model":"sol","pinVersion":"5.6"}}"#,
    )
    .unwrap();
    post_json(
        &chat_app,
        "/v1/messages",
        json!({
            "model": "sol",
            "stream": false,
            "system": [{"type": "text", "text": "You are a security monitor for autonomous AI coding agents."}],
            "messages": [{"role": "user", "content": "check"}],
            "tools": []
        }),
    )
    .await;

    std::fs::write(
        dir.path().join("config.json"),
        r#"{"codex":{"model":"sol","pinVersion":"6.0"}}"#,
    )
    .unwrap();
    post_json(
        &chat_app,
        "/v1/messages",
        json!({"model": "terra", "messages": [{"role": "user", "content": "hi"}]}),
    )
    .await;

    std::fs::write(
        dir.path().join("config.json"),
        r#"{"codex":{"model":"gpt-6.2-sol","pinVersion":"6.0"}}"#,
    )
    .unwrap();
    post_json(
        &chat_app,
        "/v1/messages",
        json!({"model": "terra", "messages": [{"role": "user", "content": "hi"}]}),
    )
    .await;

    std::fs::write(
        dir.path().join("config.json"),
        r#"{"codex":{"pinVersion":{"*":"6.2","luna":"99","sol":"6.1"}}}"#,
    )
    .unwrap();
    post_json(
        &chat_app,
        "/v1/messages",
        json!({
            "model": "luna",
            "messages": [{"role": "user", "content": "search"}],
            "tools": [{"type": "web_search_20250305", "name": "web_search"}]
        }),
    )
    .await;

    std::fs::write(
        dir.path().join("config.json"),
        r#"{"codex":{"pinVersion":{"*":"6.1","terra":""}}}"#,
    )
    .unwrap();
    post_json(
        &chat_app,
        "/v1/messages",
        json!({"model": "terra", "messages": [{"role": "user", "content": "hi"}]}),
    )
    .await;

    post_json(
        &chat_app,
        "/v1/chat/completions",
        json!({"model": "sol", "messages": [{"role": "user", "content": "hi"}]}),
    )
    .await;

    post_json(
        &chat_app,
        "/v1/responses",
        json!({"model": "claude-sol", "input": "hi"}),
    )
    .await;

    assert_eq!(
        *chat_recorded.lock().unwrap(),
        vec![
            ("gpt-6-sol".to_string(), Some("priority".to_string())),
            ("gpt-5.6-terra".to_string(), None),
            ("gpt-6-sol".to_string(), None),
            ("gpt-6.2-sol".to_string(), None),
            ("gpt-6.1-sol".to_string(), None),
            ("gpt-6.2-terra".to_string(), None),
            ("gpt-6.1-sol".to_string(), None),
            ("gpt-6.1-sol".to_string(), None),
        ]
    );

    let api_registry = Registry::for_serve_with_input(
        AliasProvider::Anthropic,
        StartupInput {
            config_dir: dir.path().to_owned(),
            order: Some("api-key".into()),
            key: Some("toy-key".into()),
            base_url: Some(api_url.into()),
        },
    )
    .await
    .unwrap();
    let api_app = app_with_options(Arc::new(api_registry), None, true);
    post_json(
        &api_app,
        "/v1/chat/completions",
        json!({"model": "sol", "messages": [{"role": "user", "content": "hi"}]}),
    )
    .await;
    assert_eq!(*api_recorded.lock().unwrap(), vec!["gpt-6.1-sol"]);

    chat_server.abort();
    api_server.abort();
}

#[tokio::test]
async fn single_pin_holds_when_config_changes_between_sources() {
    let dir = tempfile::tempdir().unwrap();
    write_catalog(
        dir.path(),
        &[("gpt-6.1-sol", false), ("gpt-6.2-sol", false)],
    );
    let auth = write_auth(dir.path());
    let config_path = dir.path().join("config.json");
    std::fs::write(&config_path, r#"{"codex":{"pinVersion":"6.1"}}"#).unwrap();

    let chat_models: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let chat_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let chat_url = format!("http://{}/responses", chat_listener.local_addr().unwrap());
    let chat_router = Router::new().fallback({
        let models = chat_models.clone();
        let config_path = config_path.clone();
        move |Json(body): Json<Value>| {
            let models = models.clone();
            let config_path = config_path.clone();
            async move {
                models
                    .lock()
                    .unwrap()
                    .push(body["model"].as_str().unwrap_or_default().to_string());
                std::fs::write(&config_path, r#"{"codex":{"pinVersion":"6.2"}}"#).unwrap();
                ([("content-type", "text/event-stream")], SSE_QUOTA)
            }
        }
    });
    let chat_server =
        tokio::spawn(async move { axum::serve(chat_listener, chat_router).await.unwrap() });

    let api_models: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let api_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let api_url = format!("http://{}/v1", api_listener.local_addr().unwrap());
    let api_router = Router::new()
        .route(
            "/v1/models",
            get(|| async { Json(json!({"data":[{"id":"gpt-6.1-sol"},{"id":"gpt-6.2-sol"}]})) }),
        )
        .route(
            "/v1/responses",
            post({
                let models = api_models.clone();
                move |Json(body): Json<Value>| {
                    let models = models.clone();
                    async move {
                        models
                            .lock()
                            .unwrap()
                            .push(body["model"].as_str().unwrap_or_default().to_string());
                        (StatusCode::OK, SSE_OK)
                    }
                }
            }),
        );
    let api_server =
        tokio::spawn(async move { axum::serve(api_listener, api_router).await.unwrap() });

    unsafe {
        std::env::set_var("CODEX_HOME", dir.path());
        std::env::set_var("DUOLANE_CONFIG_DIR", dir.path());
        std::env::set_var("DUOLANE_STATE_DIR", dir.path());
        std::env::set_var("DUOLANE_CODEX_AUTH_FILE", &auth);
        std::env::set_var("DUOLANE_CODEX_BASE_URL", &chat_url);
        std::env::set_var("DUOLANE_CODEX_TRANSPORT", "http");
        std::env::set_var("NO_PROXY", "127.0.0.1,localhost");
        std::env::remove_var("DUOLANE_CODEX_PIN_VERSION");
    }

    let registry = Registry::for_serve_with_input(
        AliasProvider::Anthropic,
        StartupInput {
            config_dir: dir.path().to_owned(),
            order: Some("chatgpt,api-key".into()),
            key: Some("toy-key".into()),
            base_url: Some(api_url.into()),
        },
    )
    .await
    .unwrap();
    let router = app_with_options(Arc::new(registry), None, false);

    for _ in 0..2 {
        let resp = router
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v1/messages")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({"model":"sol","messages":[{"role":"user","content":"hi"}]})
                            .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let _ = axum::body::to_bytes(resp.into_body(), 65536).await.unwrap();
    }

    assert_eq!(*chat_models.lock().unwrap(), vec!["gpt-6.1-sol"]);
    assert_eq!(
        *api_models.lock().unwrap(),
        vec!["gpt-6.1-sol", "gpt-6.2-sol"]
    );

    chat_server.abort();
    api_server.abort();
}

#[tokio::test]
async fn invalid_pin_and_fallback_logging_are_bounded_and_silent_on_models() {
    let dir = tempfile::tempdir().unwrap();
    write_catalog(
        dir.path(),
        &[("gpt-6.2-sol", false), ("gpt-6.2-terra", false)],
    );
    let auth = write_auth(dir.path());
    let config_path = dir.path().join("config.json");
    let env_secret = "secret=6.1";
    let file_secret_1 = "toy-file-secret-pin-1";
    let file_secret_2 = "toy-file-secret-pin-2";
    std::fs::write(
        &config_path,
        json!({"codex":{"pinVersion":file_secret_1}}).to_string(),
    )
    .unwrap();

    let chat_calls = Arc::new(AtomicUsize::new(0));
    let chat_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let chat_url = format!("http://{}/responses", chat_listener.local_addr().unwrap());
    let chat_router = Router::new().fallback({
        let calls = chat_calls.clone();
        move || {
            let calls = calls.clone();
            async move {
                let n = calls.fetch_add(1, Ordering::SeqCst);
                if n < 5 {
                    ([("content-type", "text/event-stream")], SSE_OK)
                } else {
                    ([("content-type", "text/event-stream")], SSE_QUOTA)
                }
            }
        }
    });
    let chat_server =
        tokio::spawn(async move { axum::serve(chat_listener, chat_router).await.unwrap() });

    let api_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let api_url = format!("http://{}/v1", api_listener.local_addr().unwrap());
    let api_router = Router::new()
        .route(
            "/v1/models",
            get(|| async { Json(json!({"data":[{"id":"gpt-6.2-sol"},{"id":"gpt-6.2-terra"}]})) }),
        )
        .route("/v1/responses", post(|| async { (StatusCode::OK, SSE_OK) }));
    let api_server =
        tokio::spawn(async move { axum::serve(api_listener, api_router).await.unwrap() });

    unsafe {
        std::env::set_var("CODEX_HOME", dir.path());
        std::env::set_var("DUOLANE_CONFIG_DIR", dir.path());
        std::env::set_var("DUOLANE_STATE_DIR", dir.path());
        std::env::set_var("DUOLANE_CODEX_AUTH_FILE", &auth);
        std::env::set_var("DUOLANE_CODEX_BASE_URL", &chat_url);
        std::env::set_var("DUOLANE_CODEX_TRANSPORT", "http");
        std::env::set_var("NO_PROXY", "127.0.0.1,localhost");
        std::env::set_var("DUOLANE_CODEX_PIN_VERSION", env_secret);
    }

    let registry = Arc::new(
        Registry::for_serve_with_input(
            AliasProvider::Anthropic,
            StartupInput {
                config_dir: dir.path().to_owned(),
                order: Some("chatgpt,api-key".into()),
                key: Some("toy-key".into()),
                base_url: Some(api_url.into()),
            },
        )
        .await
        .unwrap(),
    );

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (shutdown_tx, shutdown_rx) = tokio::sync::oneshot::channel();
    let _stderr = duolane::logging::suppress_stderr();
    let serve_task = tokio::spawn({
        let registry = registry.clone();
        async move {
            serve_listeners_with_registry(listener, None, None, registry, async move {
                let _ = shutdown_rx.await;
            })
            .await
            .unwrap();
        }
    });
    let _ = shutdown_tx.send(());
    serve_task.await.unwrap();

    let count_invalid = |entries: &[Value], setting: &str| {
        entries
            .iter()
            .filter(|entry| {
                entry["level"] == "warn"
                    && entry["msg"] == "codex_pin_version_invalid"
                    && entry["fields"]["setting"] == setting
            })
            .count()
    };
    let count_fallback = |entries: &[Value], source: &str, family: &str, pin: &str| {
        entries
            .iter()
            .filter(|entry| {
                entry["level"] == "info"
                    && entry["msg"] == "codex_pin_version_fallback"
                    && entry["fields"]["source"] == source
                    && entry["fields"]["family"] == family
                    && entry["fields"]["pin"] == pin
            })
            .count()
    };

    let (raw, entries) = log_entries(dir.path());
    assert_eq!(count_invalid(&entries, "DUOLANE_CODEX_PIN_VERSION"), 1);
    assert_eq!(count_invalid(&entries, "codex.pinVersion"), 1);
    assert!(!raw.contains("secret"));
    assert!(!raw.contains(file_secret_1));

    let router = app_with_options(registry, None, false);

    let send_models = |router: Router| async move {
        let resp = router
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri("/v1/models")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let _ = axum::body::to_bytes(resp.into_body(), 65536).await.unwrap();
    };
    let send_msg = |router: Router, model: &'static str| async move {
        let resp = router
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v1/messages")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({"model":model,"messages":[{"role":"user","content":"hi"}]})
                            .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let _ = axum::body::to_bytes(resp.into_body(), 65536).await.unwrap();
    };

    for _ in 0..3 {
        send_models(router.clone()).await;
        send_msg(router.clone(), "sol").await;
    }
    let (raw, entries) = log_entries(dir.path());
    assert_eq!(count_invalid(&entries, "DUOLANE_CODEX_PIN_VERSION"), 1);
    assert_eq!(count_invalid(&entries, "codex.pinVersion"), 1);
    assert!(!raw.contains("secret"));
    assert!(!raw.contains(file_secret_1));

    std::fs::write(
        &config_path,
        json!({"codex":{"pinVersion":file_secret_2}}).to_string(),
    )
    .unwrap();
    send_models(router.clone()).await;
    let (_, entries_after_models) = log_entries(dir.path());
    assert_eq!(count_invalid(&entries_after_models, "codex.pinVersion"), 1);

    for _ in 0..2 {
        send_msg(router.clone(), "sol").await;
    }
    let (raw, entries) = log_entries(dir.path());
    assert_eq!(count_invalid(&entries, "DUOLANE_CODEX_PIN_VERSION"), 1);
    assert_eq!(count_invalid(&entries, "codex.pinVersion"), 2);
    assert!(!raw.contains(file_secret_2));

    unsafe {
        std::env::remove_var("DUOLANE_CODEX_PIN_VERSION");
    }
    std::fs::write(&config_path, r#"{"codex":{"pinVersion":"6.5"}}"#).unwrap();
    for _ in 0..2 {
        send_msg(router.clone(), "sol").await;
    }
    for _ in 0..2 {
        send_msg(router.clone(), "terra").await;
    }
    let (_, entries) = log_entries(dir.path());
    assert_eq!(count_fallback(&entries, "chatgpt", "sol", "6.5"), 1);
    assert_eq!(count_fallback(&entries, "chatgpt", "terra", "6.5"), 0);
    assert_eq!(count_fallback(&entries, "api-key", "sol", "6.5"), 1);
    assert_eq!(count_fallback(&entries, "api-key", "terra", "6.5"), 1);

    std::fs::write(&config_path, r#"{"codex":{"pinVersion":"6.6"}}"#).unwrap();
    send_models(router.clone()).await;
    let (_, entries) = log_entries(dir.path());
    assert_eq!(count_fallback(&entries, "api-key", "sol", "6.6"), 0);
    assert_eq!(count_fallback(&entries, "chatgpt", "sol", "6.6"), 0);

    for _ in 0..2 {
        send_msg(router.clone(), "sol").await;
    }
    let (_, entries) = log_entries(dir.path());
    assert_eq!(count_fallback(&entries, "chatgpt", "sol", "6.6"), 0);
    assert_eq!(count_fallback(&entries, "api-key", "sol", "6.6"), 1);

    std::fs::write(
        &config_path,
        json!({"codex":{"pinVersion":file_secret_2}}).to_string(),
    )
    .unwrap();
    send_msg(router.clone(), "sol").await;
    let (raw, entries) = log_entries(dir.path());
    assert_eq!(count_invalid(&entries, "codex.pinVersion"), 3);
    assert!(!raw.contains(file_secret_2));

    unsafe {
        std::env::set_var("DUOLANE_CODEX_PIN_VERSION", "6.1");
    }
    send_msg(router.clone(), "sol").await;
    unsafe {
        std::env::set_var("DUOLANE_CODEX_PIN_VERSION", env_secret);
    }
    send_msg(router.clone(), "sol").await;
    let (raw, entries) = log_entries(dir.path());
    assert_eq!(count_invalid(&entries, "DUOLANE_CODEX_PIN_VERSION"), 2);
    assert!(!raw.contains("secret"));

    chat_server.abort();
    api_server.abort();
}
