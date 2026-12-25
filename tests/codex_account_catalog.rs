#![cfg(any(target_os = "macos", target_os = "linux"))]

#[path = "support/hermetic.rs"]
mod hermetic;

use axum::{
    Json, Router,
    body::Body,
    http::{Request, StatusCode},
    response::IntoResponse,
    routing::get,
};
use duolane::{
    config::AliasProvider,
    providers::codex::source_startup::StartupInput,
    registry::Registry,
    server::{AppFeatures, app_with_features},
};
use serde_json::{Value, json};
use std::fs::Permissions;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use tower::ServiceExt;

const SUCCESS: &str = "data: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"type\":\"message\"}}\n\ndata: {\"type\":\"response.output_text.delta\",\"output_index\":0,\"delta\":\"hello\"}\n\ndata: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"type\":\"message\"}}\n\ndata: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_1\",\"status\":\"completed\",\"usage\":{\"input_tokens\":5,\"output_tokens\":2}}}\n\n";

type Models = Arc<Mutex<Vec<String>>>;

struct Fixture {
    _temp: tempfile::TempDir,
    root: PathBuf,
    models: Models,
    api_base: String,
}

fn chmod(path: &Path, mode: u32) {
    std::fs::set_permissions(path, Permissions::from_mode(mode)).unwrap();
}

fn private_dir(path: &Path) {
    std::fs::create_dir_all(path).unwrap();
    chmod(path, 0o700);
}

fn private_file(path: &Path, bytes: &[u8]) {
    std::fs::write(path, bytes).unwrap();
    chmod(path, 0o600);
}

fn login(label: &str) -> Vec<u8> {
    serde_json::to_vec(&json!({"tokens": {
        "access_token": format!("toy-{label}"),
        "refresh_token": format!("toy-refresh-{label}"),
        "account_id": "toy-account",
    }}))
    .unwrap()
}

fn catalog(path: &Path, slugs: &[&str]) {
    let models: Vec<Value> = slugs
        .iter()
        .map(|slug| json!({"slug": slug, "supported_in_api": true, "visibility": "list"}))
        .collect();
    private_file(path, json!({"models": models}).to_string().as_bytes());
}

async fn chat(
    axum::extract::State(models): axum::extract::State<Models>,
    Json(body): Json<Value>,
) -> impl IntoResponse {
    models
        .lock()
        .unwrap()
        .push(body["model"].as_str().unwrap_or_default().to_owned());
    ([("content-type", "text/event-stream")], SUCCESS)
}

async fn serve(router: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    format!("http://{address}")
}

