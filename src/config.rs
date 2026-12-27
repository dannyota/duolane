mod auto_review;
pub use auto_review::{auto_review_effort, auto_review_model};
mod gemini;
pub use gemini::{DEFAULT_GEMINI_BASE_URL, gemini_base_url, gemini_enabled};
mod codex_access_program;
pub use codex_access_program::{CodexAccessProgram, codex_access_program};
mod codex_base_instructions;
pub use codex_base_instructions::codex_base_instructions;
pub mod codex_auth;
pub use codex_auth::openai_base_url;
mod codex_full_lane;
pub use codex_full_lane::codex_full_lane;
mod codex_pin_version;
pub use codex_pin_version::{
    CODEX_PIN_VERSION_ENV, PinSet, PinVersion, codex_pin_version, codex_pin_version_for_request,
};
mod codex_transport;
pub use codex_transport::{
    CODEX_DEFAULT_HEADER_TIMEOUT_MS, CODEX_MIN_HEADER_TIMEOUT_MS, CodexRequestCompression,
    CodexTransport, codex_auto_ws_max_bytes, codex_header_timeout_ms, codex_request_compression,
    codex_transport,
};
mod monitor;
pub use monitor::monitor_session_switch_reminder;

use crate::paths;
use serde::Deserialize;
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AliasProvider {
    Anthropic,
    Codex,
}

impl AliasProvider {
    pub fn as_str(&self) -> &str {
        match self {
            AliasProvider::Anthropic => "anthropic",
            AliasProvider::Codex => "codex",
        }
    }
}

#[derive(Debug, Clone)]
pub struct LoadedConfig {
    pub bind_address: String,
    pub port: u16,
    pub alias_provider: AliasProvider,
    pub log_verbose: bool,
    pub log_stderr: bool,
    pub config_dir: PathBuf,
}

#[derive(Deserialize)]
struct FileConfig {
    #[serde(rename = "bindAddress")]
    pub bind_address: Option<String>,
    pub port: Option<u16>,
    #[serde(rename = "aliasProvider")]
    pub alias_provider: Option<String>,
    #[serde(rename = "autoReviewModel")]
    pub auto_review_model: Option<String>,
    #[serde(rename = "autoReviewEffort")]
    pub auto_review_effort: Option<serde_json::Value>,
    pub log: Option<FileLog>,
    pub monitor: Option<monitor::MonitorConfig>,
    pub codex: Option<CodexConfig>,
    pub gemini: Option<gemini::GeminiConfig>,
    #[serde(rename = "authToken")]
    pub auth_token: Option<String>,
    #[serde(rename = "allowedHosts")]
    pub allowed_hosts: Option<Vec<String>>,
    pub intercept: Option<bool>,
    #[serde(rename = "interceptPort")]
    pub intercept_port: Option<u16>,
}

#[derive(Deserialize, Clone)]
struct CodexConfig {
    #[serde(rename = "baseUrl")]
    pub base_url: Option<String>,
    #[serde(rename = "originator")]
    pub originator: Option<String>,
    #[serde(rename = "userAgent")]
    pub user_agent: Option<String>,
    #[serde(rename = "previousResponseId")]
    pub previous_response_id: Option<bool>,
    #[serde(rename = "serverCompaction")]
    pub server_compaction: Option<bool>,
    #[serde(rename = "responsesApi")]
    pub responses_api: Option<bool>,
    #[serde(rename = "fullLane")]
    pub full_lane: Option<bool>,
    #[serde(rename = "imagesApi")]
    pub images_api: Option<bool>,
    #[serde(rename = "imagesBaseUrl")]
    pub images_base_url: Option<String>,
    #[serde(rename = "transcriptionsApi")]
    pub transcriptions_api: Option<bool>,
    #[serde(rename = "serviceTier")]
    pub service_tier: Option<String>,
    #[serde(rename = "serviceTiers")]
    pub service_tiers: Option<BTreeMap<String, String>>,
    #[serde(rename = "reasoningSummary")]
    pub reasoning_summary: Option<String>,
    #[serde(rename = "effort")]
    pub effort: Option<String>,
    #[serde(rename = "model")]
    pub model: Option<String>,
    #[serde(rename = "pinVersion")]
    pub pin_version: Option<Box<serde_json::value::RawValue>>,
    pub transport: Option<String>,
    #[serde(rename = "requestCompression")]
    pub request_compression: Option<String>,
    #[serde(rename = "autoWebSocketMaxBytes")]
    pub auto_websocket_max_bytes: Option<serde_json::Value>,
    #[serde(rename = "headerTimeoutMs")]
    pub header_timeout_ms: Option<u64>,
}

#[derive(Deserialize)]
struct FileLog {
    pub verbose: Option<bool>,
    pub stderr: Option<bool>,
}

fn parse_alias(raw: &str) -> Option<AliasProvider> {
    match raw {
        "anthropic" => Some(AliasProvider::Anthropic),
        "codex" => Some(AliasProvider::Codex),
        _ => None,
    }
}

fn read_file_config(config_dir: &Path) -> Option<FileConfig> {
    let path = config_dir.join("config.json");
    let raw = fs::read_to_string(path).ok()?;
    serde_json::from_str(&raw).ok()
}

pub fn load_config() -> LoadedConfig {
    let env = paths::DirResolverEnv::default();
    let config_dir = paths::resolve_config_dir(&env);
    load_config_from_env(&env.env, config_dir)
}

pub fn load_config_for_env(env: &HashMap<String, String>) -> LoadedConfig {
    let home = env
        .get("HOME")
        .or_else(|| env.get("USERPROFILE"))
        .cloned()
        .unwrap_or_else(|| "/".to_string());
    let resolver_env = paths::DirResolverEnv {
        platform: std::env::consts::OS.to_string(),
        env: env.clone(),
        home,
    };
    let config_dir = paths::resolve_config_dir(&resolver_env);
    load_config_from_env(env, config_dir)
}

fn load_config_from_env(env: &HashMap<String, String>, config_dir: PathBuf) -> LoadedConfig {
    let file = read_file_config(&config_dir);

    let mut out = LoadedConfig {
        bind_address: "127.0.0.1".to_string(),
        port: 18765,
        alias_provider: AliasProvider::Anthropic,
        log_verbose: false,
        log_stderr: false,
        config_dir: config_dir.clone(),
    };

    if let Some(raw) = env.get("DUOLANE_BIND_ADDRESS") {
        out.bind_address = raw.clone();
    } else if let Some(bind_address) = file.as_ref().and_then(|f| f.bind_address.clone()) {
        out.bind_address = bind_address;
    }

    if let Some(raw) = env.get("DUOLANE_ALIAS_PROVIDER") {
        if let Some(alias) = parse_alias(raw) {
            out.alias_provider = alias;
        }
    } else if let Some(alias_provider) = file
        .as_ref()
        .and_then(|f| f.alias_provider.as_deref())
        .and_then(parse_alias)
    {
        out.alias_provider = alias_provider;
    }

    if let Some(raw) = env.get("PORT") {
        if let Ok(port) = raw.parse::<u16>() {
            out.port = port;
        }
    } else if let Some(port) = file.as_ref().and_then(|f| f.port) {
        out.port = port;
    }

    if env.contains_key("DUOLANE_LOG_VERBOSE") {
        out.log_verbose = true;
    } else if let Some(value) = file
        .as_ref()
        .and_then(|f| f.log.as_ref().and_then(|v| v.verbose))
    {
        out.log_verbose = value;
    }

    if env.contains_key("DUOLANE_LOG_STDERR") {
        out.log_stderr = true;
    } else if let Some(value) = file
        .as_ref()
        .and_then(|f| f.log.as_ref().and_then(|v| v.stderr))
    {
        out.log_stderr = value;
    }

    out
}

