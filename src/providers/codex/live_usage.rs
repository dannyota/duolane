#![cfg_attr(not(unix), allow(dead_code, unused_imports))]

use std::time::{Duration, SystemTime};

use super::auth::identity::{LoginChange, TokenSet};
#[cfg(unix)]
use super::auth::jwt::token_exp_ms;
use super::auth::manager::{AuthFailure, CodexAuthManager, classify_auth_failure, is_missing_auth};
use super::auth::token_store::StoredAuth;
use super::client_headers::build_codex_headers;
use super::client_proxy::{ProxyEnvironment, codex_http_client};
use super::sources::CredentialId;
use super::translate::reasoning_signature::ReasoningAccount;
use crate::auth::AuthStorage;
use crate::codex_accounts::HomeIdentity;
use crate::codex_accounts::view::LoginBinding;
#[cfg(unix)]
use crate::codex_accounts::view::SavedLogin;
use crate::config::codex_auth::AuthSource;
use crate::provider::RequestContext;

const ENDPOINT: &str = "https://chatgpt.com/backend-api/wham/usage";
const MAX_BODY: usize = 64 * 1024;
const TIMEOUT: Duration = Duration::from_secs(10);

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
    LoginRejected,
    LoginChanged,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveChatGptError {
    pub failure: LiveChatGptFailure,
}

impl From<LiveChatGptFailure> for LiveChatGptError {
    fn from(failure: LiveChatGptFailure) -> Self {
        Self { failure }
    }
}

impl LiveChatGptFailure {
    pub fn reason(self) -> Option<&'static str> {
        match self {
            Self::NotAvailable => Some("not available"),
            Self::TimedOut => Some("timed out"),
            Self::SignedOut => Some("signed out"),
            Self::LoginRejected => Some("login rejected"),
            Self::NotConfigured | Self::LoginChanged => None,
        }
    }
}

#[derive(Clone)]
pub(crate) struct LoginRecord {
    binding: LoginBinding,
    named: bool,
    credential: Option<CredentialId>,
    tag: Option<String>,
}

impl LoginRecord {
    pub(crate) fn new(
        home: Option<HomeIdentity>,
        login: Option<LoginBinding>,
        credential: Option<CredentialId>,
    ) -> Self {
        let named = login.is_some();
        let binding = LoginBinding {
            home,
            ..login.unwrap_or_default()
        };
        let tag = ReasoningAccount::new(binding.account.as_deref())
            .tag()
            .map(str::to_owned);
        Self {
            binding,
            named,
            credential,
            tag,
        }
    }

    pub(crate) fn home(&self) -> &Option<HomeIdentity> {
        &self.binding.home
    }

    pub(crate) fn login(&self) -> Option<&LoginBinding> {
        self.named.then_some(&self.binding)
    }

    pub(crate) fn credential(&self) -> Option<CredentialId> {
        self.credential
    }

    pub(crate) fn tag(&self) -> Option<&str> {
        self.tag.as_deref()
    }
}

pub(crate) struct LiveReply {
    pub(crate) result: Result<LiveChatGptUsage, LiveChatGptError>,
    pub(crate) login: Option<LoginRecord>,
}

#[derive(Default)]
struct Attempted {
    home: Option<HomeIdentity>,
    record: std::cell::RefCell<Option<LoginRecord>>,
}

impl Attempted {
    fn at(home: Option<HomeIdentity>) -> Self {
        let attempted = Self {
            home,
            ..Default::default()
        };
        attempted.keep(None, None);
        attempted
    }

    fn keep(&self, login: Option<LoginBinding>, credential: Option<CredentialId>) {
        *self.record.borrow_mut() = Some(LoginRecord::new(self.home.clone(), login, credential));
    }

    fn keep_login(&self, login: &TokenSet) {
        self.keep(
            Some(LoginBinding {
                home: None,
                account: login.account_id().map(str::to_owned),
                email: login.email(),
                subject: login.subject(),
            }),
            Some(CredentialId::for_chatgpt_auth(&login.auth)),
        );
    }

