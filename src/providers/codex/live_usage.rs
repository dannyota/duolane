use std::time::{Duration, SystemTime};

use super::auth::manager::{AuthFailure, CodexAuthManager, classify_auth_failure, is_missing_auth};
use super::auth::token_store::StoredAuth;
use super::client_headers::build_codex_headers;
use super::client_proxy::{ProxyEnvironment, codex_http_client};
use super::translate::reasoning_signature::ReasoningAccount;
use crate::auth::AuthStorage;
use crate::config::codex_auth::AuthSource;
use crate::provider::RequestContext;

const ENDPOINT: &str = "https://chatgpt.com/backend-api/wham/usage";
const MAX_BODY: usize = 64 * 1024;

#[derive(Debug, Clone, PartialEq)]
pub struct LiveChatGptWindow {
    pub used_percent: Option<f64>,
    pub window_seconds: u64,
    pub reset_at: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LiveChatGptUsage {
    pub primary: Option<LiveChatGptWindow>,
    pub secondary: Option<LiveChatGptWindow>,
    pub observed_at: SystemTime,
    pub account_tag: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LiveChatGptFailure {
    NotConfigured,
    NotAvailable,
    TimedOut,
    SignedOut,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveChatGptError {
    pub failure: LiveChatGptFailure,
    pub account_tag: Option<String>,
}

impl From<LiveChatGptFailure> for LiveChatGptError {
    fn from(failure: LiveChatGptFailure) -> Self {
        Self {
            failure,
            account_tag: None,
        }
    }
}

#[derive(Clone)]
pub(crate) struct SentLogin {
    pub(crate) home: Option<String>,
    pub(crate) account: Option<String>,
    pub(crate) email: Option<String>,
    pub(crate) subject: Option<String>,
}

impl LiveChatGptFailure {
    pub fn reason(self) -> Option<&'static str> {
        match self {
            Self::NotAvailable => Some("not available"),
            Self::TimedOut => Some("timed out"),
            Self::SignedOut => Some("signed out"),
            Self::NotConfigured => None,
        }
    }
}

pub async fn read_live_chatgpt_usage<S: AuthStorage<StoredAuth> + 'static>(
    manager: &CodexAuthManager<S>,
    sources: &[AuthSource],
    base_url: &str,
    cancel: tokio::sync::watch::Receiver<bool>,
) -> Result<LiveChatGptUsage, LiveChatGptError> {
    if !configured(sources, base_url) {
        return Err(LiveChatGptFailure::NotConfigured.into());
    }
    let client = codex_http_client(&ProxyEnvironment::from_env());
    fetch_with(
        manager,
        sources,
        base_url,
        &client,
        ENDPOINT,
        Duration::from_secs(10),
        cancel,
    )
    .await
}

fn configured(sources: &[AuthSource], base_url: &str) -> bool {
    sources.contains(&AuthSource::ChatGpt)
        && url::Url::parse(base_url).is_ok_and(|url| {
            url.scheme() == "https"
                && url.host_str() == Some("chatgpt.com")
                && url.port_or_known_default() == Some(443)
                && url.username().is_empty()
                && url.password().is_none()
                && url.query().is_none()
                && url.fragment().is_none()
                && (url.path() == "/backend-api" || url.path().starts_with("/backend-api/"))
        })
}

async fn fetch_with<S: AuthStorage<StoredAuth> + 'static>(
    manager: &CodexAuthManager<S>,
    sources: &[AuthSource],
    base_url: &str,
    client: &reqwest::Client,
    endpoint: &str,
    timeout: Duration,
    cancel: tokio::sync::watch::Receiver<bool>,
) -> Result<LiveChatGptUsage, LiveChatGptError> {
    fetch_sending(
        manager,
        sources,
        base_url,
        client,
        endpoint,
        timeout,
        cancel,
        &Default::default(),
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn fetch_sending<S: AuthStorage<StoredAuth> + 'static>(
    manager: &CodexAuthManager<S>,
    sources: &[AuthSource],
    base_url: &str,
    client: &reqwest::Client,
    endpoint: &str,
    timeout: Duration,
    mut cancel: tokio::sync::watch::Receiver<bool>,
    sent: &std::cell::RefCell<Option<SentLogin>>,
) -> Result<LiveChatGptUsage, LiveChatGptError> {
    if !configured(sources, base_url) {
        return Err(LiveChatGptFailure::NotConfigured.into());
    }
    if *cancel.borrow() {
        return Err(LiveChatGptFailure::NotAvailable.into());
    }
    let account_tag = std::cell::RefCell::new(None);
    let task = async {
        let login = match manager.get_tokens().await {
            Ok(login) => login,
            Err(error) => {
                if is_missing_auth(&error)
                    || matches!(classify_auth_failure(&error), AuthFailure::Rejected(_))
                {
                    return Err(LiveChatGptFailure::SignedOut);
                }
                return Err(LiveChatGptFailure::NotAvailable);
            }
        };
        *sent.borrow_mut() = Some(SentLogin {
            home: None,
            account: login.auth.account_id.clone().filter(|id| !id.is_empty()),
            email: login.email(),
            subject: login.subject(),
        });
        let auth = login.auth;
        if auth.access.is_empty() {
            return Err(LiveChatGptFailure::SignedOut);
        }
        let account = ReasoningAccount::new(auth.account_id.as_deref());
        let tag = account
            .tag()
            .ok_or(LiveChatGptFailure::NotAvailable)?
            .to_owned();
        *account_tag.borrow_mut() = Some(tag.clone());
        let ctx = RequestContext {
            recovery_budget: Default::default(),
            req_id: String::new(),
            session_id: None,
            traffic: None,
            monitor: None,
            passthrough: None,
        };
        let headers =
            build_codex_headers(&auth, &ctx, false).map_err(|_| LiveChatGptFailure::SignedOut)?;
        let mut request = client.get(endpoint);
        for name in [
            http::header::AUTHORIZATION,
            http::header::HeaderName::from_static("chatgpt-account-id"),
            http::header::USER_AGENT,
        ] {
            if let Some(value) = headers.get(&name) {
                request = request.header(name, value);
            }
        }
        let mut response = request
            .send()
            .await
            .map_err(|_| LiveChatGptFailure::NotAvailable)?;
        if response.status() == reqwest::StatusCode::UNAUTHORIZED {
            return Err(LiveChatGptFailure::SignedOut);
        }
        if !response.status().is_success() {
            return Err(LiveChatGptFailure::NotAvailable);
        }
        let mut body = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| LiveChatGptFailure::NotAvailable)?
        {
            if chunk.len() > MAX_BODY.saturating_sub(body.len()) {
                return Err(LiveChatGptFailure::NotAvailable);
            }
            body.extend_from_slice(&chunk);
        }
        let data: serde_json::Value =
            serde_json::from_slice(&body).map_err(|_| LiveChatGptFailure::NotAvailable)?;
        let limits = data.get("rate_limit");
        let result = LiveChatGptUsage {
            primary: limits
                .and_then(|v| v.get("primary_window"))
                .and_then(window),
            secondary: limits
                .and_then(|v| v.get("secondary_window"))
                .and_then(window),
            observed_at: SystemTime::now(),
            account_tag: tag,
        };
        Ok(result)
    };
    let result = tokio::select! {
        result = tokio::time::timeout(timeout, task) => result.unwrap_or(Err(LiveChatGptFailure::TimedOut)),
        _ = async { loop {
            if cancel.changed().await.is_err() || *cancel.borrow_and_update() { break; }
        }} => Err(LiveChatGptFailure::NotAvailable),
    };
    result.map_err(|failure| LiveChatGptError {
        failure,
        account_tag: account_tag.into_inner(),
    })
}