pub fn config_path() -> PathBuf {
    paths::config_dir().join("config.json")
}

pub fn check_config_file() -> anyhow::Result<()> {
    let path = config_path();
    let raw = match fs::read_to_string(&path) {
        Ok(raw) => raw,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => anyhow::bail!("cannot read {}: {error}", path.display()),
    };
    serde_json::from_str::<FileConfig>(&raw)
        .map(|_| ())
        .map_err(|error| {
            anyhow::anyhow!(
                "cannot parse {}: invalid JSON or setting at line {}, column {}",
                path.display(),
                error.line(),
                error.column()
            )
        })
}

pub fn port() -> u16 {
    load_config().port
}

pub fn bind_address() -> String {
    load_config().bind_address
}

pub fn alias_provider() -> AliasProvider {
    load_config().alias_provider
}

pub fn log_verbose() -> bool {
    load_config().log_verbose
}

pub fn log_stderr() -> bool {
    load_config().log_stderr
}

pub fn config_override_summary_lines(cfg: &LoadedConfig) -> Vec<String> {
    let file = read_file_config(&cfg.config_dir);
    let env: HashMap<_, _> = crate::paths::environment_snapshot();
    let mut out = Vec::new();
    if env.contains_key("DUOLANE_BIND_ADDRESS") {
        out.push("bindAddress (env)".to_string());
    }
    if env.contains_key("PORT") {
        out.push("port (env)".to_string());
    }
    if env.contains_key("DUOLANE_ALIAS_PROVIDER") {
        out.push("aliasProvider (env)".to_string());
    }
    if env.contains_key("DUOLANE_LOG_VERBOSE") {
        out.push("log.verbose (env)".to_string());
    }
    if env.contains_key("DUOLANE_LOG_STDERR") {
        out.push("log.stderr (env)".to_string());
    }
    if env.contains_key("DUOLANE_CODEX_RESPONSES_API") {
        out.push("codex.responsesApi (env)".to_string());
    }
    out.extend(gemini::env_source(&env));
    out.extend(codex_transport::compression_env_source(&env));
    out.extend(codex_transport::auto_ws_max_bytes_env_source(&env));
    if env.contains_key("DUOLANE_CODEX_FULL_LANE") {
        out.push("codex.fullLane (env)".to_string());
    }
    if env.contains_key("DUOLANE_CODEX_IMAGES_API") {
        out.push("codex.imagesApi (env)".to_string());
    }
    if env.contains_key("DUOLANE_CODEX_IMAGES_BASE_URL") {
        out.push("codex.imagesBaseUrl (env)".to_string());
    }
    if env.contains_key("DUOLANE_CODEX_TRANSCRIPTIONS_API") {
        out.push("codex.transcriptionsApi (env)".to_string());
    }
    if env
        .get("DUOLANE_CODEX_REASONING_SUMMARY")
        .is_some_and(|raw| !raw.is_empty())
    {
        out.push("DUOLANE_CODEX_REASONING_SUMMARY (env)".to_string());
    }
    out.extend(codex_base_instructions::env_source(&env));
    out.extend(codex_access_program::summary_line(&env, &cfg.config_dir));
    if env.contains_key("DUOLANE_CODEX_SERVER_COMPACTION") {
        out.push("DUOLANE_CODEX_SERVER_COMPACTION (env)".to_string());
    }
    if env
        .get("DUOLANE_AUTO_REVIEW_MODEL")
        .is_some_and(|raw| !raw.is_empty())
    {
        out.push("DUOLANE_AUTO_REVIEW_MODEL (env)".to_string());
    }
    if env
        .get("DUOLANE_AUTO_REVIEW_EFFORT")
        .is_some_and(|v| auto_review::valid_auto_review_effort(v))
    {
        out.push("DUOLANE_AUTO_REVIEW_EFFORT (env)".to_string());
    }
    if let Some(enabled) = codex_base_instructions::file_value(&cfg.config_dir) {
        out.push(format!("codex.baseInstructions: {enabled}"));
    }
    if let Some(line) = codex_pin_version::summary_line(
        &env,
        file.as_ref()
            .and_then(|f| f.codex.as_ref())
            .and_then(|c| c.pin_version.as_deref()),
    ) {
        out.push(line);
    }
    if let Some(line) = monitor::summary_line(
        &env,
        file.as_ref()
            .and_then(|f| f.monitor.as_ref())
            .and_then(|m| m.session_switch_reminder),
    ) {
        out.push(line);
    }
    if let Some(file_cfg) = file {
        if file_cfg
            .auto_review_effort
            .as_ref()
            .and_then(serde_json::Value::as_str)
            .is_some_and(auto_review::valid_auto_review_effort)
        {
            out.push("autoReviewEffort (config)".to_string());
        }
        if let Some(bind_address) = file_cfg.bind_address {
            out.push(format!("bindAddress: {bind_address}"));
        }
        if let Some(p) = file_cfg.port {
            out.push(format!("port: {p}"));
        }
        if let Some(alias) = file_cfg.alias_provider {
            out.push(format!("aliasProvider: {alias}"));
        }
        if file_cfg
            .auto_review_model
            .is_some_and(|model| !model.is_empty())
        {
            out.push("autoReviewModel (config)".to_string());
        }
        if let Some(log) = file_cfg.log {
            if let Some(v) = log.verbose {
                out.push(format!("log.verbose: {v}"));
            }
            if let Some(v) = log.stderr {
                out.push(format!("log.stderr: {v}"));
            }
        }
        if let Some(codex) = file_cfg.codex {
            if codex
                .reasoning_summary
                .is_some_and(|value| !value.is_empty())
            {
                out.push("codex.reasoningSummary (config)".to_string());
            }
            if let Some(enabled) = codex.server_compaction {
                out.push(format!("codex.serverCompaction: {enabled}"));
            }
            if codex.responses_api == Some(true) {
                out.push("codex.responsesApi: true".to_string());
            }
            out.extend(codex_transport::compression_file_source(
                codex.request_compression.as_deref(),
            ));
            if let Some(value) = codex
                .auto_websocket_max_bytes
                .as_ref()
                .and_then(codex_transport::parse_auto_ws_file_value)
            {
                out.push(format!("codex.autoWebSocketMaxBytes: {value}"));
            }
            if codex.full_lane == Some(true) {
                out.push("codex.fullLane: true".to_string());
            }
            if codex.images_api == Some(true) {
                out.push("codex.imagesApi: true".to_string());
            }
            if codex.images_base_url.is_some() {
                out.push("codex.imagesBaseUrl (config)".to_string());
            }
            if codex.transcriptions_api == Some(true) {
                out.push("codex.transcriptionsApi: true".to_string());
            }
            if let Some(ms) = codex.header_timeout_ms {
                out.push(format!("codex.headerTimeoutMs: {ms}"));
            }
        }
    }
    out
}

pub fn is_verbose() -> bool {
    log_verbose()
}

pub fn auth_token() -> Option<String> {
    std::env::var("DUOLANE_AUTH_TOKEN")
        .ok()
        .or_else(|| read_file_config(&paths::config_dir())?.auth_token)
        .map(|token| token.trim().to_string())
        .filter(|token| !token.is_empty())
}

