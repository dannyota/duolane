use super::*;
use crate::auth::InMemoryAuthStore;
use crate::monitor::MonitorHandle;
use crate::providers::codex::auth::token_store::{CodexTokenStore, StoredAuth};
use crate::providers::codex::client_test_support::{
    against_mock, assert_no_queued_connection, hold_paused_clock, join_mock,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

fn manager() -> CodexAuthManager<InMemoryAuthStore<StoredAuth>> {
    let store = CodexTokenStore::new(InMemoryAuthStore::new());
    store
        .save_auth(StoredAuth {
            access: "toy-access".into(),
            refresh: String::new(),
            expires: u64::MAX,
            account_id: Some("toy-account".into()),
        })
        .unwrap();
    CodexAuthManager::new(store)
}

#[tokio::test]
async fn live_call_preserves_proxy_binding_and_quota() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}/wham/usage", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut bytes = vec![0; 4096];
        let n = socket.read(&mut bytes).await.unwrap();
        let request = String::from_utf8(bytes[..n].to_vec())
            .unwrap()
            .to_lowercase();
        assert!(request.starts_with("get /wham/usage "));
        assert!(request.contains("authorization: bearer toy-access\r\n"));
        assert!(request.contains("chatgpt-account-id: toy-account\r\n"));
        assert!(request.contains("user-agent: "));
        let body = r#"{"rate_limit":{"primary_window":{"used_percent":25,"limit_window_seconds":18000,"reset_at":2000000000},"secondary_window":{"used_percent":75,"limit_window_seconds":604800,"reset_at":2000000100}}}"#;
        socket
            .write_all(
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                )
                .as_bytes(),
            )
            .await
            .unwrap();
    });
    let manager = manager();
    let monitor = MonitorHandle::new(10);
    let proxy_account = ReasoningAccount::new(Some("proxy-account"));
    monitor.request_started("proxy", None, None, crate::monitor::EndpointKind::Messages);
    let observer = monitor.bind_codex_quota("proxy", &proxy_account).unwrap();
    observer.observe(&serde_json::json!({"type":"codex.rate_limits","rate_limits":{"primary":{"used_percent":83}}}));
    let snapshot = monitor.snapshot().codex_quota;
    let account_tag = monitor.codex_quota_account_tag();
    let (_tx, cancel) = tokio::sync::watch::channel(false);
    let client = crate::tls::client_builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    let result = fetch_with(
        &manager,
        &[AuthSource::ChatGpt],
        "https://chatgpt.com/backend-api/codex/responses",
        &client,
        &endpoint,
        Duration::from_secs(10),
        cancel,
    )
    .await
    .unwrap();
    assert_eq!(
        result.account_tag,
        ReasoningAccount::new(Some("toy-account")).tag().unwrap()
    );
    let primary = result.primary.unwrap();
    assert_eq!(primary.used_percent, Some(25.0));
    assert_eq!(primary.window_seconds, 18000);
    assert_eq!(primary.reset_at, 2000000000);
    let secondary = result.secondary.unwrap();
    assert_eq!(secondary.used_percent, Some(75.0));
    assert_eq!(secondary.window_seconds, 604800);
    assert_eq!(secondary.reset_at, 2000000100);
    assert_eq!(monitor.codex_quota_account_tag(), account_tag);
    assert_eq!(monitor.snapshot().codex_quota, snapshot);
    observer.observe(&serde_json::json!({"type":"codex.rate_limits","rate_limits":{"primary":{"used_percent":42}}}));
    assert_eq!(
        monitor
            .snapshot()
            .codex_quota
            .unwrap()
            .primary
            .unwrap()
            .used_percent,
        Some(42.0)
    );
    join_mock(server).await;
}

fn client() -> reqwest::Client {
    crate::tls::client_builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap()
}

async fn serve(response: Vec<u8>) -> (String, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}/wham/usage", listener.local_addr().unwrap());
    let task = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut buf = [0; 4096];
        let _ = socket.read(&mut buf).await;
        let _ = socket.write_all(&response).await;
    });
    (endpoint, task)
}

async fn fetch_test(
    endpoint: &str,
    timeout: Duration,
) -> Result<LiveChatGptUsage, LiveChatGptError> {
    let (_tx, cancel) = tokio::sync::watch::channel(false);
    fetch_with(
        &manager(),
        &[AuthSource::ChatGpt],
        "https://chatgpt.com/backend-api/codex/responses",
        &client(),
        endpoint,
        timeout,
        cancel,
    )
    .await
}

#[tokio::test]
async fn rejects_non_success_and_oversized_response() {
    let (endpoint, task) =
        serve(b"HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\n\r\n".to_vec()).await;
    let (result, ()) = against_mock(task, fetch_test(&endpoint, Duration::from_secs(2))).await;
    assert_eq!(
        result.unwrap_err().failure,
        LiveChatGptFailure::NotAvailable
    );
    let mut response = b"HTTP/1.1 200 OK\r\nContent-Length: 65537\r\n\r\n".to_vec();
    response.extend(vec![b' '; 65537]);
    let (endpoint, task) = serve(response).await;
    let (result, ()) = against_mock(task, fetch_test(&endpoint, Duration::from_secs(2))).await;
    assert_eq!(
        result.unwrap_err().failure,
        LiveChatGptFailure::NotAvailable
    );
}