fn window(value: &serde_json::Value) -> Option<LiveChatGptWindow> {
    let used = value.get("used_percent")?.as_f64()?;
    let seconds = value.get("limit_window_seconds")?.as_u64()?;
    let reset_at = value.get("reset_at")?.as_u64()?;
    if !used.is_finite()
        || !(0.0..=100.0).contains(&used)
        || !(60..=31_536_000_000).contains(&seconds)
        || !(1..=253_402_300_799).contains(&reset_at)
    {
        return None;
    }
    Some(LiveChatGptWindow {
        used_percent: Some(used),
        window_seconds: seconds,
        reset_at,
    })
}

#[cfg(test)]
#[path = "live_usage_tests.rs"]
mod tests;

impl super::CodexProvider {
    pub(crate) fn live_usage_configured(
        &self,
        sources: &[crate::config::codex_auth::AuthSource],
    ) -> bool {
        configured(sources, &self.client.base_url)
    }

    pub(crate) async fn read_live_usage_sent(
        &self,
        sources: &[crate::config::codex_auth::AuthSource],
        cancel: tokio::sync::watch::Receiver<bool>,
    ) -> (
        Result<LiveChatGptUsage, LiveChatGptError>,
        Option<SentLogin>,
    ) {
        let client = codex_http_client(&ProxyEnvironment::from_env());
        self.send_as_bound(sources, &client, ENDPOINT, cancel).await
    }