pub fn allowed_hosts() -> Vec<String> {
    let hosts = match std::env::var("DUOLANE_ALLOWED_HOSTS") {
        Ok(raw) => raw.split(',').map(str::to_string).collect(),
        Err(_) => read_file_config(&paths::config_dir())
            .and_then(|file| file.allowed_hosts)
            .unwrap_or_default(),
    };
    hosts
        .iter()
        .map(|host| host.trim().to_ascii_lowercase())
        .filter(|host| !host.is_empty())
        .collect()
}

pub fn intercept_file_settings() -> (Option<bool>, Option<u16>) {
    read_file_config(&paths::config_dir())
        .map_or((None, None), |file| (file.intercept, file.intercept_port))
}

pub fn upstream_url_settings() -> Vec<(&'static str, String)> {
    let file = read_file_config(&paths::config_dir());
    let (base_url, images_base_url, gemini_base_url) = file.map_or((None, None, None), |file| {
        let codex = file.codex;
        let gemini_base_url = file.gemini.and_then(|gemini| gemini.base_url);
        let (base_url, images_base_url) = codex.map_or((None, None), |codex| {
            (codex.base_url, codex.images_base_url)
        });
        (base_url, images_base_url, gemini_base_url)
    });
    let env = |name: &str| std::env::var_os(name).map(|raw| raw.to_string_lossy().into_owned());
    [
        ("DUOLANE_CODEX_BASE_URL", env("DUOLANE_CODEX_BASE_URL")),
        ("codex.baseUrl", base_url),
        (
            "DUOLANE_CODEX_IMAGES_BASE_URL",
            env("DUOLANE_CODEX_IMAGES_BASE_URL"),
        ),
        ("codex.imagesBaseUrl", images_base_url),
        (
            "DUOLANE_ANTHROPIC_BASE_URL",
            env("DUOLANE_ANTHROPIC_BASE_URL"),
        ),
        ("DUOLANE_GEMINI_BASE_URL", env("DUOLANE_GEMINI_BASE_URL")),
        ("gemini.baseUrl", gemini_base_url),
    ]
    .into_iter()
    .filter_map(|(setting, value)| Some((setting, value?)))
    .collect()
}

pub fn anthropic_base_url() -> String {
    let env: HashMap<_, _> = crate::paths::environment_snapshot();
    if let Some(raw) = env.get("DUOLANE_ANTHROPIC_BASE_URL") {
        return raw.clone();
    }
    "https://api.anthropic.com".to_string()
}

pub fn codex_base_url(default: &str) -> String {
    let env: HashMap<_, _> = crate::paths::environment_snapshot();
    if let Some(raw) = env.get("DUOLANE_CODEX_BASE_URL") {
        return raw.clone();
    }
    let config_dir = paths::config_dir();
    if let Some(file) = read_file_config(&config_dir)
        && let Some(codex) = file.codex
        && let Some(url) = codex.base_url
    {
        return url;
    }
    default.to_string()
}

pub fn codex_originator(default: &str) -> String {
    let env: HashMap<_, _> = crate::paths::environment_snapshot();
    if let Some(raw) = env.get("DUOLANE_CODEX_ORIGINATOR") {
        return raw.clone();
    }
    let config_dir = paths::config_dir();
    if let Some(file) = read_file_config(&config_dir)
        && let Some(codex) = file.codex
        && let Some(val) = codex.originator
    {
        return val;
    }
    default.to_string()
}

pub fn codex_user_agent(default: &str) -> String {
    let env: HashMap<_, _> = crate::paths::environment_snapshot();
    if let Some(raw) = env.get("DUOLANE_CODEX_USER_AGENT") {
        return raw.clone();
    }
    if let Some(raw) = env.get("DUOLANE_USER_AGENT") {
        return raw.clone();
    }
    let config_dir = paths::config_dir();
    if let Some(file) = read_file_config(&config_dir)
        && let Some(codex) = file.codex
        && let Some(ua) = codex.user_agent
    {
        return ua;
    }
    default.to_string()
}

pub fn codex_previous_response_id() -> bool {
    let env: HashMap<_, _> = crate::paths::environment_snapshot();
    if let Some(raw) = env.get("DUOLANE_CODEX_PREVIOUS_RESPONSE_ID") {
        match raw.trim().to_ascii_lowercase().as_str() {
            "1" | "true" | "yes" | "on" => return true,
            "0" | "false" | "no" | "off" => return false,
            _ => {}
        }
    }
    let config_dir = paths::config_dir();
    if let Some(file) = read_file_config(&config_dir)
        && let Some(codex) = file.codex
        && let Some(val) = codex.previous_response_id
    {
        return val;
    }
    true
}

pub fn codex_server_compaction() -> bool {
    let env: HashMap<_, _> = crate::paths::environment_snapshot();
    if let Some(raw) = env.get("DUOLANE_CODEX_SERVER_COMPACTION") {
        match raw.trim().to_ascii_lowercase().as_str() {
            "1" | "true" | "yes" | "on" => return true,
            "0" | "false" | "no" | "off" => return false,
            _ => {}
        }
    }
    let config_dir = paths::config_dir();
    if let Some(file) = read_file_config(&config_dir)
        && let Some(codex) = file.codex
        && let Some(enabled) = codex.server_compaction
    {
        return enabled;
    }
    false
}

pub fn codex_responses_api() -> bool {
    let env: HashMap<_, _> = crate::paths::environment_snapshot();
    if let Some(raw) = env.get("DUOLANE_CODEX_RESPONSES_API") {
        return matches!(raw.to_ascii_lowercase().as_str(), "1" | "true" | "yes");
    }
    let config_dir = paths::config_dir();
    if let Some(file) = read_file_config(&config_dir)
        && let Some(codex) = file.codex
        && let Some(enabled) = codex.responses_api
    {
        return enabled;
    }
    false
}

pub fn codex_images_api() -> bool {
    let env: HashMap<_, _> = crate::paths::environment_snapshot();
    if let Some(raw) = env.get("DUOLANE_CODEX_IMAGES_API") {
        return matches!(raw.to_ascii_lowercase().as_str(), "1" | "true" | "yes");
    }
    let config_dir = paths::config_dir();
    if let Some(file) = read_file_config(&config_dir)
        && let Some(codex) = file.codex
        && let Some(enabled) = codex.images_api
    {
        return enabled;
    }
    false
}

pub fn codex_transcriptions_api() -> bool {
    let env: HashMap<_, _> = crate::paths::environment_snapshot();
    if let Some(raw) = env.get("DUOLANE_CODEX_TRANSCRIPTIONS_API") {
        return matches!(raw.to_ascii_lowercase().as_str(), "1" | "true" | "yes");
    }
    let config_dir = paths::config_dir();
    if let Some(file) = read_file_config(&config_dir)
        && let Some(codex) = file.codex
        && let Some(enabled) = codex.transcriptions_api
    {
        return enabled;
    }
    false
}

pub fn codex_images_base_url() -> String {
    let env: HashMap<_, _> = crate::paths::environment_snapshot();
    if let Some(raw) = env.get("DUOLANE_CODEX_IMAGES_BASE_URL") {
        return raw.clone();
    }
    let config_dir = paths::config_dir();
    if let Some(file) = read_file_config(&config_dir)
        && let Some(codex) = file.codex
        && let Some(url) = codex.images_base_url
    {
        return url;
    }
    "https://chatgpt.com/backend-api/codex".to_string()
}

