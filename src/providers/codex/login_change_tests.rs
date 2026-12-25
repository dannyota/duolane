use super::auth::manager::CodexAuthManager;
use super::auth::token_store::unbound_store;
use super::client::CodexHttpClient;
use super::client_test_support::{http_test_client, http_test_context, watchdog};
use super::images::{CodexImagesBackend, ImageOperation, prepare_json_request};
use super::search::{SearchCommands, SearchQuery, SearchRequest, SearchSettings};
use super::transcription::{CodexTranscriptionBackend, PreparedTranscription};
use crate::codex_accounts::test_support::{TestHome, jwt, login};
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::{Json, Router};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

type Change = Box<dyn FnOnce(&TestHome) + Send>;

struct Upstream {
    home: TestHome,
    change: Mutex<Option<Change>>,
    during_exchange: Mutex<Option<(StatusCode, Option<Value>, Change)>>,
    sent: Mutex<Vec<String>>,
    exchanges: Mutex<u32>,
}

async fn answer(State(upstream): State<Arc<Upstream>>, headers: HeaderMap) -> Response {
    let token = headers["authorization"].to_str().unwrap();
    let token = token.trim_start_matches("Bearer toy-").to_owned();
    upstream.sent.lock().unwrap().push(token);
    if let Some(change) = upstream.change.lock().unwrap().take() {
        change(&upstream.home);
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let image = json!({"b64_json": "aW1n"});
    Json(json!({"output": "toy", "text": "toy", "created": 1, "data": [image]})).into_response()
}

async fn exchange(State(upstream): State<Arc<Upstream>>) -> (StatusCode, Json<Value>) {
    *upstream.exchanges.lock().unwrap() += 1;
    let own = json!({"access_token": "toy-new", "refresh_token": "toy-refresh-new"});
    let Some((status, tokens, change)) = upstream.during_exchange.lock().unwrap().take() else {
        return (StatusCode::OK, Json(own));
    };
    change(&upstream.home);
    (status, Json(tokens.unwrap_or(own)))
}

async fn upstream(first: &Value, change: Option<Change>) -> (Arc<Upstream>, String) {
    let upstream = Arc::new(Upstream {
        home: TestHome::new(first),
        change: Mutex::new(change),
        during_exchange: Mutex::default(),
        sent: Mutex::default(),
        exchanges: Mutex::default(),
    });
    let router = Router::new()
        .route("/oauth/token", axum::routing::post(exchange))
        .fallback(answer)
        .with_state(upstream.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    (upstream, base)
}

fn client(upstream: &Upstream, base: &str) -> Arc<CodexHttpClient> {
    let mut client = http_test_client(format!("{base}/responses"));
    client.auth_manager =
        CodexAuthManager::new_with_token_endpoint(unbound_store(), format!("{base}/oauth/token"));
    Arc::new(client).bound(upstream.home.bind())
}

async fn send(client: Arc<CodexHttpClient>, base: String, route: &str) -> (StatusCode, String) {
    let ctx = http_test_context();
    let response = match route {
        "image" => {
            let operation = ImageOperation::Generation;
            let request = prepare_json_request(operation, br#"{"prompt":"toy"}"#).unwrap();
            CodexImagesBackend::new_for_test(client, base)
                .handle(operation, request, ctx)
                .await
        }
        "transcription" => {
            let input = PreparedTranscription {
                audio: "toy".into(),
                filename: "toy.wav".into(),
                content_type: "audio/wav".into(),
                language: None,
            };
            CodexTranscriptionBackend::new_for_test(client, base)
                .handle(input, ctx)
                .await
        }
        _ => {
            let request = SearchRequest {
                id: "toy".into(),
                model: "gpt-5.4".into(),
                reasoning: None,
                input: None,
                commands: SearchCommands {
                    search_query: vec![SearchQuery { q: "toy".into() }],
                },
                settings: SearchSettings {
                    filters: None,
                    allowed_callers: Vec::new(),
                    external_web_access: true,
                },
                max_output_tokens: 1,
            };
            match client.post_search(&request, &ctx).await {
                Ok(_) => StatusCode::OK.into_response(),
                Err(error) => {
                    let status = StatusCode::from_u16(error.status).unwrap();
                    (status, error.message).into_response()
                }
            }
        }
    };
    let status = response.status();
    let body = axum::body::to_bytes(response.into_body(), 1 << 20).await;
    (status, String::from_utf8(body.unwrap().to_vec()).unwrap())
}

#[tokio::test]
async fn the_one_shot_routes_refuse_a_login_changed_to_another_user() {
    let account = Some("toy-account");
    let first = login("one", account, Some("One@example.com"));
    for route in ["search", "image", "transcription"] {
        for (case, changed, accepted) in [
            (
                "same user",
                login("two", account, Some("one@example.com")),
                true,
            ),
            (
                "other user",
                login("two", account, Some("two@example.com")),
                false,
            ),
            ("unknown user", login("two", account, None), false),
            (
                "other account",
                login("two", Some("other"), Some("one@example.com")),
                false,
            ),
            (
                "no account",
                login("two", None, Some("one@example.com")),
                false,
            ),
        ] {
            let change: Change = Box::new(move |home| home.save(&changed));
            let (upstream, base) = upstream(&first, Some(change)).await;
            let client = client(&upstream, &base);
            let (status, body) = watchdog(send(client, base, route)).await;
            let sent = upstream.sent.lock().unwrap().clone();
            if accepted {
                assert!(
                    status == StatusCode::OK && sent == ["one", "two"],
                    "{route}: {case}"
                );
            } else {
                let refused = status == StatusCode::CONFLICT && body.contains("login changed");
                assert!(refused && sent == ["one"], "{route}: {case}");
            }
        }
    }
}

#[tokio::test]
async fn a_login_saved_by_another_process_during_an_exchange_is_checked() {
    let account = Some("toy-account");
    let first = login("one", account, Some("one@example.com"));
    let mut other_account = login("other", None, None)["tokens"].take();
    other_account["id_token"] = json!(jwt(&json!({"chatgpt_account_id": "toy-other"})));
    for (answered, tokens) in [
        (StatusCode::OK, None),
        (StatusCode::BAD_REQUEST, None),
        (StatusCode::OK, Some(other_account)),
    ] {
        let case = format!("exchange {answered}, other account {}", tokens.is_some());
        for (user, expected) in [("one", StatusCode::OK), ("two", StatusCode::CONFLICT)] {
            let (upstream, base) = upstream(&first, Some(Box::new(|_| {}))).await;
            let saved = login("two", account, Some(&format!("{user}@example.com")));
            let change: Change = Box::new(move |home| home.save(&saved));
            *upstream.during_exchange.lock().unwrap() = Some((answered, tokens.clone(), change));
            let client = client(&upstream, &base);
            let (status, _) = watchdog(send(client, base, "search")).await;
            assert_eq!(status, expected, "{case}, user {user}");
            let sent = upstream.sent.lock().unwrap().clone();
            let tokens = if user == "one" { 2 } else { 1 };
            assert!(sent == ["one", "two"][..tokens], "{case}, user {user}");
            assert_eq!(*upstream.exchanges.lock().unwrap(), 1);
        }
    }
}

#[tokio::test]
async fn an_account_removed_during_a_one_shot_request_is_a_selection_failure() {
    let first = login("one", Some("toy-account"), None);
    for route in ["search", "image", "transcription"] {
        let change: Change = Box::new(|home| {
            std::fs::remove_file(home.path.join(".duolane-ready")).unwrap();
        });
        let (upstream, base) = upstream(&first, Some(change)).await;
        let client = client(&upstream, &base);
        let (status, body) = watchdog(send(client, base, route)).await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{route}");
        assert!(
            body.contains("selected ChatGPT account is not usable"),
            "{route}"
        );
        assert!(*upstream.sent.lock().unwrap() == ["one"], "{route}");
    }
}

#[tokio::test]
async fn a_login_another_request_refreshed_is_the_same_login() {
    let (upstream, base) = upstream(&login("one", None, None), None).await;
    let ctx = http_test_context();
    let requests = [client(&upstream, &base), client(&upstream, &base)];
    let mut logins = Vec::new();
    for request in &requests {
        let login = watchdog(request.current_auth(&ctx.recovery_budget)).await;
        logins.push(login.unwrap());
    }
    for (request, rejected) in requests.iter().zip(&logins) {
        let renewed = watchdog(request.refreshed_auth(rejected, &ctx.recovery_budget)).await;
        assert!(renewed.is_ok_and(|auth| auth.access == "toy-new"));
    }
    assert!(*upstream.exchanges.lock().unwrap() == 1);
}
