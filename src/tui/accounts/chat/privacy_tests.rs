use super::test_support::*;
use crate::codex_accounts::test_support::login;
use crate::providers::codex::translate::reasoning_signature::ReasoningAccount;
use crate::tui::accounts::ChatContext;
use crate::tui::{MonitorApp, UiSession};
use axum::{
    Router,
    body::Body,
    http::{HeaderMap, Request, StatusCode},
    response::IntoResponse,
};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::SystemTime;
use tower::ServiceExt;

const SUCCESS: &str = "data: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"type\":\"message\"}}\n\ndata: {\"type\":\"response.output_text.delta\",\"output_index\":0,\"delta\":\"hello\"}\n\ndata: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"type\":\"message\"}}\n\ndata: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_1\",\"status\":\"completed\",\"usage\":{\"input_tokens\":5,\"output_tokens\":2}}}\n\n";

#[test]
fn attached_and_demo_monitors_show_no_chatgpt_accounts() {
    let fixture = Fixture::new();
    fixture.standard();
    let registry = crate::registry::Registry::new(crate::config::AliasProvider::Codex);
    for session in [
        UiSession::attached("http://127.0.0.1:1".into()),
        UiSession::mock(1, &registry),
    ] {
        let mut app = MonitorApp::from_session(session);
        app.accounts.enter();
        app.open_usage();
        app.accounts.poll_live();
        for usage_view in [true, false] {
            app.usage_open = usage_view;
            let state = crate::monitor::mock_state().into();
            let buffer = crate::tui::tests::draw(160, 44, |frame| {
                crate::tui::render_at(
                    frame,
                    &mut app,
                    &state,
                    SystemTime::now(),
                    jiff::tz::TimeZone::UTC,
                );
            });
            let text = crate::tui::tests::buffer_text(&buffer);
            for hidden in [
                "ChatGPT accounts",
                "work",
                "backup",
                "@example.com",
                "Codex ·",
            ] {
                assert!(!text.contains(hidden), "{usage_view}");
            }
        }
    }
}

async fn upstream(headers: HeaderMap) -> axum::response::Response {
    let rejected = headers
        .get("authorization")
        .is_some_and(|value| value == "Bearer toy-rejected");
    if rejected {
        return (StatusCode::UNAUTHORIZED, "{}").into_response();
    }
    ([("content-type", "text/event-stream")], SUCCESS).into_response()
}

fn keys(value: &Value, found: &mut BTreeSet<String>) {
    match value {
        Value::Object(map) => {
            for (key, value) in map {
                found.insert(key.clone());
                keys(value, found);
            }
        }
        Value::Array(items) => items.iter().for_each(|item| keys(item, found)),
        _ => {}
    }
}