    fn tag(&self) -> Result<String, LiveChatGptFailure> {
        let record = self.record.borrow();
        record
            .as_ref()
            .and_then(LoginRecord::tag)
            .map(str::to_owned)
            .ok_or(LiveChatGptFailure::NotAvailable)
    }

    fn rejected(&self, credential: CredentialId) -> LiveChatGptFailure {
        let held = self
            .record
            .borrow()
            .as_ref()
            .and_then(LoginRecord::credential);
        if held != Some(credential) {
            self.keep(None, Some(credential));
        }
        LiveChatGptFailure::LoginRejected
    }

    fn refresh_failure(&self, error: &anyhow::Error, login: &StoredAuth) -> LiveChatGptFailure {
        match classify_auth_failure(error) {
            AuthFailure::Rejected(id) => self.rejected(id),
            AuthFailure::Other if login.refresh.is_empty() => LiveChatGptFailure::LoginRejected,
            _ => LiveChatGptFailure::NotAvailable,
        }
    }

    async fn bounded(
        &self,
        task: impl Future<Output = Result<LiveChatGptUsage, LiveChatGptFailure>>,
        timeout: Duration,
        mut cancel: tokio::sync::watch::Receiver<bool>,
    ) -> Result<LiveChatGptUsage, LiveChatGptError> {
        let result = tokio::select! {
            result = tokio::time::timeout(timeout, task) => result.unwrap_or(Err(LiveChatGptFailure::TimedOut)),
            _ = async { loop {
                if cancel.changed().await.is_err() || *cancel.borrow_and_update() { break; }
            }} => Err(LiveChatGptFailure::NotAvailable),
        };
        result.map_err(LiveChatGptError::from)
    }
}

