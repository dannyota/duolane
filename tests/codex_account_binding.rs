#![cfg(any(target_os = "macos", target_os = "linux"))]

#[path = "support/hermetic.rs"]
mod hermetic;
#[path = "support/watchdog.rs"]
mod wall_time;

use axum::{
    Json, Router,
    body::Body,
    http::{HeaderMap, Request, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use base64::Engine;
use duolane::{
    config::AliasProvider,
    monitor::MonitorHandle,
    providers::codex::source_startup::StartupInput,
    registry::Registry,
    server::{AppFeatures, app_with_features},
};
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::fs::Permissions;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};
use tokio::sync::Notify;
use tower::ServiceExt;
use wall_time::watchdog;

const FAILURE: &str =
    "The selected ChatGPT account is not usable. Run duolane codex accounts list.";
const SUCCESS: &str = "data: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"type\":\"message\"}}\n\ndata: {\"type\":\"response.output_text.delta\",\"output_index\":0,\"delta\":\"hello\"}\n\ndata: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"type\":\"message\"}}\n\ndata: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_1\",\"status\":\"completed\",\"usage\":{\"input_tokens\":5,\"output_tokens\":2}}}\n\n";

struct Upstream {
    tokens: Mutex<Vec<String>>,
    held: Mutex<Option<String>>,
    replacements: Mutex<VecDeque<(PathBuf, Vec<u8>)>>,
    arrived: Notify,
    resume: Notify,
    api_calls: AtomicUsize,
    api_quota: std::sync::atomic::AtomicBool,
}

impl Upstream {
    fn sent(&self) -> Vec<String> {
        self.tokens.lock().unwrap().clone()
    }

    fn take_sent(&self) -> Vec<String> {
        std::mem::take(&mut self.tokens.lock().unwrap())
    }

    fn hold(&self, token: &str) {
        *self.held.lock().unwrap() = Some(token.to_owned());
    }
}

struct Fixture {
    _temp: tempfile::TempDir,
    root: PathBuf,
    upstream: Arc<Upstream>,
    api_base: String,
    monitor: MonitorHandle,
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

fn login_of(label: &str, account: Option<&str>, email: &str) -> Vec<u8> {
    let claims = json!({"email": email}).to_string();
    let claims = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(claims);
    serde_json::to_vec(&json!({"tokens": {
        "access_token": format!("toy-{label}"),
        "refresh_token": format!("toy-refresh-{label}"),
        "account_id": account,
        "id_token": format!("e30.{claims}.toy"),
    }}))
    .unwrap()
}

fn expired() -> Response {
    let body = Json(json!({"error": {"message": "expired"}}));
    (StatusCode::UNAUTHORIZED, body).into_response()
}

async fn chat(
    axum::extract::State(upstream): axum::extract::State<Arc<Upstream>>,
    headers: HeaderMap,
) -> Response {
    let token = headers
        .get("authorization")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer toy-"))
        .unwrap_or("unknown")
        .to_owned();
    upstream.tokens.lock().unwrap().push(token.clone());
    let held = upstream
        .held
        .lock()
        .unwrap()
        .take_if(|held| *held == token)
        .is_some();
    if held {
        upstream.arrived.notify_one();
        upstream.resume.notified().await;
        return expired();
    }
    if let Some((path, login)) = upstream.replacements.lock().unwrap().pop_front() {
        private_file(&path, &login);
        return expired();
    }
    ([("content-type", "text/event-stream")], SUCCESS).into_response()
}

async fn api(axum::extract::State(upstream): axum::extract::State<Arc<Upstream>>) -> Response {
    upstream.api_calls.fetch_add(1, Ordering::SeqCst);
    if upstream.api_quota.load(Ordering::SeqCst) {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            Json(json!({"error": {"type": "insufficient_quota", "code": "insufficient_quota", "message": "quota"}})),
        )
            .into_response();
    }
    ([("content-type", "text/event-stream")], SUCCESS).into_response()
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
        let upstream = Arc::new(Upstream {
            tokens: Mutex::default(),
            held: Mutex::default(),
            replacements: Mutex::default(),
            arrived: Notify::new(),
            resume: Notify::new(),
            api_calls: AtomicUsize::new(0),
            api_quota: Default::default(),
        });
        let chat_base = serve(Router::new().fallback(chat).with_state(upstream.clone())).await;
        let api_base = serve(
            Router::new()
                .route(
                    "/v1/models",
                    get(|| async { Json(json!({"data": [{"id": "gpt-5.4"}]})) }),
                )
                .route("/v1/responses", post(api))
                .with_state(upstream.clone()),
        )
        .await;
        unsafe {
            for name in ["CODEX_HOME", "DUOLANE_CODEX_AUTH_FILE"] {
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
            std::env::remove_var("REQUEST_METHOD");
        }
        duolane::retry::set_zero_retry_delay_for_tests(true);
        Self {
            _temp: temp,
            root,
            upstream,
            api_base: format!("{api_base}/v1"),
            monitor: MonitorHandle::new(20),
        }
    }

    fn store(&self) -> PathBuf {
        self.root.join("config/codex-accounts")
    }

    fn default_login(&self, bytes: &[u8]) {
        private_dir(&self.root.join("home/.codex"));
        private_file(&self.root.join("home/.codex/auth.json"), bytes);
    }

    fn account(&self, name: &str, auth: Option<&[u8]>) -> PathBuf {
        private_dir(&self.store());
        let home = self.store().join(name);
        private_dir(&home);
        private_file(&home.join(".duolane-ready"), b"ready\n");
        private_file(&home.join("auth.json.duolane.lock"), b"");
        if let Some(auth) = auth {
            private_file(&home.join("auth.json"), auth);
        }
        home
    }

    fn select(&self, value: &str) {
        private_dir(&self.store());
        private_file(&self.store().join(".selected"), value.as_bytes());
    }

    async fn router(&self, order: &str) -> Router {
        self.router_with_key(order, Some("toy-key")).await
    }

    async fn router_with_key(&self, order: &str, key: Option<&str>) -> Router {
        let registry = watchdog(Registry::for_serve_with_input(
            AliasProvider::Anthropic,
            StartupInput {
                config_dir: self.root.join("config"),
                order: Some(order.into()),
                key: key.map(Into::into),
                base_url: Some(self.api_base.clone().into()),
            },
        ))
        .await
        .unwrap();
        app_with_features(
            Arc::new(registry),
            Some(self.monitor.clone()),
            AppFeatures {
                responses_api: true,
                images_api: true,
                transcriptions_api: true,
            },
        )
    }

    async fn start_held(
        &self,
        router: &Router,
        case: (&'static str, &'static str, &'static str),
    ) -> tokio::task::JoinHandle<(StatusCode, Value)> {
        let router = router.clone();
        let mut running = tokio::spawn(async move { send(&router, case).await });
        watchdog(async {
            tokio::select! {
                () = self.upstream.arrived.notified() => {}
                _ = &mut running => panic!("the request ended without using the held login"),
            }
        })
        .await;
        running
    }

    fn api_calls(&self) -> usize {
        self.upstream.api_calls.load(Ordering::SeqCst)
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.root.join("state/duolane.log")).unwrap_or_default()
    }

    fn monitored_error(&self) -> Option<String> {
        self.monitor.snapshot().recent[0].error.clone()
    }
}

const MESSAGES: (&str, &str, &str) = (
    "/v1/messages",
    "application/json",
    r#"{"model":"gpt-5.4","max_tokens":32,"messages":[{"role":"user","content":"hello"}]}"#,
);
const STREAMED: (&str, &str, &str) = (
    "/v1/messages",
    "application/json",
    r#"{"model":"gpt-5.4","max_tokens":32,"stream":true,"messages":[{"role":"user","content":"hello"}]}"#,
);
const COMPACTION: (&str, &str, &str) = (
    "/v1/messages",
    "application/json",
    r#"{"model":"gpt-5.4","max_tokens":32,"system":"You are a helpful AI assistant tasked with summarizing conversations","messages":[{"role":"user","content":"hello"}]}"#,
);
const SEARCH: (&str, &str, &str) = (
    "/v1/messages",
    "application/json",
    r#"{"model":"gpt-5.4","max_tokens":32,"tools":[{"type":"web_search_20250305","name":"web_search"}],"tool_choice":{"type":"tool","name":"web_search"},"messages":[{"role":"user","content":"Perform a web search for the query: toy"}]}"#,
);
const COUNT: (&str, &str, &str) = (
    "/v1/messages/count_tokens",
    "application/json",
    r#"{"model":"gpt-5.4","messages":[{"role":"user","content":"hello"}]}"#,
);
const RESPONSES: (&str, &str, &str) = (
    "/v1/responses",
    "application/json",
    r#"{"model":"gpt-5.4","input":"hello"}"#,
);
const CHAT: (&str, &str, &str) = (
    "/v1/chat/completions",
    "application/json",
    r#"{"model":"gpt-5.4","messages":[{"role":"user","content":"hello"}]}"#,
);
const IMAGES: (&str, &str, &str) = (
    "/v1/images/generations",
    "application/json",
    r#"{"prompt":"draw a fox"}"#,
);
const TRANSCRIPTION: (&str, &str, &str) = (
    "/v1/audio/transcriptions",
    "multipart/form-data; boundary=x",
    "--x\r\nContent-Disposition: form-data; name=\"file\"; filename=\"audio.wav\"\r\nContent-Type: audio/wav\r\n\r\ntoy audio\r\n--x--\r\n",
);

async fn send(router: &Router, case: (&str, &str, &str)) -> (StatusCode, Value) {
    let request = Request::post(case.0)
        .header("content-type", case.1)
        .header("x-claude-code-session-id", "session")
        .body(Body::from(case.2.to_owned()))
        .unwrap();
    watchdog(async {
        let response = router.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .unwrap();
        (status, serde_json::from_slice(&bytes).unwrap_or_default())
    })
    .await
}

fn is_selection_failure(answer: &(StatusCode, Value)) -> bool {
    answer.0 == StatusCode::INTERNAL_SERVER_ERROR
        && answer.1["error"]["type"] == "api_error"
        && answer.1["error"]["message"] == FAILURE
}

#[tokio::test]
async fn requests_use_the_login_of_the_selected_account() {
    let fixture = Fixture::new().await;
    fixture.default_login(&login("default"));
    fixture.account("work", Some(&login("work")));
    fixture.select("work\n");
    unsafe { std::env::set_var("CODEX_HOME", "") };
    unsafe { std::env::set_var("DUOLANE_CODEX_AUTH_FILE", "") };
    let router = fixture.router("chatgpt").await;
    for case in [MESSAGES, STREAMED, RESPONSES, CHAT] {
        let (status, _) = send(&router, case).await;
        assert_eq!(status, StatusCode::OK, "{}", case.0);
    }
    let sent = fixture.upstream.sent();
    assert!(sent.len() == 4 && sent.iter().all(|token| token == "work"));
}

#[tokio::test]
async fn a_switch_applies_to_the_next_request_only() {
    let fixture = Fixture::new().await;
    let one = fixture.account("one", Some(&login("one")));
    fixture.account("two", Some(&login("two")));
    fixture.select("one\n");
    let router = fixture.router("chatgpt").await;
    fixture.upstream.hold("one");
    let running = fixture.start_held(&router, MESSAGES).await;
    fixture.select("two\n");
    private_file(&one.join("auth.json"), &login("one-renewed"));
    fixture.upstream.resume.notify_one();
    assert_eq!(watchdog(running).await.unwrap().0, StatusCode::OK);
    assert_eq!(send(&router, MESSAGES).await.0, StatusCode::OK);
    assert!(fixture.upstream.sent() == ["one", "one-renewed", "two"]);
}

#[tokio::test]
async fn a_selection_failure_is_final_on_every_route() {
    let fixture = Fixture::new().await;
    fixture.default_login(&login("default"));
    type Break = fn(&Path);
    let states: [(&str, Break); 7] = [
        ("invalid name", |store| {
            private_file(&store.join(".selected"), b"work")
        }),
        ("missing home", |store| {
            std::fs::remove_dir_all(store.join("work")).unwrap()
        }),
        ("unregistered home", |store| {
            std::fs::remove_file(store.join("work/.duolane-ready")).unwrap()
        }),
        ("unsafe login", |store| {
            chmod(&store.join("work/auth.json"), 0o644)
        }),
        ("unreadable login", |store| {
            private_file(&store.join("work/auth.json"), b"{")
        }),
        ("missing file lock", |store| {
            std::fs::remove_file(store.join("work/auth.json.duolane.lock")).unwrap()
        }),
        ("unsafe store", |store| chmod(store, 0o755)),
    ];
    let router = fixture.router("chatgpt,api-key").await;
    for (state, break_store) in states {
        let _ = std::fs::remove_dir_all(fixture.store());
        fixture.account("work", Some(&login("work")));
        fixture.select("work\n");
        break_store(&fixture.store());
        for case in [
            MESSAGES,
            STREAMED,
            COUNT,
            RESPONSES,
            CHAT,
            IMAGES,
            TRANSCRIPTION,
        ] {
            let answer = send(&router, case).await;
            assert!(is_selection_failure(&answer), "{state}: {}", case.0);
        }
    }
    assert!(fixture.api_calls() == 0 && fixture.upstream.sent().is_empty());
    let log = fixture.log();
    assert!(log.contains("chmod -- 600") && !log.contains("toy-"));
}

#[tokio::test]
async fn a_selection_failure_replaces_an_earlier_api_key_failure() {
    let fixture = Fixture::new().await;
    fixture.default_login(&login("default"));
    fixture.select("gone\n");
    fixture.upstream.api_quota.store(true, Ordering::SeqCst);
    let router = fixture.router("api-key,chatgpt").await;
    let answer = send(&router, MESSAGES).await;
    assert!(is_selection_failure(&answer));
    assert!(fixture.api_calls() > 0 && fixture.upstream.sent().is_empty());
}

#[tokio::test]
async fn a_named_home_without_a_login_moves_on() {
    let fixture = Fixture::new().await;
    fixture.default_login(&login("default"));
    fixture.account("work", None);
    fixture.select("work\n");
    let router = fixture.router("chatgpt,api-key").await;
    assert_eq!(send(&router, MESSAGES).await.0, StatusCode::OK);
    assert!(fixture.api_calls() == 1 && fixture.upstream.sent().is_empty());
}

#[tokio::test]
async fn login_errors_name_the_account_command_except_in_the_monitor() {
    let fixture = Fixture::new().await;
    fixture.default_login(&login("default"));
    fixture.account("work", None);
    fixture.select("work\n");
    let router = fixture.router("chatgpt").await;
    let (status, body) = send(&router, MESSAGES).await;
    let command = "duolane codex accounts login work";
    let names_command = |body: &Value| {
        body["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains(command))
    };
    assert!(status == StatusCode::UNAUTHORIZED && names_command(&body));
    assert_eq!(
        fixture.monitored_error().as_deref(),
        Some("ChatGPT login unavailable")
    );
    let (status, body) = send(&router, RESPONSES).await;
    assert!(status == StatusCode::BAD_REQUEST && names_command(&body));
    let (status, body) = send(&router, CHAT).await;
    assert!(status == StatusCode::UNAUTHORIZED && names_command(&body));
    let router = fixture.router_with_key("api-key,chatgpt", None).await;
    let (status, body) = send(&router, MESSAGES).await;
    assert!(status == StatusCode::UNAUTHORIZED && names_command(&body));
    let snapshot: duolane::monitor::snapshot::MonitorSnapshot = fixture.monitor.snapshot().into();
    let shown = serde_json::to_string(&snapshot).unwrap();
    assert!(!shown.contains("accounts login") && !shown.contains("work"));
    assert!(fixture.upstream.sent().is_empty());
}

#[tokio::test]
async fn count_tokens_reads_the_selection_only_when_chatgpt_is_first() {
    let fixture = Fixture::new().await;
    fixture.default_login(&login("default"));
    fixture.select("gone\n");
    let router = fixture.router("api-key,chatgpt").await;
    assert_eq!(send(&router, COUNT).await.0, StatusCode::OK);
    let router = fixture.router("chatgpt,api-key").await;
    assert!(is_selection_failure(&send(&router, COUNT).await));
}

#[tokio::test]
async fn an_override_beats_a_broken_selection() {
    let fixture = Fixture::new().await;
    fixture.default_login(&login("default"));
    fixture.select("gone\n");
    let home = fixture.root.join("override");
    private_dir(&home);
    private_file(&home.join("auth.json"), &login("home"));
    private_file(&home.join("other.json"), &login("file"));
    let router = fixture.router("chatgpt").await;
    unsafe { std::env::set_var("CODEX_HOME", &home) };
    assert_eq!(send(&router, MESSAGES).await.0, StatusCode::OK);
    unsafe { std::env::set_var("DUOLANE_CODEX_AUTH_FILE", home.join("other.json")) };
    assert_eq!(send(&router, RESPONSES).await.0, StatusCode::OK);
    assert!(fixture.upstream.sent() == ["home", "file"]);
}

#[tokio::test]
async fn a_running_request_never_uses_a_recreated_home() {
    let fixture = Fixture::new().await;
    unsafe { std::env::set_var("DUOLANE_CODEX_SERVER_COMPACTION", "on") };
    fixture.default_login(&login("default"));
    fixture.select("work\n");
    let router = fixture.router("chatgpt,api-key").await;
    for case in [MESSAGES, STREAMED, COMPACTION, RESPONSES] {
        let _ = std::fs::remove_dir_all(fixture.store().join("work"));
        fixture.account("work", Some(&login("work")));
        fixture.upstream.hold("work");
        let running = fixture.start_held(&router, case).await;
        std::fs::remove_dir_all(fixture.store().join("work")).unwrap();
        fixture.account("work", Some(&login("recreated")));
        fixture.upstream.resume.notify_one();
        let answer = watchdog(running).await.unwrap();
        assert!(is_selection_failure(&answer), "{} {}", case.0, answer.0);
        assert!(fixture.upstream.take_sent() == ["work"], "{}", case.0);
    }
    assert!(fixture.api_calls() == 0);
    assert_eq!(send(&router, MESSAGES).await.0, StatusCode::OK);
    assert!(fixture.upstream.sent() == ["recreated"]);
}

#[tokio::test]
async fn an_oversized_default_login_is_a_missing_login() {
    let fixture = Fixture::new().await;
    let mut bytes = login("default");
    bytes.resize(256 * 1024 + 1, b' ');
    fixture.default_login(&bytes);
    let router = fixture.router("chatgpt,api-key").await;
    assert_eq!(send(&router, MESSAGES).await.0, StatusCode::OK);
    assert!(fixture.api_calls() == 1 && fixture.upstream.sent().is_empty());
    bytes.truncate(256 * 1024);
    fixture.default_login(&bytes);
    assert_eq!(send(&router, MESSAGES).await.0, StatusCode::OK);
    assert!(fixture.api_calls() == 1 && fixture.upstream.sent() == ["default"]);
}

#[tokio::test]
async fn without_a_home_the_default_account_has_no_login() {
    let fixture = Fixture::new().await;
    fixture.default_login(&login("default"));
    std::env::set_current_dir(fixture.root.join("home")).unwrap();
    let router = fixture.router("chatgpt,api-key").await;
    assert_eq!(send(&router, MESSAGES).await.0, StatusCode::OK);
    unsafe { std::env::set_var("HOME", "") };
    assert_eq!(send(&router, MESSAGES).await.0, StatusCode::OK);
    assert!(fixture.upstream.sent() == ["default"] && fixture.api_calls() == 1);
}

#[tokio::test]
async fn a_linked_default_login_works_without_a_store() {
    let fixture = Fixture::new().await;
    let real = fixture.root.join("dotfiles");
    std::fs::create_dir(&real).unwrap();
    std::fs::write(real.join("login.json"), login("default")).unwrap();
    symlink("login.json", real.join("auth.json")).unwrap();
    symlink(&real, fixture.root.join("home/.codex")).unwrap();
    chmod(&real.join("login.json"), 0o644);
    let router = fixture.router("chatgpt").await;
    for case in [MESSAGES, RESPONSES] {
        assert_eq!(send(&router, case).await.0, StatusCode::OK, "{}", case.0);
    }
    assert!(fixture.upstream.sent() == ["default", "default"]);
    assert!(!fixture.store().exists());
}

#[tokio::test]
async fn a_login_of_another_user_gets_one_new_translation_and_then_a_409() {
    let fixture = Fixture::new().await;
    let account = Some("toy-account");
    let users = ["a", "b", "c"].map(|user| login_of(user, account, user));
    let path = fixture.account("work", None).join("auth.json");
    fixture.select("work\n");
    let router = fixture.router("chatgpt,api-key").await;
    for case in [MESSAGES, STREAMED, SEARCH, RESPONSES, CHAT] {
        let translated = case.0 == "/v1/messages";
        private_file(&path, &users[0]);
        *fixture.upstream.replacements.lock().unwrap() = users[1..]
            .iter()
            .map(|login| (path.clone(), login.clone()))
            .take(if translated { 2 } else { 1 })
            .collect();
        assert_eq!(
            send(&router, case).await.0,
            StatusCode::CONFLICT,
            "{}",
            case.0
        );
        let sent = fixture.upstream.take_sent();
        assert!(
            sent == ["a", "b"][..1 + usize::from(translated)],
            "{}",
            case.0
        );
    }
    private_file(&path, &users[0]);
    let once = (path.clone(), users[1].clone());
    fixture
        .upstream
        .replacements
        .lock()
        .unwrap()
        .push_back(once);
    assert_eq!(send(&router, MESSAGES).await.0, StatusCode::OK);
    assert!(fixture.upstream.sent() == ["a", "b"] && fixture.api_calls() == 0);
}

#[tokio::test]
async fn a_changed_login_without_an_account_id_is_a_409_at_once() {
    let fixture = Fixture::new().await;
    let router = fixture.router("chatgpt,api-key").await;
    let path = fixture.root.join("home/.codex/auth.json");
    let account = Some("toy-account");
    for case in [MESSAGES, STREAMED, SEARCH, RESPONSES, CHAT] {
        for (before, after) in [(account, None), (None, account), (None, None)] {
            fixture.default_login(&login_of("a", before, "user"));
            let changed = (path.clone(), login_of("b", after, "user"));
            fixture
                .upstream
                .replacements
                .lock()
                .unwrap()
                .push_back(changed);
            assert_eq!(
                send(&router, case).await.0,
                StatusCode::CONFLICT,
                "{}",
                case.0
            );
            assert!(fixture.upstream.take_sent() == ["a"], "{}", case.0);
        }
    }
    assert!(fixture.api_calls() == 0);
}

#[tokio::test]
async fn a_changed_login_of_the_same_user_continues() {
    let fixture = Fixture::new().await;
    let router = fixture.router("chatgpt").await;
    let path = fixture.root.join("home/.codex/auth.json");
    let account = Some("toy-account");
    let mut translations = 0;
    for case in [MESSAGES, STREAMED, RESPONSES, CHAT] {
        fixture.default_login(&login_of("a", account, "User"));
        let changed = (path.clone(), login_of("b", account, "user"));
        fixture
            .upstream
            .replacements
            .lock()
            .unwrap()
            .push_back(changed);
        assert_eq!(send(&router, case).await.0, StatusCode::OK, "{}", case.0);
        assert!(fixture.upstream.take_sent() == ["a", "b"], "{}", case.0);
        let log = fixture.log();
        translations += usize::from(case.0 == "/v1/messages");
        let started = log.matches("codex_upstream_request_started").count();
        assert_eq!(started, translations, "{} was translated again", case.0);
    }
}