pub fn codex_service_tier() -> Option<String> {
    crate::paths::environment_snapshot()
        .remove("DUOLANE_CODEX_SERVICE_TIER")
        .or_else(|| read_file_config(&paths::config_dir())?.codex?.service_tier)
}

pub fn codex_service_tiers() -> Option<BTreeMap<String, String>> {
    read_file_config(&paths::config_dir())?.codex?.service_tiers
}

pub fn codex_effort() -> Option<String> {
    let env: HashMap<_, _> = crate::paths::environment_snapshot();
    if let Some(raw) = env.get("DUOLANE_CODEX_EFFORT") {
        return Some(raw.clone());
    }
    let config_dir = paths::config_dir();
    if let Some(file) = read_file_config(&config_dir)
        && let Some(codex) = file.codex
    {
        return codex.effort;
    }
    None
}

pub fn codex_reasoning_summary() -> Option<String> {
    let env: HashMap<_, _> = crate::paths::environment_snapshot();
    if let Some(raw) = env
        .get("DUOLANE_CODEX_REASONING_SUMMARY")
        .filter(|raw| !raw.is_empty())
    {
        return Some(raw.clone());
    }
    let config_dir = paths::config_dir();
    if let Some(file) = read_file_config(&config_dir)
        && let Some(codex) = file.codex
        && let Some(summary) = codex.reasoning_summary.filter(|raw| !raw.is_empty())
    {
        return Some(summary);
    }
    None
}