async fn request_usage(
    client: &reqwest::Client,
    endpoint: &str,
    login: &StoredAuth,
    tag: String,
) -> Result<Option<LiveChatGptUsage>, LiveChatGptFailure> {
    let ctx = RequestContext {
        recovery_budget: Default::default(),
        req_id: String::new(),
        session_id: None,
        traffic: None,
        monitor: None,
        passthrough: None,
    };
    let headers =
        build_codex_headers(login, &ctx, false).map_err(|_| LiveChatGptFailure::SignedOut)?;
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
        return Ok(None);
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
    Ok(Some(LiveChatGptUsage {
        primary: limits
            .and_then(|v| v.get("primary_window"))
            .and_then(window),
        secondary: limits
            .and_then(|v| v.get("secondary_window"))
            .and_then(window),
        observed_at: SystemTime::now(),
        account_tag: tag,
    }))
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

#[cfg(test)]
async fn fetch_with<S: AuthStorage<StoredAuth> + 'static>(
    manager: &CodexAuthManager<S>,
    sources: &[AuthSource],
    base_url: &str,
    client: &reqwest::Client,
    endpoint: &str,
    timeout: Duration,
    cancel: tokio::sync::watch::Receiver<bool>,
) -> Result<LiveChatGptUsage, LiveChatGptError> {
    let attempted = Attempted::default();
    fetch_sending(
        manager, sources, base_url, client, endpoint, timeout, cancel, &attempted,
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
    cancel: tokio::sync::watch::Receiver<bool>,
    attempted: &Attempted,
) -> Result<LiveChatGptUsage, LiveChatGptError> {
    if !configured(sources, base_url) {
        return Err(LiveChatGptFailure::NotConfigured.into());
    }
    if *cancel.borrow() {
        return Err(LiveChatGptFailure::NotAvailable.into());
    }
    let task = async {
        if let Ok(Some(stored)) = manager.stored_tokens().await {
            attempted.keep_login(&stored);
        }
        let login = match manager.get_tokens().await {
            Ok(login) => login,
            Err(error) => {
                if is_missing_auth(&error) {
                    return Err(LiveChatGptFailure::SignedOut);
                }
                if let AuthFailure::Rejected(id) = classify_auth_failure(&error) {
                    return Err(attempted.rejected(id));
                }
                return Err(LiveChatGptFailure::NotAvailable);
            }
        };
        attempted.keep_login(&login);
        if login.auth.access.is_empty() {
            return Err(LiveChatGptFailure::SignedOut);
        }
        if let Some(usage) = request_usage(client, endpoint, &login.auth, attempted.tag()?).await? {
            return Ok(usage);
        }
        manager.bind_login(Some(&login));
        let latest = manager
            .replace_rejected(&login.auth.access)
            .await
            .map_err(|error| attempted.refresh_failure(&error, &login.auth))?;
        let account = ReasoningAccount::new(login.auth.account_id.as_deref());
        if manager.login_change(&account, &latest) != LoginChange::Same {
            return Err(LiveChatGptFailure::LoginChanged);
        }
        attempted.keep_login(&latest);
        request_usage(client, endpoint, &latest.auth, attempted.tag()?)
            .await?
            .ok_or(LiveChatGptFailure::LoginRejected)
    };
    attempted.bounded(task, timeout, cancel).await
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

    pub(crate) async fn read_live_usage(
        &self,
        sources: &[AuthSource],
        endpoint: Option<&str>,
        cancel: tokio::sync::watch::Receiver<bool>,
    ) -> LiveReply {
        let (client, endpoint) = usage_route(endpoint);
        let attempted = Attempted::default();
        if !configured(sources, &self.client.base_url) {
            return reply(Err(LiveChatGptFailure::NotConfigured.into()), attempted);
        }
        let Ok(bound) = self.bind().await else {
            return reply(Err(LiveChatGptFailure::NotAvailable.into()), attempted);
        };
        let manager = bound.client.auth_manager();
        let attempted = Attempted::at(manager.store.home_identity());
        let result = fetch_sending(
            manager,
            sources,
            &bound.client.base_url,
            &client,
            &endpoint,
            TIMEOUT,
            cancel,
            &attempted,
        )
        .await;
        reply(result, attempted)
    }

    #[cfg(unix)]
    pub(crate) async fn read_saved_usage(
        &self,
        sources: &[AuthSource],
        saved: impl FnOnce() -> Option<SavedLogin>,
        endpoint: Option<&str>,
        cancel: tokio::sync::watch::Receiver<bool>,
    ) -> LiveReply {
        let (client, endpoint) = usage_route(endpoint);
        let attempted = Attempted::default();
        if !configured(sources, &self.client.base_url) {
            return reply(Err(LiveChatGptFailure::NotConfigured.into()), attempted);
        }
        let Some(saved) = saved().filter(|saved| !lapsed(&saved.auth)) else {
            return reply(Err(LiveChatGptFailure::LoginChanged.into()), attempted);
        };
        let attempted = Attempted::at(saved.binding.home.clone());
        attempted.keep(
            Some(saved.binding),
            Some(CredentialId::for_chatgpt_auth(&saved.auth)),
        );
        let task = async {
            request_usage(&client, &endpoint, &saved.auth, attempted.tag()?)
                .await?
                .ok_or(LiveChatGptFailure::LoginRejected)
        };
        let result = attempted.bounded(task, TIMEOUT, cancel).await;
        reply(result, attempted)
    }
}

fn reply(result: Result<LiveChatGptUsage, LiveChatGptError>, attempted: Attempted) -> LiveReply {
    LiveReply {
        result,
        login: attempted.record.into_inner(),
    }
}

#[cfg(unix)]
fn lapsed(login: &StoredAuth) -> bool {
    let now = jiff::Timestamp::now().as_millisecond();
    token_exp_ms(&login.access)
        .is_some_and(|expires| i64::try_from(expires).is_ok_and(|expires| expires <= now))
}

fn usage_route(endpoint: Option<&str>) -> (reqwest::Client, String) {
    #[cfg(test)]
    if let Some(endpoint) = endpoint {
        let client = crate::tls::client_builder().build().unwrap();
        return (client, endpoint.to_owned());
    }
    let client = codex_http_client(&ProxyEnvironment::from_env());
    (client, endpoint.unwrap_or(ENDPOINT).to_owned())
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
}
