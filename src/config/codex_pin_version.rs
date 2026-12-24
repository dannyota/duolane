use std::collections::HashMap;
use std::fmt;
use std::sync::{Mutex, PoisonError};

use once_cell::sync::Lazy;
use serde::de::{Deserialize, Deserializer, MapAccess, Visitor};

pub const CODEX_PIN_VERSION_ENV: &str = "DUOLANE_CODEX_PIN_VERSION";

const FAMILY_NAMES: [&str; 4] = ["terra", "sol", "astra", "luna"];

fn family_index(name: &str) -> Option<usize> {
    FAMILY_NAMES.iter().position(|candidate| *candidate == name)
}

fn family_index_ignore_case(name: &str) -> Option<usize> {
    FAMILY_NAMES
        .iter()
        .position(|candidate| candidate.eq_ignore_ascii_case(name))
}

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

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PinSet {
    default: Option<PinVersion>,
    families: [Option<Option<PinVersion>>; 4],
}

impl PinSet {
    pub fn all(pin: PinVersion) -> Self {
        Self {
            default: Some(pin),
            families: Default::default(),
        }
    }

    pub fn parse_env(raw: &str) -> Result<Self, InvalidPinVersion> {
        Ok(parse_env_list(raw)?.unwrap_or_default())
    }

    pub fn is_empty(&self) -> bool {
        FAMILY_NAMES
            .iter()
            .all(|name| self.for_family(name).is_none())
    }

    pub fn own_pin(&self, family: &str) -> Option<&PinVersion> {
        self.families[family_index(family)?].as_ref()?.as_ref()
    }

    pub fn for_family(&self, family: &str) -> Option<&PinVersion> {
        let idx = family_index(family)?;
        match &self.families[idx] {
            Some(entry) => entry.as_ref(),
            None => self.default.as_ref(),
        }
    }
}

impl fmt::Display for PinSet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut first = true;
        if let Some(pin) = &self.default {
            write!(f, "{pin}")?;
            first = false;
        }
        for (idx, name) in FAMILY_NAMES.iter().enumerate() {
            if let Some(entry) = &self.families[idx] {
                if !first {
                    f.write_str(", ")?;
                }
                match entry {
                    Some(pin) => write!(f, "{name}={pin}")?,
                    None => write!(f, "{name}=none")?,
                }
                first = false;
            }
        }
        Ok(())
    }
}

enum PinSourceState {
    Unset,
    Empty,
    Valid(PinSet),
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

fn parse_env_list(raw: &str) -> Result<Option<PinSet>, InvalidPinVersion> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let mut default: Option<PinVersion> = None;
    let mut families: [Option<Option<PinVersion>>; 4] = Default::default();
    for item in trimmed.split(',') {
        let item = item.trim();
        if item.is_empty() {
            return Err(InvalidPinVersion);
        }
        if let Some((raw_family, raw_pin)) = item.split_once('=') {
            let idx = family_index_ignore_case(raw_family.trim()).ok_or(InvalidPinVersion)?;
            if families[idx].is_some() {
                return Err(InvalidPinVersion);
            }
            let pin = PinVersion::parse(raw_pin)?;
            families[idx] = Some(pin);
        } else {
            if default.is_some() {
                return Err(InvalidPinVersion);
            }
            let pin = PinVersion::parse(item)?.ok_or(InvalidPinVersion)?;
            default = Some(pin);
        }
    }
    Ok(Some(PinSet { default, families }))
}

fn parse_env_state(env: &HashMap<String, String>) -> PinSourceState {
    let Some(raw) = env.get(CODEX_PIN_VERSION_ENV) else {
        return PinSourceState::Unset;
    };
    match parse_env_list(raw) {
        Ok(Some(pins)) => PinSourceState::Valid(pins),
        Ok(None) => PinSourceState::Empty,
        Err(InvalidPinVersion) => PinSourceState::Invalid(hash_bytes(raw.as_bytes())),
    }
}

struct FilePinObject(Vec<(String, serde_json::Value)>);

impl<'de> Deserialize<'de> for FilePinObject {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ObjectVisitor;

        impl<'de> Visitor<'de> for ObjectVisitor {
            type Value = FilePinObject;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a pin object")
            }

            fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Self::Value, M::Error> {
                let mut entries = Vec::new();
                while let Some(entry) = map.next_entry()? {
                    entries.push(entry);
                }
                Ok(FilePinObject(entries))
            }
        }

        deserializer.deserialize_map(ObjectVisitor)
    }
}

fn parse_file_object(raw: &str) -> Result<Option<PinSet>, InvalidPinVersion> {
    let FilePinObject(entries) = serde_json::from_str(raw).map_err(|_| InvalidPinVersion)?;
    let mut default: Option<PinVersion> = None;
    let mut default_seen = false;
    let mut families: [Option<Option<PinVersion>>; 4] = Default::default();
    for (key, entry) in entries {
        let parsed = match entry {
            serde_json::Value::Null => None,
            serde_json::Value::String(raw) => PinVersion::parse(&raw)?,
            _ => return Err(InvalidPinVersion),
        };
        if key == "*" {
            if default_seen {
                return Err(InvalidPinVersion);
            }
            default_seen = true;
            default = parsed;
        } else if let Some(idx) = family_index(&key) {
            if families[idx].is_some() {
                return Err(InvalidPinVersion);
            }
            families[idx] = Some(parsed);
        } else {
            return Err(InvalidPinVersion);
        }
    }
    let pins = PinSet { default, families };
    if pins.is_empty() {
        Ok(None)
    } else {
        Ok(Some(pins))
    }
}

fn parse_file_state(value: Option<&serde_json::value::RawValue>) -> PinSourceState {
    let Some(value) = value else {
        return PinSourceState::Unset;
    };
    let raw = value.get();
    let invalid = || PinSourceState::Invalid(hash_bytes(raw.as_bytes()));
    match serde_json::from_str::<serde_json::Value>(raw) {
        Ok(serde_json::Value::Null) => PinSourceState::Unset,
        Ok(serde_json::Value::String(raw)) => match PinVersion::parse(&raw) {
            Ok(Some(pin)) => PinSourceState::Valid(PinSet::all(pin)),
            Ok(None) => PinSourceState::Empty,
            Err(InvalidPinVersion) => invalid(),
        },
        Ok(serde_json::Value::Object(_)) => match parse_file_object(raw) {
            Ok(Some(pins)) => PinSourceState::Valid(pins),
            Ok(None) => PinSourceState::Empty,
            Err(InvalidPinVersion) => invalid(),
        },
        _ => invalid(),
    }
}

fn resolve_pin(env_state: PinSourceState, file_state: PinSourceState) -> PinSet {
    match env_state {
        PinSourceState::Valid(pins) => pins,
        PinSourceState::Empty => PinSet::default(),
        PinSourceState::Unset | PinSourceState::Invalid(_) => match file_state {
            PinSourceState::Valid(pins) => pins,
            PinSourceState::Unset | PinSourceState::Empty | PinSourceState::Invalid(_) => {
                PinSet::default()
            }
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

fn read_pin(log_invalid: bool) -> PinSet {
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
    let file_state = parse_file_state(file_value.as_deref());
    if log_invalid {
        record_invalid_state(PinConfigSource::Env, env_state.invalid_hash());
        record_invalid_state(PinConfigSource::File, file_state.invalid_hash());
    }
    resolve_pin(env_state, file_state)
}

pub fn codex_pin_version() -> PinSet {
    read_pin(false)
}

pub fn codex_pin_version_for_request() -> PinSet {
    read_pin(true)
}

pub(super) fn summary_line(
    env: &HashMap<String, String>,
    file_value: Option<&serde_json::value::RawValue>,
) -> Option<String> {
    match parse_env_state(env) {
        PinSourceState::Valid(_) | PinSourceState::Empty => {
            Some("codex.pinVersion (env)".to_string())
        }
        PinSourceState::Unset | PinSourceState::Invalid(_) => match parse_file_state(file_value) {
            PinSourceState::Valid(pins) => Some(format!("codex.pinVersion: {pins}")),
            PinSourceState::Unset | PinSourceState::Empty | PinSourceState::Invalid(_) => None,
        },
    }
}

#[cfg(test)]
#[path = "codex_pin_version_tests.rs"]
mod tests;
