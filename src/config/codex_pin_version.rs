use std::collections::HashMap;
use std::fmt;
use std::sync::{Mutex, PoisonError};

use once_cell::sync::Lazy;

pub const CODEX_PIN_VERSION_ENV: &str = "DUOLANE_CODEX_PIN_VERSION";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidPinVersion;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PinVersion {
    components: Vec<String>,
}

impl PinVersion {
    pub fn parse(raw: &str) -> Result<Option<Self>, InvalidPinVersion> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Ok(None);
        }
        let parts: Vec<&str> = trimmed.split('.').collect();
        if parts.is_empty()
            || parts.len() > 3
            || parts
                .iter()
                .any(|part| part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()))
        {
            return Err(InvalidPinVersion);
        }
        let components = parts
            .into_iter()
            .map(|part| {
                let normalized = part.trim_start_matches('0');
                if normalized.is_empty() {
                    "0".to_string()
                } else {
                    normalized.to_string()
                }
            })
            .collect();
        Ok(Some(Self { components }))
    }

    pub fn matches(&self, candidate: &[String; 3]) -> bool {
        candidate[..self.components.len()] == self.components[..]
    }
}

impl fmt::Display for PinVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.components.join("."))
    }
}

enum PinSourceState {
    Unset,
    Empty,
    Valid(PinVersion),
    Invalid([u8; 32]),
}

impl PinSourceState {
    fn invalid_hash(&self) -> Option<[u8; 32]> {
        match self {
            Self::Invalid(hash) => Some(*hash),
            Self::Unset | Self::Empty | Self::Valid(_) => None,
        }
    }
}

#[derive(Clone, Copy)]
enum PinConfigSource {
    Env,
    File,
}

#[derive(Default)]
struct InvalidPinLogState {
    env: Option<[u8; 32]>,
    file: Option<[u8; 32]>,
}

static INVALID_PIN_LOG: Lazy<Mutex<InvalidPinLogState>> =
    Lazy::new(|| Mutex::new(InvalidPinLogState::default()));

fn hash_bytes(bytes: &[u8]) -> [u8; 32] {
    let digest = ring::digest::digest(&ring::digest::SHA256, bytes);
    let mut out = [0u8; 32];
    out.copy_from_slice(digest.as_ref());
    out
}

fn parse_env_state(env: &HashMap<String, String>) -> PinSourceState {
    let Some(raw) = env.get(CODEX_PIN_VERSION_ENV) else {
        return PinSourceState::Unset;
    };
    match PinVersion::parse(raw) {
        Ok(Some(pin)) => PinSourceState::Valid(pin),
        Ok(None) => PinSourceState::Empty,
        Err(InvalidPinVersion) => PinSourceState::Invalid(hash_bytes(raw.as_bytes())),
    }
}

fn parse_file_state(value: Option<&serde_json::Value>) -> PinSourceState {
    let Some(value) = value else {
        return PinSourceState::Unset;
    };
    match value {
        serde_json::Value::Null => PinSourceState::Unset,
        serde_json::Value::String(raw) => match PinVersion::parse(raw) {
            Ok(Some(pin)) => PinSourceState::Valid(pin),
            Ok(None) => PinSourceState::Empty,
            Err(InvalidPinVersion) => {
                PinSourceState::Invalid(hash_bytes(&serde_json::to_vec(value).unwrap_or_default()))
            }
        },
        _ => PinSourceState::Invalid(hash_bytes(&serde_json::to_vec(value).unwrap_or_default())),
    }
}

fn resolve_pin(env_state: PinSourceState, file_state: PinSourceState) -> Option<PinVersion> {
    match env_state {
        PinSourceState::Valid(pin) => Some(pin),
        PinSourceState::Empty => None,
        PinSourceState::Unset | PinSourceState::Invalid(_) => match file_state {
            PinSourceState::Valid(pin) => Some(pin),
            PinSourceState::Unset | PinSourceState::Empty | PinSourceState::Invalid(_) => None,
        },
    }
}

fn record_invalid_state(source: PinConfigSource, hash: Option<[u8; 32]>) {
    let should_log = {
        let mut state = INVALID_PIN_LOG
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let slot = match source {
            PinConfigSource::Env => &mut state.env,
            PinConfigSource::File => &mut state.file,
        };
        match hash {
            None => {
                *slot = None;
                false
            }
            Some(digest) if *slot == Some(digest) => false,
            Some(digest) => {
                *slot = Some(digest);
                true
            }
        }
    };
    if should_log {
        let setting = match source {
            PinConfigSource::Env => CODEX_PIN_VERSION_ENV,
            PinConfigSource::File => "codex.pinVersion",
        };
        crate::logging::create_logger("codex").warn(
            "codex_pin_version_invalid",
            Some(serde_json::Map::from_iter([(
                "setting".to_string(),
                serde_json::json!(setting),
            )])),
        );
    }
}

fn read_pin(log_invalid: bool) -> Option<PinVersion> {
    let env = crate::paths::environment_snapshot();
    let env_state = parse_env_state(&env);
    let file_value = if log_invalid
        || matches!(
            env_state,
            PinSourceState::Unset | PinSourceState::Invalid(_)
        ) {
        super::read_file_config(&crate::paths::config_dir())
            .and_then(|file| file.codex)
            .and_then(|codex| codex.pin_version)
    } else {
        None
    };
    let file_state = parse_file_state(file_value.as_ref());
    if log_invalid {
        record_invalid_state(PinConfigSource::Env, env_state.invalid_hash());
        record_invalid_state(PinConfigSource::File, file_state.invalid_hash());
    }
    resolve_pin(env_state, file_state)
}

pub fn codex_pin_version() -> Option<PinVersion> {
    read_pin(false)
}

pub fn codex_pin_version_for_request() -> Option<PinVersion> {
    read_pin(true)
}

pub(super) fn summary_line(
    env: &HashMap<String, String>,
    file_value: Option<&serde_json::Value>,
) -> Option<String> {
    match parse_env_state(env) {
        PinSourceState::Valid(_) | PinSourceState::Empty => {
            Some("codex.pinVersion (env)".to_string())
        }
        PinSourceState::Unset | PinSourceState::Invalid(_) => match parse_file_state(file_value) {
            PinSourceState::Valid(pin) => Some(format!("codex.pinVersion: {pin}")),
            PinSourceState::Unset | PinSourceState::Empty | PinSourceState::Invalid(_) => None,
        },
    }
}
