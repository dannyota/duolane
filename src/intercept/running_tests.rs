use super::message_proxy_url;
use crate::intercept::InterceptListener;

#[tokio::test]
async fn proxy_url_exists_only_while_the_listener_serves() {
    let id = "0123456789abcdef0123456789abcdef";
    assert!(message_proxy_url("work", id).is_none());
    let listener = InterceptListener::bind(0).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let serving = tokio::spawn(listener.serve(axum::Router::new(), async {
        let _ = stopped.await;
    }));
    let url = tokio::time::timeout(crate::test_watchdog::TEST_WATCHDOG, async {
        loop {
            if let Some(url) = message_proxy_url("default", id) {
                return url;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let url = url::Url::parse(&url).unwrap();
    assert_eq!(url.username(), format!("duolane.default+{id}"));
    assert_eq!(url.port(), Some(port));
    assert!(url.password().is_some_and(|password| !password.is_empty()));
    stop.send(()).unwrap();
    serving.await.unwrap();
    assert!(message_proxy_url("default", id).is_none());
}