    async fn send_as_bound(
        &self,
        sources: &[AuthSource],
        client: &reqwest::Client,
        endpoint: &str,
        cancel: tokio::sync::watch::Receiver<bool>,
    ) -> (
        Result<LiveChatGptUsage, LiveChatGptError>,
        Option<SentLogin>,
    ) {
        if !configured(sources, &self.client.base_url) {
            return (Err(LiveChatGptFailure::NotConfigured.into()), None);
        }
        let Ok(bound) = self.bind().await else {
            return (Err(LiveChatGptFailure::NotAvailable.into()), None);
        };
        let manager = bound.client.auth_manager();
        let home = manager.store.home_identity();
        let sent = Default::default();
        let result = fetch_sending(
            manager,
            sources,
            &bound.client.base_url,
            client,
            endpoint,
            Duration::from_secs(10),
            cancel,
            &sent,
        )
        .await;
        let sent = sent.into_inner().map(|login| SentLogin { home, ..login });
        (result, sent)
    }
}

#[cfg(test)]
impl super::CodexProvider {
    pub(crate) fn live_test_provider(path: std::path::PathBuf) -> Self {
        let store = super::auth::token_store::CodexTokenStore::new(
            super::auth::token_store::CodexCliAuthStore::new(path),
        );
        let manager = CodexAuthManager::new(store);
        let client = super::client::CodexHttpClient::new_with_client(
            crate::tls::client_builder().build().unwrap(),
            manager,
            "https://chatgpt.com/backend-api".into(),
        );
        Self::with_client(std::sync::Arc::new(client))
    }

    pub(crate) fn live_resolving_test_provider(token_endpoint: &str) -> Self {
        let manager = CodexAuthManager::new_with_token_endpoint(
            super::auth::token_store::unbound_store(),
            token_endpoint.into(),
        );
        let client = super::client::CodexHttpClient::new_with_client(
            crate::tls::client_builder().build().unwrap(),
            manager,
            "https://chatgpt.com/backend-api".into(),
        );
        Self::with_client(std::sync::Arc::new(client))
    }

    pub(crate) async fn read_live_usage_at(
        &self,
        sources: &[AuthSource],
        endpoint: &str,
        cancel: tokio::sync::watch::Receiver<bool>,
    ) -> (
        Result<LiveChatGptUsage, LiveChatGptError>,
        Option<SentLogin>,
    ) {
        let client = crate::tls::client_builder().build().unwrap();
        self.send_as_bound(sources, &client, endpoint, cancel).await
    }
}
