use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use axum::Router;
use axum::http::StatusCode;
use hyper::service::service_fn;
use hyper_util::rt::TokioIo;
use tokio::net::TcpListener;

use super::RegisteredMessage;
use crate::claude_accounts::limits::{self, LaunchProfile};
use crate::config::AliasProvider;
use crate::intercept::dispatch::{Caller, dispatch};
use crate::intercept::launch::LaunchId;
use crate::intercept::relay::Relay;
use crate::registry::Registry;

#[derive(Clone)]
struct Upstream {
    url: String,
    requests: Arc<AtomicUsize>,
}

impl Upstream {
    fn requests(&self) -> usize {
        self.requests.load(Ordering::SeqCst)
    }
}

async fn upstream(status: StatusCode, window: bool) -> Upstream {
    let requests = Arc::new(AtomicUsize::new(0));
    let seen = requests.clone();
    let router = Router::new().fallback(move || {
        seen.fetch_add(1, Ordering::SeqCst);
        let mut headers = axum::http::HeaderMap::new();
        if window {
            headers.insert(
                "anthropic-ratelimit-unified-5h-utilization",
                "0.25".parse().unwrap(),
            );
        }
        async move { (status, headers, "{}") }
    });
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    Upstream { url, requests }
}

struct Proxy {
    app: Router,
    relay: Arc<Relay>,
}

impl Proxy {
    fn new(claude: &Upstream, codex: &Upstream, alias: AliasProvider) -> Self {
        unsafe {
            std::env::set_var("DUOLANE_ANTHROPIC_BASE_URL", &claude.url);
            std::env::set_var("DUOLANE_CODEX_BASE_URL", &codex.url);
        }
        Self {
            app: crate::server::app(Arc::new(Registry::new(alias))),
            relay: Arc::new(Relay::new().unwrap()),
        }
    }

    async fn connection(&self, profile: &str, id: &str) -> SocketAddr {
        let caller = Caller {
            profile: Some(LaunchProfile(profile.into())),
            launch: Some(LaunchId(id.into())),
        };
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (app, relay) = (self.app.clone(), self.relay.clone());
        tokio::spawn(async move {
            loop {
                let (stream, _) = listener.accept().await.unwrap();
                let (app, relay, caller) = (app.clone(), relay.clone(), caller.clone());
                tokio::spawn(async move {
                    let service = service_fn(move |request| {
                        let (app, relay, caller) = (app.clone(), relay.clone(), caller.clone());
                        async move {
                            Ok::<_, std::convert::Infallible>(
                                dispatch(request, &app, &relay, caller).await,
                            )
                        }
                    });
                    let _ = hyper::server::conn::http1::Builder::new()
                        .serve_connection(TokioIo::new(stream), service)
                        .await;
                });
            }
        });
        address
    }
}

async fn post(address: SocketAddr, path: &str) -> StatusCode {
    let request = crate::tls::client_builder()
        .no_proxy()
        .build()
        .unwrap()
        .post(format!("http://{address}{path}"))
        .header("host", "api.anthropic.com")
        .header("content-type", "application/json")
        .body(
            r#"{"model":"claude-haiku-5-5","max_tokens":8,"messages":[{"role":"user","content":"hi"}]}"#,
        );
    let response = tokio::time::timeout(crate::test_watchdog::TEST_WATCHDOG, request.send())
        .await
        .unwrap()
        .unwrap();
    let status = response.status();
    response.bytes().await.unwrap();
    status
}

async fn upstreams(status: StatusCode, window: bool) -> (Upstream, Upstream) {
    (
        upstream(status, window).await,
        upstream(status, false).await,
    )
}