#[tokio::test]
async fn does_not_follow_redirects() {
    let target = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let response = format!(
        "HTTP/1.1 302 Found\r\nLocation: http://{}/next\r\nContent-Length: 0\r\n\r\n",
        target.local_addr().unwrap()
    );
    let (endpoint, task) = serve(response.into_bytes()).await;
    let (result, ()) = against_mock(task, fetch_test(&endpoint, Duration::from_secs(2))).await;
    assert_eq!(
        result.unwrap_err().failure,
        LiveChatGptFailure::NotAvailable
    );
    assert_no_queued_connection(&target);
}

#[tokio::test]
async fn disabled_and_custom_base_do_not_read_auth_or_call_http() {
    let empty = CodexAuthManager::new(CodexTokenStore::new(InMemoryAuthStore::<StoredAuth>::new()));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}/wham/usage", listener.local_addr().unwrap());
    let (_tx, cancel) = tokio::sync::watch::channel(false);
    for (sources, base) in [
        (
            &[AuthSource::ApiKey][..],
            "https://chatgpt.com/backend-api/codex/responses",
        ),
        (
            &[AuthSource::ChatGpt][..],
            "https://example.com/backend-api/codex/responses",
        ),
    ] {
        let result = fetch_with(
            &empty,
            sources,
            base,
            &client(),
            &endpoint,
            Duration::from_secs(1),
            cancel.clone(),
        )
        .await;
        assert_eq!(
            result.unwrap_err().failure,
            LiveChatGptFailure::NotConfigured
        );
    }
    assert_no_queued_connection(&listener);
}

#[test]
fn invalid_window_fields_are_unknown() {
    let valid = serde_json::json!({"used_percent": 50, "limit_window_seconds": 18000, "reset_at": 2000000000_u64});
    assert!(window(&valid).is_some());
    for invalid in [
        serde_json::json!({"used_percent":101,"limit_window_seconds":18000,"reset_at":2000000000_u64}),
        serde_json::json!({"used_percent":50,"limit_window_seconds":0,"reset_at":2000000000_u64}),
        serde_json::json!({"used_percent":50,"limit_window_seconds":18000,"reset_at":0}),
        serde_json::json!({"used_percent":50}),
    ] {
        assert!(window(&invalid).is_none());
    }
}

#[tokio::test(start_paused = true)]
async fn times_out_while_waiting_for_response() {
    let _clock = hold_paused_clock();
    let deadline = Duration::from_millis(50);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}/wham/usage", listener.local_addr().unwrap());
    let (received_tx, received) = tokio::sync::oneshot::channel::<()>();
    let (release_tx, release) = tokio::sync::oneshot::channel::<()>();
    let task = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut request = [0; 4096];
        assert!(socket.read(&mut request).await.unwrap() > 0);
        received_tx.send(()).unwrap();
        let _ = release.await;
    });
    let attempted = Attempted::default();
    let (manager, client) = (manager(), client());
    let (_tx, cancel) = tokio::sync::watch::channel(false);
    let (error, ()) = against_mock(task, async {
        let expire_after_receipt = async {
            received.await.unwrap();
            tokio::time::advance(deadline).await;
            std::future::pending::<()>().await;
        };
        let result = tokio::select! {
            biased;
            result = fetch_sending(
                &manager,
                &[AuthSource::ChatGpt],
                "https://chatgpt.com/backend-api/codex/responses",
                &client,
                &endpoint,
                deadline,
                cancel,
                &attempted,
            ) => result,
            () = expire_after_receipt => unreachable!(),
        };
        drop(release_tx);
        result
    })
    .await;
    let error = error.unwrap_err();
    assert_eq!(error.failure, LiveChatGptFailure::TimedOut);
    let record = attempted.record.into_inner();
    assert_eq!(
        record.as_ref().and_then(LoginRecord::tag),
        ReasoningAccount::new(Some("toy-account")).tag()
    );
}

#[tokio::test]
async fn missing_account_identity_is_unavailable_without_http() {
    let store = CodexTokenStore::new(InMemoryAuthStore::new());
    store
        .save_auth(StoredAuth {
            access: "toy-access".into(),
            refresh: String::new(),
            expires: u64::MAX,
            account_id: None,
        })
        .unwrap();
    let manager = CodexAuthManager::new(store);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}/wham/usage", listener.local_addr().unwrap());
    let (_tx, cancel) = tokio::sync::watch::channel(false);
    let result = fetch_with(
        &manager,
        &[AuthSource::ChatGpt],
        "https://chatgpt.com/backend-api/codex/responses",
        &client(),
        &endpoint,
        Duration::from_secs(1),
        cancel,
    )
    .await;
    assert_eq!(
        result.unwrap_err().failure,
        LiveChatGptFailure::NotAvailable
    );
    assert_no_queued_connection(&listener);
}

