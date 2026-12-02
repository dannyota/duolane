use super::{ApiClient, ApiFailureKind, SendEvidence};
use crate::providers::codex::auth::api_key::OpenAiKey;
use axum::{Json, Router};
use serde_json::json;
use tokio::net::TcpListener;
use url::Url;

#[tokio::test]
async fn codex_api_unread_denial_has_unknown_outcome() {
    use crate::providers::codex::client_test_support::{against_mock, read_http_request};
    use tokio::io::AsyncWriteExt;
    for (complete, evidence) in [
        (false, SendEvidence::OutcomeUnknown),
        (true, SendEvidence::DeniedBeforeExecution),
    ] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = Url::parse(&format!("http://{}/v1", listener.local_addr().unwrap())).unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            read_http_request(&mut stream).await;
            let body = br#"{"error":{}}"#;
            let (declared, sent) = if complete {
                (body.len(), body.as_slice())
            } else {
                (body.len(), &body[..1])
            };
            let head = format!(
                "HTTP/1.1 401 Unauthorized\r\ncontent-length: {declared}\r\nconnection: close\r\n\r\n"
            );
            stream.write_all(head.as_bytes()).await.unwrap();
            stream.write_all(sent).await.unwrap();
            stream.shutdown().await.unwrap();
        });
        let client = ApiClient::new(base, OpenAiKey::parse(b"toy-key").unwrap()).unwrap();
        let (result, ()) = against_mock(server, client.responses(&json!({}))).await;
        let failure = match result {
            Err(failure) => failure,
            Ok(_) => panic!("expected failure"),
        };
        assert_eq!(failure.kind, ApiFailureKind::Rejected);
        assert_eq!(failure.send, evidence);
    }
}

#[tokio::test]
async fn background_catalog_refresh_does_not_queue_tasks() {
    use axum::routing::get;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = Url::parse(&format!("http://{}/v1", listener.local_addr().unwrap())).unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let entered = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let app = Router::new().route(
        "/v1/models",
        get({
            let (calls, entered, release) = (calls.clone(), entered.clone(), release.clone());
            move || {
                let (calls, entered, release) = (calls.clone(), entered.clone(), release.clone());
                async move {
                    calls.fetch_add(1, Ordering::SeqCst);
                    entered.notify_one();
                    release.notified().await;
                    Json(json!({"data":[]}))
                }
            }
        }),
    );
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let client = Arc::new(ApiClient::new(base, OpenAiKey::parse(b"toy-key").unwrap()).unwrap());
    assert!(client.refresh_models_if_due_in_background());
    entered.notified().await;
    for _ in 0..100 {
        assert!(!client.refresh_models_if_due_in_background());
    }
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    release.notify_one();
    server.abort();
}