impl Fixture {
    async fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        for dir in ["home", "config", "state"] {
            private_dir(&root.join(dir));
        }
        let models = Models::default();
        let chat_base = serve(Router::new().fallback(chat).with_state(models.clone())).await;
        let api_base = serve(Router::new().route(
            "/v1/models",
            get(|| async { Json(json!({"data": [{"id": "gpt-5.4"}]})) }),
        ))
        .await;
        unsafe {
            for name in [
                "CODEX_HOME",
                "DUOLANE_CODEX_AUTH_FILE",
                "DUOLANE_CODEX_PIN_VERSION",
                "REQUEST_METHOD",
            ] {
                std::env::remove_var(name);
            }
            std::env::set_var("HOME", root.join("home"));
            std::env::set_var("DUOLANE_CONFIG_DIR", root.join("config"));
            std::env::set_var("DUOLANE_STATE_DIR", root.join("state"));
            std::env::set_var("DUOLANE_CODEX_BASE_URL", format!("{chat_base}/responses"));
            std::env::set_var("DUOLANE_CODEX_TRANSPORT", "http");
            for name in [
                "HTTPS_PROXY",
                "https_proxy",
                "HTTP_PROXY",
                "http_proxy",
                "ALL_PROXY",
                "all_proxy",
            ] {
                std::env::set_var(name, "http://127.0.0.1:9");
            }
            for name in ["NO_PROXY", "no_proxy"] {
                std::env::set_var(name, "127.0.0.1,localhost");
            }
        }
        Self {
            _temp: temp,
            root,
            models,
            api_base: format!("{api_base}/v1"),
        }
    }

    fn store(&self) -> PathBuf {
        self.root.join("config/codex-accounts")
    }

    fn default_home(&self) -> PathBuf {
        let home = self.root.join("home/.codex");
        private_dir(&home);
        private_file(&home.join("auth.json"), &login("default"));
        home
    }

    fn account(&self, name: &str) -> PathBuf {
        private_dir(&self.store());
        let home = self.store().join(name);
        private_dir(&home);
        private_file(&home.join(".duolane-ready"), b"ready\n");
        private_file(&home.join("auth.json.duolane.lock"), b"");
        private_file(&home.join("auth.json"), &login(name));
        home
    }

    fn select(&self, name: &str) {
        private_dir(&self.store());
        private_file(
            &self.store().join(".selected"),
            format!("{name}\n").as_bytes(),
        );
    }

    async fn router(&self, order: &str, alias: AliasProvider) -> Router {
        let registry = Registry::for_serve_with_input(
            alias,
            StartupInput {
                config_dir: self.root.join("config"),
                order: Some(order.into()),
                key: Some("toy-key".into()),
                base_url: Some(self.api_base.clone().into()),
            },
        )
        .await
        .unwrap();
        app_with_features(
            Arc::new(registry),
            None,
            AppFeatures {
                responses_api: true,
                images_api: true,
                transcriptions_api: true,
            },
        )
    }

    async fn sent_model(&self, router: &Router, model: &str) -> String {
        let body = json!({"model": model, "max_tokens": 32, "messages": [{"role": "user", "content": "hello"}]});
        let (status, _) = request(router, Request::post("/v1/messages"), body.to_string()).await;
        assert_eq!(status, StatusCode::OK, "{model}");
        self.models.lock().unwrap().pop().unwrap_or_default()
    }

    async fn listed(&self, router: &Router) -> Vec<String> {
        let (status, body) = request(router, Request::get("/v1/models"), String::new()).await;
        assert_eq!(status, StatusCode::OK);
        body["data"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|entry| entry["id"].as_str().map(str::to_owned))
            .collect()
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.root.join("state/duolane.log")).unwrap_or_default()
    }
}