#[test]
fn monitor_snapshot_json_names_no_chatgpt_account() {
    const NAME: &str = "zetanamed";
    const EMAIL: &str = "zeta@hidden.example";
    const ACCOUNT: &str = "acct-zeta-hidden";
    let fixture = Fixture::new();
    fixture.home(NAME, &login("work", Some(ACCOUNT), Some(EMAIL)));
    fixture.select(NAME);
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    listener.set_nonblocking(true).unwrap();
    unsafe {
        std::env::set_var("DUOLANE_CODEX_BASE_URL", format!("{base}/responses"));
        std::env::set_var("DUOLANE_CODEX_TRANSPORT", "http");
        for name in ["HTTPS_PROXY", "https_proxy", "HTTP_PROXY", "http_proxy"] {
            std::env::set_var(name, "http://127.0.0.1:9");
        }
        for name in ["NO_PROXY", "no_proxy"] {
            std::env::set_var(name, "127.0.0.1,localhost");
        }
    }
    crate::retry::set_zero_retry_delay_for_tests(true);
    fixture.runtime.spawn(async move {
        let listener = tokio::net::TcpListener::from_std(listener).unwrap();
        axum::serve(listener, Router::new().fallback(upstream))
            .await
            .unwrap();
    });
    let monitor = crate::monitor::MonitorHandle::new(20);
    let registry = fixture
        .runtime
        .block_on(crate::registry::Registry::for_serve_with_input(
            crate::config::AliasProvider::Anthropic,
            crate::providers::codex::source_startup::StartupInput {
                config_dir: fixture.root.join("config"),
                order: Some("chatgpt".into()),
                key: None,
                base_url: None,
            },
        ))
        .unwrap();
    let router = crate::server::app_with_monitor(Arc::new(registry), Some(monitor.clone()));
    let send = || {
        let request = Request::post("/v1/messages")
            .header("content-type", "application/json")
            .body(Body::from(
                json!({"model": "gpt-5.4", "max_tokens": 32, "messages": [{"role": "user", "content": "hello"}]})
                    .to_string(),
            ))
            .unwrap();
        fixture
            .runtime
            .block_on(router.clone().oneshot(request))
            .map(|response| response.status())
    };
    assert!(send().is_ok_and(|status| status == StatusCode::OK));

    let usage = Usage::serve(window(42.0, 18_000, 2_520), window(55.0, 604_800, 183_600));
    let mut accounts = crate::tui::accounts::Accounts::new(true);
    accounts.configure_chat(Some(ChatContext {
        runtime: fixture.runtime.handle().clone(),
        provider: fixture.provider(ACCOUNT),
        sources: vec![crate::config::codex_auth::AuthSource::ChatGpt],
        monitor: monitor.clone(),
        endpoint: Some(usage.endpoint.clone()),
    }));
    accounts.use_memory_roster();
    open(&mut accounts);
    assert!(settle(&mut accounts, |buffer| {
        chat(buffer).iter().any(|line| line.contains("42%"))
    }));

    fixture.home(
        NAME,
        &json!({"tokens": {"access_token": "toy-rejected", "account_id": ACCOUNT}}),
    );
    assert!(send().is_ok_and(|status| status != StatusCode::OK));
    fixture.select("ghost");
    assert!(send().is_ok_and(|status| status != StatusCode::OK));

    let request = Request::get("/monitor")
        .extension(axum::extract::ConnectInfo(std::net::SocketAddr::from((
            [127, 0, 0, 1],
            5000,
        ))))
        .body(Body::empty())
        .unwrap();
    let body = fixture.runtime.block_on(async {
        let response = router.clone().oneshot(request).await.unwrap();
        axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .unwrap()
    });
    let text = String::from_utf8(body.to_vec()).unwrap();
    let store = fixture.root.join("config/codex-accounts");
    let identity = crate::account_store::identity::identity_from_metadata(
        &std::fs::metadata(store.join(NAME)).unwrap(),
    )
    .unwrap();
    let tag = ReasoningAccount::new(Some(ACCOUNT));
    for hidden in [
        NAME,
        "ghost",
        EMAIL,
        ACCOUNT,
        tag.tag().unwrap(),
        fixture.root.to_str().unwrap(),
        &identity,
    ] {
        assert!(!text.contains(hidden), "{}", hidden.len());
    }
    let mut found = BTreeSet::new();
    keys(&serde_json::from_str(&text).unwrap(), &mut found);
    let found: Vec<&str> = found.iter().map(String::as_str).collect();
    let expected = [
        "active",
        "active_count",
        "codex_connections",
        "codex_source",
        "effort",
        "endpoint",
        "error",
        "failure_count",
        "finished_at",
        "first_upstream_event_at",
        "generation_duration",
        "generation_finished_at",
        "generation_started_at",
        "handshake_spacing_ms",
        "handshakes_in_flight",
        "http_fallbacks",
        "http_status",
        "input_tokens",
        "last_seen",
        "last_status",
        "latency",
        "model",
        "nanos",
        "nanos_since_epoch",
        "origin_403",
        "output_token_samples",
        "output_tokens",
        "project",
        "provider",
        "queued_attempts",
        "recent",
        "request_count",
        "request_id",
        "retry_requested",
        "secs",
        "secs_since_epoch",
        "session_id",
        "session_seq",
        "sessions",
        "snapshot",
        "snapshot_at",
        "started_at",
        "status",
        "stream_chunks",
        "streamed_bytes",
        "throughput",
        "traffic_capture_path",
        "unit",
        "uptime",
        "value",
        "version",
        "websocket_new",
        "websocket_reused",
    ];
    assert!(found == expected, "{}", found.len());
}