pub fn codex_model() -> Option<String> {
    let env: HashMap<_, _> = crate::paths::environment_snapshot();
    if let Some(raw) = env.get("DUOLANE_CODEX_MODEL") {
        return Some(raw.clone());
    }
    let config_dir = paths::config_dir();
    if let Some(file) = read_file_config(&config_dir)
        && let Some(codex) = file.codex
    {
        return codex.model;
    }
    None
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use once_cell::sync::Lazy;
    use std::sync::Mutex;

    pub(crate) static ENV_LOCK: Lazy<Mutex<()>> = Lazy::new(|| Mutex::new(()));

    pub(crate) fn isolated_env(config: &tempfile::TempDir) -> Vec<EnvGuard> {
        let mut guards = vec![
            EnvGuard::unset("DUOLANE_BIND_ADDRESS"),
            EnvGuard::unset("DUOLANE_CODEX_TRANSPORT"),
            EnvGuard::unset("DUOLANE_CODEX_REQUEST_COMPRESSION"),
            EnvGuard::unset("DUOLANE_CODEX_AUTO_WS_MAX_BYTES"),
            EnvGuard::unset("DUOLANE_LOG_VERBOSE"),
            EnvGuard::unset("DUOLANE_LOG_STDERR"),
            EnvGuard::unset("DUOLANE_GEMINI"),
            EnvGuard::unset("DUOLANE_GEMINI_BASE_URL"),
            EnvGuard::unset("DUOLANE_CODEX_REASONING_SUMMARY"),
            EnvGuard::unset("DUOLANE_CODEX_SERVER_COMPACTION"),
            EnvGuard::unset("DUOLANE_CODEX_PREVIOUS_RESPONSE_ID"),
            EnvGuard::unset("DUOLANE_CODEX_BASE_INSTRUCTIONS"),
            EnvGuard::unset("DUOLANE_CODEX_ACCESS_PROGRAM"),
            EnvGuard::unset("DUOLANE_CODEX_RESPONSES_API"),
            EnvGuard::unset("DUOLANE_CODEX_FULL_LANE"),
            EnvGuard::unset("DUOLANE_CODEX_PIN_VERSION"),
            EnvGuard::unset("DUOLANE_CODEX_IMAGES_API"),
            EnvGuard::unset("DUOLANE_CODEX_IMAGES_BASE_URL"),
            EnvGuard::unset("DUOLANE_CODEX_TRANSCRIPTIONS_API"),
            EnvGuard::unset("DUOLANE_CODEX_HEADER_TIMEOUT_MS"),
            EnvGuard::unset("DUOLANE_AUTO_REVIEW_MODEL"),
            EnvGuard::unset("DUOLANE_AUTO_REVIEW_EFFORT"),
            EnvGuard::unset("DUOLANE_MONITOR_SESSION_SWITCH_REMINDER"),
        ];
        guards.push(EnvGuard::set("DUOLANE_CONFIG_DIR", config.path()));
        guards
    }

    fn config_env(config: &tempfile::TempDir) -> HashMap<String, String> {
        HashMap::from([(
            "DUOLANE_CONFIG_DIR".to_string(),
            config.path().to_string_lossy().into_owned(),
        )])
    }

    #[test]
    fn bind_address_defaults_to_loopback() {
        let config = tempfile::TempDir::new().unwrap();
        let env = config_env(&config);

        assert_eq!(load_config_for_env(&env).bind_address, "127.0.0.1");
    }

    #[test]
    fn bind_address_reads_config_and_env_takes_precedence() {
        let config = tempfile::TempDir::new().unwrap();
        std::fs::write(
            config.path().join("config.json"),
            r#"{"bindAddress":"192.0.2.10"}"#,
        )
        .unwrap();
        let mut env = config_env(&config);

        assert_eq!(load_config_for_env(&env).bind_address, "192.0.2.10");
        env.insert("DUOLANE_BIND_ADDRESS".to_string(), "0.0.0.0".to_string());
        assert_eq!(load_config_for_env(&env).bind_address, "0.0.0.0");
    }

    pub(crate) struct EnvGuard {
        key: &'static str,
        previous: Option<std::ffi::OsString>,
    }

    impl EnvGuard {
        pub(crate) fn set(key: &'static str, value: impl AsRef<std::ffi::OsStr>) -> Self {
            let previous = std::env::var_os(key);
            unsafe {
                std::env::set_var(key, value);
            }
            Self { key, previous }
        }

        pub(crate) fn unset(key: &'static str) -> Self {
            let previous = std::env::var_os(key);
            unsafe {
                std::env::remove_var(key);
            }
            Self { key, previous }
        }
    }

    impl Drop for EnvGuard {
        fn drop(&mut self) {
            unsafe {
                match self.previous.take() {
                    Some(value) => std::env::set_var(self.key, value),
                    None => std::env::remove_var(self.key),
                }
            }
        }
    }

    #[test]
    fn isolated_env_restores_an_exported_config_dir() {
        let _guard = ENV_LOCK.lock().unwrap();
        let exported = tempfile::TempDir::new().unwrap();
        let _exported_env = EnvGuard::set("DUOLANE_CONFIG_DIR", exported.path());
        {
            let config = tempfile::TempDir::new().unwrap();
            let _env = isolated_env(&config);
            assert_eq!(paths::config_dir(), config.path());
        }
        assert_eq!(paths::config_dir(), exported.path());
    }

    #[test]
    fn codex_transport_defaults_to_auto() {
        let _guard = ENV_LOCK.lock().unwrap();
        let config = tempfile::TempDir::new().unwrap();
        let _env = isolated_env(&config);
        assert_eq!(codex_transport(), CodexTransport::Auto);
    }

    #[test]
    fn codex_transport_reads_env() {
        let _guard = ENV_LOCK.lock().unwrap();
        let config = tempfile::TempDir::new().unwrap();
        let _env = isolated_env(&config);
        let _transport = EnvGuard::set("DUOLANE_CODEX_TRANSPORT", "auto");
        assert_eq!(codex_transport(), CodexTransport::Auto);
    }

    #[test]
    fn codex_transport_env_websocket() {
        let _guard = ENV_LOCK.lock().unwrap();
        let config = tempfile::TempDir::new().unwrap();
        let _env = isolated_env(&config);
        let _transport = EnvGuard::set("DUOLANE_CODEX_TRANSPORT", "websocket");
        assert_eq!(codex_transport(), CodexTransport::WebSocket);
    }

    #[test]
    fn codex_transport_invalid_env_falls_back_to_auto() {
        let _guard = ENV_LOCK.lock().unwrap();
        let config = tempfile::TempDir::new().unwrap();
        let _env = isolated_env(&config);
        let _transport = EnvGuard::set("DUOLANE_CODEX_TRANSPORT", "invalid");
        assert_eq!(codex_transport(), CodexTransport::Auto);
    }

    #[test]
    fn codex_transport_empty_env_falls_back_to_auto() {
        let _guard = ENV_LOCK.lock().unwrap();
        let config = tempfile::TempDir::new().unwrap();
        let _env = isolated_env(&config);
        let _transport = EnvGuard::set("DUOLANE_CODEX_TRANSPORT", "");
        assert_eq!(codex_transport(), CodexTransport::Auto);
    }

    #[test]
    fn codex_transport_file_and_env_precedence() {
        let _guard = ENV_LOCK.lock().unwrap();
        let config = tempfile::TempDir::new().unwrap();
        let _env = isolated_env(&config);
        for (file_value, expected) in [
            ("http", CodexTransport::Http),
            ("websocket", CodexTransport::WebSocket),
            ("auto", CodexTransport::Auto),
        ] {
            std::fs::write(
                config.path().join("config.json"),
                serde_json::json!({"codex": {"transport": file_value}}).to_string(),
            )
            .unwrap();
            assert_eq!(codex_transport(), expected);
            for env_value in ["", "invalid"] {
                let _transport = EnvGuard::set("DUOLANE_CODEX_TRANSPORT", env_value);
                assert_eq!(codex_transport(), expected);
            }
            for (env_value, expected) in [
                ("http", CodexTransport::Http),
                ("websocket", CodexTransport::WebSocket),
                ("auto", CodexTransport::Auto),
            ] {
                let _transport = EnvGuard::set("DUOLANE_CODEX_TRANSPORT", env_value);
                assert_eq!(codex_transport(), expected);
            }
        }
    }

    #[test]
    fn codex_request_compression_reads_file_and_env_precedence() {
        use CodexRequestCompression::{Gzip, Off};

        let _guard = ENV_LOCK.lock().unwrap();
        let config = tempfile::TempDir::new().unwrap();
        let _env = isolated_env(&config);
        assert_eq!(codex_request_compression(), Off);
        for (file, env, expected) in [
            ("gzip", "invalid", Gzip),
            ("gzip", "off", Off),
            ("off", "gzip", Gzip),
            ("invalid", "", Off),
        ] {
            std::fs::write(
                config.path().join("config.json"),
                serde_json::json!({"codex":{"requestCompression":file}}).to_string(),
            )
            .unwrap();
            let _compression = EnvGuard::set("DUOLANE_CODEX_REQUEST_COMPRESSION", env);
            assert_eq!(codex_request_compression(), expected);
            assert_eq!(codex_transport(), CodexTransport::Auto);
        }
    }

    #[test]
    fn codex_auto_ws_max_bytes_reads_valid_sources_and_lists_them() {
        let _guard = ENV_LOCK.lock().unwrap();
        let config = tempfile::TempDir::new().unwrap();
        let _env = isolated_env(&config);
        assert_eq!(codex_auto_ws_max_bytes(), 4 * 1024 * 1024);
        std::fs::write(
            config.path().join("config.json"),
            r#"{"codex":{"autoWebSocketMaxBytes":123}}"#,
        )
        .unwrap();
        {
            let _value = EnvGuard::set("DUOLANE_CODEX_AUTO_WS_MAX_BYTES", "invalid");
            assert_eq!(codex_auto_ws_max_bytes(), 123);
            assert!(
                !config_override_summary_lines(&load_config())
                    .iter()
                    .any(|s| s == "codex.autoWebSocketMaxBytes (env)")
            );
        }
        let _value = EnvGuard::set("DUOLANE_CODEX_AUTO_WS_MAX_BYTES", "0");
        assert_eq!(codex_auto_ws_max_bytes(), 0);
        let sources = config_override_summary_lines(&load_config());
        assert!(
            sources
                .iter()
                .any(|s| s == "codex.autoWebSocketMaxBytes (env)")
        );
        assert!(
            sources
                .iter()
                .any(|s| s == "codex.autoWebSocketMaxBytes: 123")
        );
        drop(_value);
        std::fs::write(
            config.path().join("config.json"),
            r#"{"codex":{"autoWebSocketMaxBytes":"invalid","requestCompression":"gzip"}}"#,
        )
        .unwrap();
        assert_eq!(codex_auto_ws_max_bytes(), 4 * 1024 * 1024);
        assert_eq!(codex_request_compression(), CodexRequestCompression::Gzip);
    }

    #[test]
    fn codex_request_compression_reports_config_sources() {
        let _guard = ENV_LOCK.lock().unwrap();
        let config = tempfile::TempDir::new().unwrap();
        let _env = isolated_env(&config);
        std::fs::write(
            config.path().join("config.json"),
            r#"{"codex":{"requestCompression":"gzip"}}"#,
        )
        .unwrap();
        {
            let _compression = EnvGuard::set("DUOLANE_CODEX_REQUEST_COMPRESSION", "gzpi");
            let sources = config_override_summary_lines(&load_config());
            assert!(
                !sources
                    .iter()
                    .any(|line| line == "codex.requestCompression (env)")
            );
        }
        let _compression = EnvGuard::set("DUOLANE_CODEX_REQUEST_COMPRESSION", "off");
        let sources = config_override_summary_lines(&load_config());
        assert!(
            sources
                .iter()
                .any(|line| line == "codex.requestCompression: gzip")
        );
        assert!(
            sources
                .iter()
                .any(|line| line == "codex.requestCompression (env)")
        );
    }

    #[test]
    fn codex_transport_invalid_or_empty_file_falls_back_to_auto() {
        let _guard = ENV_LOCK.lock().unwrap();
        let config = tempfile::TempDir::new().unwrap();
        let _env = isolated_env(&config);
        for value in ["", "invalid"] {
            std::fs::write(
                config.path().join("config.json"),
                serde_json::json!({"codex": {"transport": value}}).to_string(),
            )
            .unwrap();
            assert_eq!(codex_transport(), CodexTransport::Auto);
        }
    }

    #[test]
    fn codex_header_timeout_defaults_overrides_and_floors() {
        let _guard = ENV_LOCK.lock().unwrap();
        let config = tempfile::TempDir::new().unwrap();
        let _env = isolated_env(&config);

        assert_eq!(codex_header_timeout_ms(), CODEX_DEFAULT_HEADER_TIMEOUT_MS);
        std::fs::write(
            config.path().join("config.json"),
            r#"{"codex":{"headerTimeoutMs":600000}}"#,
        )
        .unwrap();
        assert_eq!(codex_header_timeout_ms(), 600_000);
        {
            let _timeout_env = EnvGuard::set("DUOLANE_CODEX_HEADER_TIMEOUT_MS", "120000");
            assert_eq!(codex_header_timeout_ms(), 120_000);
        }
        std::fs::write(
            config.path().join("config.json"),
            r#"{"codex":{"headerTimeoutMs":5}}"#,
        )
        .unwrap();
        assert_eq!(codex_header_timeout_ms(), CODEX_DEFAULT_HEADER_TIMEOUT_MS);
        let _timeout_env = EnvGuard::set("DUOLANE_CODEX_HEADER_TIMEOUT_MS", "0");
        assert_eq!(codex_header_timeout_ms(), CODEX_DEFAULT_HEADER_TIMEOUT_MS);
    }

    #[test]
    fn log_env_presence_enables_legacy_verbose_and_stderr() {
        let config = tempfile::TempDir::new().unwrap();
        let mut env = config_env(&config);
        env.insert("DUOLANE_LOG_VERBOSE".to_string(), "0".to_string());
        env.insert("DUOLANE_LOG_STDERR".to_string(), String::new());

        let loaded = load_config_for_env(&env);
        assert!(loaded.log_verbose);
        assert!(loaded.log_stderr);
    }

    #[test]
    fn log_config_values_apply_without_env() {
        let config = tempfile::TempDir::new().unwrap();
        std::fs::write(
            config.path().join("config.json"),
            r#"{"log":{"verbose":true,"stderr":true}}"#,
        )
        .unwrap();
        let env = config_env(&config);

        let loaded = load_config_for_env(&env);
        assert!(loaded.log_verbose);
        assert!(loaded.log_stderr);
    }

    #[test]
    fn codex_responses_api_defaults_to_disabled() {
        let _guard = ENV_LOCK.lock().unwrap();
        let config = tempfile::TempDir::new().unwrap();
        let _env = isolated_env(&config);

        assert!(!codex_responses_api());
    }

    #[test]
    fn codex_responses_api_reads_config_and_env_takes_precedence() {
        let _guard = ENV_LOCK.lock().unwrap();
        let config = tempfile::TempDir::new().unwrap();
        std::fs::write(
            config.path().join("config.json"),
            r#"{"codex":{"responsesApi":true}}"#,
        )
        .unwrap();
        let _env = isolated_env(&config);

        assert!(codex_responses_api());
        let _responses_env = EnvGuard::set("DUOLANE_CODEX_RESPONSES_API", "false");
        assert!(!codex_responses_api());
    }

    #[test]
    fn codex_full_lane_reads_config_and_env_takes_precedence() {
        let _guard = ENV_LOCK.lock().unwrap();
        let config = tempfile::TempDir::new().unwrap();
        let _env = isolated_env(&config);
        assert_eq!(codex_full_lane(), None);
        let path = config.path().join("config.json");
        std::fs::write(&path, r#"{"codex":{"fullLane":false}}"#).unwrap();
        assert_eq!(codex_full_lane(), Some(false));
        for value in ["on", "invalid", ""] {
            let _flag = EnvGuard::set("DUOLANE_CODEX_FULL_LANE", value);
            assert_eq!(codex_full_lane(), Some(value == "on"));
        }
        std::fs::write(&path, r#"{"codex":{"fullLane":true}}"#).unwrap();
        for value in ["off", "0", "invalid", ""] {
            let _flag = EnvGuard::set("DUOLANE_CODEX_FULL_LANE", value);
            assert_eq!(
                codex_full_lane(),
                Some(value == "invalid" || value.is_empty())
            );
        }
        std::fs::remove_file(path).unwrap();
        let _flag = EnvGuard::set("DUOLANE_CODEX_FULL_LANE", "invalid");
        assert_eq!(codex_full_lane(), None);
    }

    #[test]
    fn codex_full_lane_accepts_boolean_env_values() {
        let _guard = ENV_LOCK.lock().unwrap();
        let config = tempfile::TempDir::new().unwrap();
        let _env = isolated_env(&config);
        for value in ["1", "true", "TRUE", "yes", " On "] {
            let _flag = EnvGuard::set("DUOLANE_CODEX_FULL_LANE", value);
            assert_eq!(codex_full_lane(), Some(true), "{value}");
        }
        for value in ["0", "false", "no", " OFF "] {
            let _flag = EnvGuard::set("DUOLANE_CODEX_FULL_LANE", value);
            assert_eq!(codex_full_lane(), Some(false), "{value}");
        }
    }

    #[test]
    fn codex_responses_api_accepts_enabled_env_values() {
        let _guard = ENV_LOCK.lock().unwrap();
        let config = tempfile::TempDir::new().unwrap();
        let _env = isolated_env(&config);

        for value in ["1", "true", "TRUE", "yes"] {
            let _responses_env = EnvGuard::set("DUOLANE_CODEX_RESPONSES_API", value);
            assert!(codex_responses_api(), "{value}");
        }
    }

    #[test]
    fn codex_images_api_defaults_to_disabled_and_env_overrides_config() {
        let _guard = ENV_LOCK.lock().unwrap();
        let config = tempfile::TempDir::new().unwrap();
        std::fs::write(
            config.path().join("config.json"),
            r#"{"codex":{"imagesApi":true,"imagesBaseUrl":"https://chatgpt.com/backend-api/codex-custom"}}"#,
        )
        .unwrap();
        let _env = isolated_env(&config);

        assert!(codex_images_api());
        assert_eq!(
            codex_images_base_url(),
            "https://chatgpt.com/backend-api/codex-custom"
        );
        let _enabled_env = EnvGuard::set("DUOLANE_CODEX_IMAGES_API", "false");
        let _base_env = EnvGuard::set(
            "DUOLANE_CODEX_IMAGES_BASE_URL",
            "https://chatgpt.com/backend-api/codex",
        );
        assert!(!codex_images_api());
        assert_eq!(
            codex_images_base_url(),
            "https://chatgpt.com/backend-api/codex"
        );
    }

    #[test]
    fn codex_transcriptions_api_defaults_to_disabled_and_env_overrides_config() {
        let _guard = ENV_LOCK.lock().unwrap();
        let config = tempfile::TempDir::new().unwrap();
        std::fs::write(
            config.path().join("config.json"),
            r#"{"codex":{"transcriptionsApi":true}}"#,
        )
        .unwrap();
        let _env = isolated_env(&config);

        assert!(codex_transcriptions_api());
        let _enabled_env = EnvGuard::set("DUOLANE_CODEX_TRANSCRIPTIONS_API", "false");
        assert!(!codex_transcriptions_api());
    }

    #[test]
    fn codex_reasoning_summary_reads_config() {
        let _guard = ENV_LOCK.lock().unwrap();
        let config = tempfile::TempDir::new().unwrap();
        std::fs::write(
            config.path().join("config.json"),
            r#"{"codex":{"reasoningSummary":"off"}}"#,
        )
        .unwrap();
        let _env = isolated_env(&config);

        assert_eq!(codex_reasoning_summary().as_deref(), Some("off"));
    }

    #[test]
    fn codex_reasoning_summary_env_overrides_config_and_empty_falls_through() {
        let _guard = ENV_LOCK.lock().unwrap();
        let config = tempfile::TempDir::new().unwrap();
        std::fs::write(
            config.path().join("config.json"),
            r#"{"codex":{"reasoningSummary":"off"}}"#,
        )
        .unwrap();
        let _env = isolated_env(&config);
        {
            let _summary_env = EnvGuard::set("DUOLANE_CODEX_REASONING_SUMMARY", "auto");
            assert_eq!(codex_reasoning_summary().as_deref(), Some("auto"));
        }
        {
            let _summary_env = EnvGuard::set("DUOLANE_CODEX_REASONING_SUMMARY", "");
            assert_eq!(codex_reasoning_summary().as_deref(), Some("off"));
        }
    }

    #[test]
    fn auto_review_effort_precedence_and_sources() {
        let _guard = ENV_LOCK.lock().unwrap();
        let config = tempfile::TempDir::new().unwrap();
        let _env = isolated_env(&config);
        let path = config.path().join("config.json");
        assert_eq!(auto_review_effort(), None);
        std::fs::write(&path, r#"{"autoReviewEffort":"medium"}"#).unwrap();
        assert_eq!(auto_review_effort().as_deref(), Some("medium"));
        assert!(
            config_override_summary_lines(&load_config())
                .contains(&"autoReviewEffort (config)".to_string())
        );
        for value in ["none", "low", "medium", "high", "xhigh", "max"] {
            let _effort = EnvGuard::set("DUOLANE_AUTO_REVIEW_EFFORT", value);
            assert_eq!(auto_review_effort().as_deref(), Some(value));
            assert!(
                config_override_summary_lines(&load_config())
                    .contains(&"DUOLANE_AUTO_REVIEW_EFFORT (env)".to_string())
            );
        }
        let _effort = EnvGuard::set("DUOLANE_AUTO_REVIEW_EFFORT", "invalid");
        assert_eq!(auto_review_effort().as_deref(), Some("medium"));
        assert!(
            !config_override_summary_lines(&load_config())
                .contains(&"DUOLANE_AUTO_REVIEW_EFFORT (env)".to_string())
        );
        for value in [serde_json::json!("invalid"), serde_json::json!(42)] {
            std::fs::write(
                &path,
                serde_json::json!({"autoReviewEffort":value, "autoReviewModel":"gpt-6-luna"})
                    .to_string(),
            )
            .unwrap();
            assert_eq!(auto_review_effort(), None);
            assert_eq!(auto_review_model().as_deref(), Some("gpt-6-luna"));
            assert!(
                !config_override_summary_lines(&load_config())
                    .contains(&"autoReviewEffort (config)".to_string())
            );
        }
    }

    #[test]
    fn auto_review_model_reads_top_level_config_and_env_takes_precedence() {
        let _guard = ENV_LOCK.lock().unwrap();
        let config = tempfile::TempDir::new().unwrap();
        std::fs::write(
            config.path().join("config.json"),
            r#"{"autoReviewModel":"gpt-6-luna"}"#,
        )
        .unwrap();
        let _env = isolated_env(&config);

        assert_eq!(auto_review_model().as_deref(), Some("gpt-6-luna"));
        {
            let _model_env = EnvGuard::set("DUOLANE_AUTO_REVIEW_MODEL", "gpt-5.6-terra");
            assert_eq!(auto_review_model().as_deref(), Some("gpt-5.6-terra"));
        }
        {
            let _model_env = EnvGuard::set("DUOLANE_AUTO_REVIEW_MODEL", "");
            assert_eq!(auto_review_model().as_deref(), Some("gpt-6-luna"));
        }
    }

    #[test]
    fn previous_response_id_defaults_on() {
        let _guard = ENV_LOCK.lock().unwrap();
        let config = tempfile::TempDir::new().unwrap();
        let _env = isolated_env(&config);
        assert!(codex_previous_response_id());
    }

    #[test]
    fn previous_response_id_env_boolean_spellings_override_file() {
        let _guard = ENV_LOCK.lock().unwrap();
        let config = tempfile::TempDir::new().unwrap();
        let _env = isolated_env(&config);
        for (file_value, values, expected) in [
            (false, ["1", "true", "yes", "on"], true),
            (true, ["0", "false", "no", "off"], false),
        ] {
            std::fs::write(
                config.path().join("config.json"),
                serde_json::json!({"codex":{"previousResponseId":file_value}}).to_string(),
            )
            .unwrap();
            for value in values {
                let value = format!(" {} ", value.to_ascii_uppercase());
                let _flag = EnvGuard::set("DUOLANE_CODEX_PREVIOUS_RESPONSE_ID", &value);
                assert_eq!(codex_previous_response_id(), expected, "{value}");
            }
        }
    }

    #[test]
    fn previous_response_id_invalid_env_falls_through() {
        let _guard = ENV_LOCK.lock().unwrap();
        let config = tempfile::TempDir::new().unwrap();
        let _env = isolated_env(&config);
        let _flag = EnvGuard::set("DUOLANE_CODEX_PREVIOUS_RESPONSE_ID", "invalid");
        std::fs::write(
            config.path().join("config.json"),
            r#"{"codex":{"previousResponseId":false}}"#,
        )
        .unwrap();
        assert!(!codex_previous_response_id());
        std::fs::write(config.path().join("config.json"), r#"{"codex":{}}"#).unwrap();
        assert!(codex_previous_response_id());
    }

    #[test]
    fn codex_server_compaction_defaults_and_overrides() {
        let _guard = ENV_LOCK.lock().unwrap();
        let config = tempfile::TempDir::new().unwrap();
        let _env = isolated_env(&config);

        assert!(!codex_server_compaction());
        {
            let _enabled_env = EnvGuard::set("DUOLANE_CODEX_SERVER_COMPACTION", "on");
            assert!(codex_server_compaction());
        }
        std::fs::write(
            config.path().join("config.json"),
            r#"{"codex":{"serverCompaction":true}}"#,
        )
        .unwrap();
        assert!(codex_server_compaction());
        let _disabled_env = EnvGuard::set("DUOLANE_CODEX_SERVER_COMPACTION", "false");
        assert!(!codex_server_compaction());
    }

    #[test]
    fn access_program_config_precedence_and_invalid_values() {
        use CodexAccessProgram::{DaybreakBlue, ServerDefault, Standard};
        let _guard = ENV_LOCK.lock().unwrap();
        let config = tempfile::TempDir::new().unwrap();
        let _env = isolated_env(&config);
        let path = config.path().join("config.json");
        let lines = || {
            config_override_summary_lines(&load_config())
                .into_iter()
                .filter(|line| line.contains("accessProgram") || line.contains("ACCESS_PROGRAM"))
                .collect::<Vec<_>>()
        };
        assert_eq!(codex_access_program(), Standard);
        assert!(lines().is_empty());
        std::fs::write(&path, r#"{"authToken":"toy-token","codex":{"accessProgram":" Daybreak_Blue ","fullLane":true}}"#).unwrap();
        assert_eq!(codex_access_program(), DaybreakBlue);
        assert_eq!(lines(), ["codex.accessProgram: daybreak_blue"]);
        {
            let _value = EnvGuard::set("DUOLANE_CODEX_ACCESS_PROGRAM", " SERVER-DEFAULT ");
            assert_eq!(codex_access_program(), ServerDefault);
            assert_eq!(lines(), ["codex.accessProgram (env): server-default"]);
        }
        for invalid in ["", "bad-value"] {
            let _value = EnvGuard::set("DUOLANE_CODEX_ACCESS_PROGRAM", invalid);
            assert_eq!(codex_access_program(), DaybreakBlue);
            assert_eq!(lines(), ["codex.accessProgram: daybreak_blue"]);
        }
        for invalid in [
            serde_json::json!("bad-value"),
            serde_json::json!(42),
            serde_json::Value::Null,
        ] {
            std::fs::write(&path, serde_json::json!({"authToken":"toy-token","codex":{"accessProgram":invalid,"fullLane":true}}).to_string()).unwrap();
            assert_eq!(codex_access_program(), Standard);
            assert!(auth_token().as_deref() == Some("toy-token"));
            assert_eq!(codex_full_lane(), Some(true));
            assert!(lines().is_empty());
        }
    }

    #[test]
    fn base_instructions_default_and_overrides() {
        let _guard = ENV_LOCK.lock().unwrap();
        let config = tempfile::TempDir::new().unwrap();
        let _env = isolated_env(&config);
        assert!(codex_base_instructions());
        std::fs::write(
            config.path().join("config.json"),
            r#"{"codex":{"baseInstructions":false}}"#,
        )
        .unwrap();
        assert!(!codex_base_instructions());
        {
            let _value = EnvGuard::set("DUOLANE_CODEX_BASE_INSTRUCTIONS", "invalid");
            assert!(!codex_base_instructions());
        }
        {
            let _value = EnvGuard::set("DUOLANE_CODEX_BASE_INSTRUCTIONS", " On ");
            assert!(codex_base_instructions());
        }
    }
    #[test]
    fn base_instructions_duplicate_last_value_and_invalid_values_preserve_auth_token() {
        let _guard = ENV_LOCK.lock().unwrap();
        let config = tempfile::TempDir::new().unwrap();
        let _env = isolated_env(&config);
        for (setting, expected) in [
            (r#""baseInstructions":true,"baseInstructions":false"#, false),
            (r#""baseInstructions":false,"baseInstructions":true"#, true),
            (r#""baseInstructions":"off""#, true),
            (r#""baseInstructions":false"#, false),
        ] {
            std::fs::write(
                config.path().join("config.json"),
                format!(r#"{{"authToken":"toy-token","codex":{{{setting}}}}}"#),
            )
            .unwrap();
            assert!(auth_token().as_deref() == Some("toy-token"));
            assert_eq!(codex_base_instructions(), expected);
        }
    }

    #[test]
    fn base_instructions_valid_env_appears_in_summary() {
        let _guard = ENV_LOCK.lock().unwrap();
        let config = tempfile::TempDir::new().unwrap();
        let _env = isolated_env(&config);
        let _value = EnvGuard::set("DUOLANE_CODEX_BASE_INSTRUCTIONS", "on");
        assert!(
            config_override_summary_lines(&load_config())
                .contains(&"DUOLANE_CODEX_BASE_INSTRUCTIONS (env)".to_string())
        );
    }

    #[test]
    fn codex_pin_version_parsing_precedence_and_summary() {
        let _guard = ENV_LOCK.lock().unwrap();
        let config = tempfile::TempDir::new().unwrap();
        let _env = isolated_env(&config);
        let path = config.path().join("config.json");

        let pin_lines = || {
            config_override_summary_lines(&load_config())
                .into_iter()
                .filter(|line| line.starts_with("codex.pinVersion"))
                .collect::<Vec<_>>()
        };

        assert_eq!(codex_pin_version(), PinSet::default());
        assert!(pin_lines().is_empty());

        for (raw, expected) in [
            ("6", Some("6")),
            ("6.1", Some("6.1")),
            ("6.1.5", Some("6.1.5")),
            ("  6.1  ", Some("6.1")),
            ("06.01.00", Some("6.1.0")),
            ("00", Some("0")),
            ("", None),
            ("   ", None),
        ] {
            let parsed = PinVersion::parse(raw).unwrap();
            assert_eq!(parsed.map(|p| p.to_string()).as_deref(), expected);
        }
        for invalid in ["1.2.3.4", "6.1a", "v6.1", ".6", "6.", "6..1", "-6"] {
            assert!(PinVersion::parse(invalid).is_err());
        }

        for raw in [
            r#"{"codex":{"pinVersion":null}}"#,
            r#"{"codex":{"pinVersion":""}}"#,
            r#"{"codex":{"pinVersion":"   "}}"#,
        ] {
            std::fs::write(&path, raw).unwrap();
            assert_eq!(codex_pin_version(), PinSet::default());
            assert!(pin_lines().is_empty());
        }

        std::fs::write(
            &path,
            r#"{"authToken":"toy-token","codex":{"pinVersion":6.1}}"#,
        )
        .unwrap();
        assert!(auth_token().as_deref() == Some("toy-token"));
        assert!(check_config_file().is_ok());
        assert_eq!(codex_pin_version(), PinSet::default());
        assert!(pin_lines().is_empty());

        std::fs::write(&path, r#"{"codex":{"pinVersion":" 06.1 "}}"#).unwrap();
        assert_eq!(
            codex_pin_version()
                .for_family("sol")
                .map(ToString::to_string)
                .as_deref(),
            Some("6.1")
        );
        assert_eq!(pin_lines(), vec!["codex.pinVersion: 6.1"]);

        for blank in ["", "   "] {
            let _pin = EnvGuard::set("DUOLANE_CODEX_PIN_VERSION", blank);
            assert_eq!(codex_pin_version(), PinSet::default());
            assert_eq!(pin_lines(), vec!["codex.pinVersion (env)"]);
        }

        {
            let _pin = EnvGuard::set("DUOLANE_CODEX_PIN_VERSION", " 06.2 ");
            assert_eq!(
                codex_pin_version()
                    .for_family("sol")
                    .map(ToString::to_string)
                    .as_deref(),
                Some("6.2")
            );
            assert_eq!(pin_lines(), vec!["codex.pinVersion (env)"]);
        }

        {
            let _pin = EnvGuard::set("DUOLANE_CODEX_PIN_VERSION", "6.1.2.3");
            assert_eq!(
                codex_pin_version()
                    .for_family("sol")
                    .map(ToString::to_string)
                    .as_deref(),
                Some("6.1")
            );
            assert_eq!(pin_lines(), vec!["codex.pinVersion: 6.1"]);
        }

        std::fs::write(&path, r#"{"codex":{"pinVersion":"6.1a"}}"#).unwrap();
        assert_eq!(codex_pin_version(), PinSet::default());
        assert!(pin_lines().is_empty());
        let _pin = EnvGuard::set("DUOLANE_CODEX_PIN_VERSION", "letters");
        assert_eq!(codex_pin_version(), PinSet::default());
        assert!(pin_lines().is_empty());
    }

    #[test]
    fn codex_service_tiers_reads_object_or_null_and_rejects_wrong_types() {
        let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let config = tempfile::TempDir::new().unwrap();
        let _guards = isolated_env(&config);
        let path = config.path().join("config.json");

        std::fs::write(
            &path,
            r#"{"codex":{"serviceTiers":{"sol":"ultrafast","terra":"fast"}}}"#,
        )
        .unwrap();
        assert!(check_config_file().is_ok());
        assert_eq!(
            codex_service_tiers(),
            Some(BTreeMap::from([
                ("sol".to_string(), "ultrafast".to_string()),
                ("terra".to_string(), "fast".to_string()),
            ]))
        );

        std::fs::write(&path, r#"{"codex":{"serviceTiers":null}}"#).unwrap();
        assert!(check_config_file().is_ok());
        assert_eq!(codex_service_tiers(), None);

        for raw in [
            r#"{"codex":{"serviceTiers":"fast"}}"#,
            r#"{"codex":{"serviceTiers":{"sol":1}}}"#,
            r#"{"codex":{"serviceTiers":{"sol":null}}}"#,
        ] {
            std::fs::write(&path, raw).unwrap();
            assert!(check_config_file().is_err());
        }
    }
}