#[tokio::test]
async fn missing_login_is_signed_out_and_storage_failure_is_unavailable() {
    struct BrokenStore;
    impl crate::auth::AuthStorage<StoredAuth> for BrokenStore {
        fn load(&self) -> anyhow::Result<Option<StoredAuth>> {
            anyhow::bail!("storage failure")
        }
        fn save(&self, _: StoredAuth) -> anyhow::Result<()> {
            Ok(())
        }
        fn clear(&self) -> anyhow::Result<()> {
            Ok(())
        }
        fn path(&self) -> String {
            String::new()
        }
    }
    let empty = CodexAuthManager::new(CodexTokenStore::new(InMemoryAuthStore::<StoredAuth>::new()));
    let broken = CodexAuthManager::new(CodexTokenStore::new(BrokenStore));
    let (_tx, cancel) = tokio::sync::watch::channel(false);
    let call_empty = fetch_with(
        &empty,
        &[AuthSource::ChatGpt],
        "https://chatgpt.com/backend-api/codex/responses",
        &client(),
        "http://127.0.0.1:1",
        Duration::from_secs(1),
        cancel.clone(),
    )
    .await;
    assert_eq!(
        call_empty.unwrap_err().failure,
        LiveChatGptFailure::SignedOut
    );
    let call_broken = fetch_with(
        &broken,
        &[AuthSource::ChatGpt],
        "https://chatgpt.com/backend-api/codex/responses",
        &client(),
        "http://127.0.0.1:1",
        Duration::from_secs(1),
        cancel,
    )
    .await;
    assert_eq!(
        call_broken.unwrap_err().failure,
        LiveChatGptFailure::NotAvailable
    );
}

#[tokio::test]
async fn cancelling_a_running_request_discards_the_result() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}/wham/usage", listener.local_addr().unwrap());
    let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
    let task = tokio::spawn(async move {
        let (_socket, _) = listener.accept().await.unwrap();
        ready_tx.send(()).unwrap();
        std::future::pending::<()>().await;
    });
    let manager = manager();
    let http_client = client();
    let (tx, cancel) = tokio::sync::watch::channel(false);
    let future = fetch_with(
        &manager,
        &[AuthSource::ChatGpt],
        "https://chatgpt.com/backend-api/codex/responses",
        &http_client,
        &endpoint,
        Duration::from_secs(2),
        cancel,
    );
    tokio::pin!(future);
    tokio::select! { _ = ready_rx => {}, _ = &mut future => panic!("request completed before cancellation") }
    tx.send(true).unwrap();
    assert_eq!(
        future.await.unwrap_err().failure,
        LiveChatGptFailure::NotAvailable
    );
    task.abort();
    let _ = task.await;
}

#[cfg(unix)]
#[tokio::test]
async fn usage_calls_reuse_the_proxy_client_and_follow_no_redirect() {
    let target = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let location = format!("http://{}/collect", target.local_addr().unwrap());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}/wham/usage", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        for _ in 0..2 {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut bytes = Vec::new();
            while !bytes.ends_with(b"\r\n\r\n") {
                assert!(socket.read_buf(&mut bytes).await.unwrap() > 0);
            }
            let request = String::from_utf8(bytes).unwrap().to_lowercase();
            assert!(request.contains("x-toy-client: proxy\r\n"));
            let response = format!(
                "HTTP/1.1 307 Temporary Redirect\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            );
            socket.write_all(response.as_bytes()).await.unwrap();
        }
    });
    let home = tempfile::tempdir().unwrap();
    let path = home.path().join("auth.json");
    let document = r#"{"tokens":{"access_token":"toy","account_id":"toy-account"}}"#;
    std::fs::write(&path, document).unwrap();
    let mark = http::HeaderValue::from_static("proxy");
    let headers =
        http::HeaderMap::from_iter([(http::HeaderName::from_static("x-toy-client"), mark)]);
    let client = crate::tls::client_builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .default_headers(headers)
        .build()
        .unwrap();
    let provider = super::super::CodexProvider::live_test_provider_with(client, path);
    let sources = [AuthSource::ChatGpt];
    let saved = || {
        Some(SavedLogin {
            binding: LoginBinding {
                account: Some("toy-account".into()),
                ..Default::default()
            },
            auth: StoredAuth {
                access: "toy".into(),
                refresh: String::new(),
                expires: u64::MAX,
                account_id: Some("toy-account".into()),
            },
        })
    };
    let (_tx, cancel) = tokio::sync::watch::channel(false);
    let calls = async {
        let used = provider.read_live_usage(&sources, Some(&endpoint), cancel.clone());
        let used = used.await.result;
        let saved = provider.read_saved_usage(&sources, saved, Some(&endpoint), cancel.clone());
        [used, saved.await.result]
    };
    let (results, ()) = against_mock(server, calls).await;
    let unavailable = Err(LiveChatGptError::from(LiveChatGptFailure::NotAvailable));
    assert!(results.iter().all(|result| *result == unavailable));
    assert_no_queued_connection(&target);
}