async fn request(
    router: &Router,
    builder: axum::http::request::Builder,
    body: String,
) -> (StatusCode, Value) {
    let response = router
        .clone()
        .oneshot(
            builder
                .header("content-type", "application/json")
                .body(Body::from(body))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .unwrap();
    (status, serde_json::from_slice(&bytes).unwrap_or_default())
}

#[tokio::test]
async fn each_account_resolves_aliases_from_its_own_catalog() {
    let fixture = Fixture::new().await;
    catalog(
        &fixture.account("one").join("models_cache.json"),
        &["gpt-8.1-sol"],
    );
    catalog(
        &fixture.account("two").join("models_cache.json"),
        &["gpt-8.2-sol"],
    );
    fixture.select("one");
    let router = fixture.router("chatgpt", AliasProvider::Anthropic).await;
    assert_eq!(fixture.sent_model(&router, "sol").await, "gpt-8.1-sol");
    assert!(
        fixture
            .listed(&router)
            .await
            .contains(&"gpt-8.1-sol".to_owned())
    );
    fixture.select("two");
    assert_eq!(fixture.sent_model(&router, "sol").await, "gpt-8.2-sol");
}

#[tokio::test]
async fn a_home_without_a_safe_catalog_uses_the_built_in_models() {
    let fixture = Fixture::new().await;
    catalog(
        &fixture.default_home().join("models_cache.json"),
        &["gpt-9.9-sol"],
    );
    let bare = fixture.account("bare");
    let writable = fixture.account("writable").join("models_cache.json");
    catalog(&writable, &["gpt-8.1-sol"]);
    chmod(&writable, 0o666);
    let linked = fixture.account("linked").join("models_cache.json");
    let target = fixture.root.join("linked.json");
    catalog(&target, &["gpt-8.2-sol"]);
    symlink(&target, &linked).unwrap();
    fixture.select("bare");
    let router = fixture.router("chatgpt", AliasProvider::Anthropic).await;
    for name in ["bare", "writable", "linked"] {
        fixture.select(name);
        assert_eq!(
            fixture.sent_model(&router, "sol").await,
            "gpt-6.1-sol",
            "{name}"
        );
    }
    catalog(&bare.join("models_cache.json"), &["gpt-8.3-sol"]);
    fixture.account("fresh");
    catalog(
        &fixture.account("fresh").join("models_cache.json"),
        &["gpt-8.4-sol"],
    );
    fixture.select("fresh");
    assert_eq!(fixture.sent_model(&router, "sol").await, "gpt-8.4-sol");
}

#[tokio::test]
async fn selecting_another_home_logs_the_pin_fallback_again() {
    let fixture = Fixture::new().await;
    fixture.account("one");
    fixture.account("two");
    fixture.select("one");
    unsafe { std::env::set_var("DUOLANE_CODEX_PIN_VERSION", "9.9") };
    let router = fixture.router("chatgpt", AliasProvider::Anthropic).await;
    let logged = || fixture.log().matches("codex_pin_version_fallback").count();
    fixture.sent_model(&router, "sol").await;
    fixture.sent_model(&router, "sol").await;
    assert_eq!(logged(), 1);
    fixture.select("two");
    fixture.sent_model(&router, "sol").await;
    assert_eq!(logged(), 2);
}

#[tokio::test]
async fn model_discovery_drops_the_subscription_on_a_selection_failure() {
    for (order, alias) in [
        ("chatgpt", AliasProvider::Anthropic),
        ("chatgpt", AliasProvider::Codex),
        ("api-key,chatgpt", AliasProvider::Anthropic),
    ] {
        let fixture = Fixture::new().await;
        catalog(
            &fixture.default_home().join("models_cache.json"),
            &["gpt-9.9-sol"],
        );
        fixture.account("work");
        fixture.select("work");
        let router = fixture.router(order, alias).await;
        let healthy = fixture.listed(&router).await;
        assert!(healthy.contains(&"gpt-6.1-sol".to_owned()), "{order}");
        fixture.select("gone");
        let listed = fixture.listed(&router).await;
        assert!(!listed.contains(&"gpt-6.1-sol".to_owned()), "{order}");
        if order == "chatgpt" {
            assert!(
                listed
                    .iter()
                    .all(|model| !model.starts_with("gpt-") && model != "sol"),
                "{order}"
            );
        }
        assert!(listed.contains(&"claude-opus-5-5".to_owned()), "{order}");
    }
}

#[tokio::test]
async fn the_models_command_fails_on_a_selection_failure() {
    let fixture = Fixture::new().await;
    catalog(
        &fixture.account("work").join("models_cache.json"),
        &["gpt-8.1-sol"],
    );
    let run = |fixture: &Fixture| {
        Command::new(env!("CARGO_BIN_EXE_duolane"))
            .env_remove("DUOLANE_CODEX_AUTH_ORDER")
            .arg("models")
            .current_dir(&fixture.root)
            .output()
            .unwrap()
    };
    fixture.select("work");
    let healthy = run(&fixture);
    assert!(healthy.status.success());
    assert!(String::from_utf8_lossy(&healthy.stdout).contains("gpt-8.1-sol"));
    fixture.select("gone");
    let failed = run(&fixture);
    assert_eq!(failed.status.code(), Some(1));
    assert!(failed.stdout.is_empty());
    assert!(
        String::from_utf8_lossy(&failed.stderr).contains("Codex account gone is not signed in")
    );
}