#[tokio::test]
async fn a_message_id_forwards_one_message_and_refuses_the_rest() {
    let (claude, codex) = upstreams(StatusCode::OK, true).await;
    let proxy = Proxy::new(&claude, &codex, AliasProvider::Anthropic);
    let message = RegisteredMessage::new("work");
    let address = proxy.connection("work", message.id()).await;
    assert_eq!(post(address, "/v1/messages").await, StatusCode::OK);
    assert_eq!(post(address, "/v1/messages").await, StatusCode::BAD_REQUEST);
    let second = proxy.connection("work", message.id()).await;
    assert_eq!(post(second, "/v1/messages").await, StatusCode::BAD_REQUEST);
    assert_eq!(
        post(address, "/v1/messages/count_tokens").await,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(claude.requests(), 1);
}

#[tokio::test]
async fn a_message_id_serves_only_its_profile() {
    let (claude, codex) = upstreams(StatusCode::OK, true).await;
    let proxy = Proxy::new(&claude, &codex, AliasProvider::Anthropic);
    let message = RegisteredMessage::new("work");
    let other = proxy.connection("other", message.id()).await;
    assert_eq!(post(other, "/v1/messages").await, StatusCode::BAD_REQUEST);
    assert_eq!(claude.requests(), 0);
    let own = proxy.connection("work", message.id()).await;
    assert_eq!(post(own, "/v1/messages").await, StatusCode::OK);
    assert_eq!(claude.requests(), 1);
}

#[tokio::test]
async fn an_unregistered_id_is_served_as_before() {
    let (claude, codex) = upstreams(StatusCode::OK, false).await;
    let proxy = Proxy::new(&claude, &codex, AliasProvider::Anthropic);
    let id = RegisteredMessage::new("work").id().to_owned();
    let address = proxy.connection("work", &id).await;
    for path in ["/v1/messages", "/v1/messages", "/v1/messages/count_tokens"] {
        assert_eq!(post(address, path).await, StatusCode::OK);
    }
    assert_eq!(claude.requests(), 3);
}

#[tokio::test]
async fn a_message_never_leaves_the_claude_route() {
    let (claude, codex) = upstreams(StatusCode::OK, true).await;
    let proxy = Proxy::new(&claude, &codex, AliasProvider::Codex);
    let message = RegisteredMessage::new("work");
    let address = proxy.connection("work", message.id()).await;
    assert_eq!(post(address, "/v1/messages").await, StatusCode::BAD_REQUEST);
    assert_eq!((claude.requests(), codex.requests()), (0, 0));
    assert_eq!(message.outcome().status, None);
    assert!(!message.message.claim("work"));
}

#[tokio::test]
async fn a_message_records_limits_and_is_not_a_use() {
    let (claude, codex) = upstreams(StatusCode::OK, true).await;
    let proxy = Proxy::new(&claude, &codex, AliasProvider::Anthropic);
    let message = RegisteredMessage::new("quiet");
    let address = proxy.connection("quiet", message.id()).await;
    assert_eq!(post(address, "/v1/messages").await, StatusCode::OK);
    assert!(limits::load().contains_key("quiet"));
    assert!(!limits::used_in_memory().contains_key("quiet"));
    assert_eq!(message.outcome().status, Some(StatusCode::OK));
    assert!(message.outcome().had_window);
    let ordinary = proxy
        .connection("busy", "0123456789abcdef0123456789abcdef")
        .await;
    assert_eq!(post(ordinary, "/v1/messages").await, StatusCode::OK);
    assert!(limits::used_in_memory().contains_key("busy"));
}

#[tokio::test]
async fn a_refused_message_keeps_its_upstream_status() {
    let (claude, codex) = upstreams(StatusCode::FORBIDDEN, false).await;
    let proxy = Proxy::new(&claude, &codex, AliasProvider::Anthropic);
    let message = RegisteredMessage::new("work");
    let address = proxy.connection("work", message.id()).await;
    assert_eq!(post(address, "/v1/messages").await, StatusCode::FORBIDDEN);
    assert_eq!(message.outcome().status, Some(StatusCode::FORBIDDEN));
    assert!(!message.outcome().had_window);
}
