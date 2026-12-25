#[cfg(any(test, not(any(target_os = "macos", target_os = "linux"))))]
use std::path::{Path, PathBuf};
use std::{
    collections::HashSet,
    fs,
    io::Read,
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime},
};

use serde::Deserialize;

const MAX_CACHE_BYTES: u64 = 8 * 1024 * 1024;
const MAX_MODELS: usize = 4096;
const CHECK_INTERVAL: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogModel {
    pub slug: String,
    pub ultrafast: Option<bool>,
    pub use_responses_lite: bool,
    pub supported_in_api: bool,
    pub listed: bool,
    pub priority: Option<i64>,
    pub display_name: Option<String>,
    pub available_cyber_access_programs: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CatalogEntry {
    model: CatalogModel,
    base_instructions: Option<Arc<str>>,
}

impl std::ops::Deref for CatalogEntry {
    type Target = CatalogModel;

    fn deref(&self) -> &Self::Target {
        &self.model
    }
}

#[derive(Deserialize)]
struct CacheFile {
    models: Vec<serde_json::Value>,
}

#[derive(Deserialize)]
struct CacheModel {
    slug: String,
    #[serde(default)]
    use_responses_lite: bool,
    supported_in_api: bool,
    visibility: Visibility,
    #[serde(default)]
    priority: Option<serde_json::Value>,
    #[serde(default)]
    display_name: Option<serde_json::Value>,
    #[serde(default)]
    model_messages: Option<serde_json::Value>,
    #[serde(default)]
    available_access_programs: Option<serde_json::Value>,
    #[serde(default)]
    service_tiers: Option<serde_json::Value>,
    #[serde(default)]
    additional_speed_tiers: Option<serde_json::Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Visibility {
    List,
    Hide,
    None,
}

#[derive(Default)]
struct CacheState {
    #[cfg(any(test, not(any(target_os = "macos", target_os = "linux"))))]
    path: Option<PathBuf>,
    checked_at: Option<Instant>,
    key: Option<(SystemTime, u64)>,
    models: Snapshot,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Snapshot(Arc<[CatalogEntry]>);

impl std::ops::Deref for Snapshot {
    type Target = [CatalogEntry];

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

#[cfg(any(test, target_os = "macos", target_os = "linux"))]
#[derive(Default)]
pub(crate) struct Slot(Mutex<CacheState>);

#[cfg(any(test, target_os = "macos", target_os = "linux"))]
impl Slot {
    pub(crate) fn load(&self, open: impl FnOnce() -> Option<fs::File>, now: Instant) -> Snapshot {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .refresh(open, now)
    }
}

pub fn valid_slug(slug: &str) -> bool {
    !slug.is_empty()
        && slug.len() <= 128
        && slug.as_bytes()[0].is_ascii_alphanumeric()
        && slug
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.'))
        && !slug.ends_with("-fast")
        && !slug.ends_with("-ultrafast")
        && !super::model_allowlist::is_family_alias(slug)
        && !slug
            .strip_prefix("anthropic-")
            .is_some_and(|family| super::model_allowlist::FAMILY_ALIASES.contains(&family))
        && !crate::registry::is_anthropic_alias(slug)
}

fn parse_catalog(bytes: &[u8]) -> Option<Vec<CatalogEntry>> {
    if bytes.len() as u64 > MAX_CACHE_BYTES {
        return None;
    }
    let file: CacheFile = serde_json::from_slice(bytes).ok()?;
    if file.models.len() > MAX_MODELS {
        return None;
    }
    let mut seen = HashSet::new();
    Some(
        file.models
            .into_iter()
            .filter_map(|value| serde_json::from_value::<CacheModel>(value).ok())
            .filter(|model| valid_slug(&model.slug) && seen.insert(model.slug.clone()))
            .map(|model| CatalogEntry {
                base_instructions: model
                    .model_messages
                    .as_ref()
                    .and_then(|value| value.get("instructions_template"))
                    .and_then(serde_json::Value::as_str)
                    .filter(|text| !text.is_empty() && text.len() <= 262144)
                    .map(Arc::<str>::from),
                model: CatalogModel {
                    available_cyber_access_programs: model
                        .available_access_programs
                        .as_ref()
                        .and_then(|value| value.get("cyber"))
                        .and_then(|value| {
                            serde_json::from_value::<Vec<String>>(value.clone()).ok()
                        }),
                    ultrafast: {
                        let service = model
                            .service_tiers
                            .as_ref()
                            .and_then(serde_json::Value::as_array);
                        let additional = model
                            .additional_speed_tiers
                            .as_ref()
                            .and_then(serde_json::Value::as_array);
                        (service.is_some() || additional.is_some()).then(|| {
                            service.is_some_and(|tiers| {
                                tiers.iter().any(|tier| {
                                    tier.get("id").and_then(serde_json::Value::as_str)
                                        == Some("ultrafast")
                                })
                            }) || additional.is_some_and(|tiers| {
                                tiers.iter().any(|tier| tier.as_str() == Some("ultrafast"))
                            })
                        })
                    },
                    listed: matches!(model.visibility, Visibility::List),
                    slug: model.slug,
                    use_responses_lite: model.use_responses_lite,
                    supported_in_api: model.supported_in_api,
                    priority: model.priority.as_ref().and_then(serde_json::Value::as_i64),
                    display_name: match model.display_name {
                        Some(serde_json::Value::String(name)) => Some(name),
                        _ => None,
                    },
                },
            })
            .collect(),
    )
}

impl CacheState {
    #[cfg(any(test, not(any(target_os = "macos", target_os = "linux"))))]
    fn load(&mut self, path: Option<&Path>, now: Instant) -> Snapshot {
        if self.path.as_deref() != path {
            *self = Self {
                path: path.map(Path::to_path_buf),
                ..Self::default()
            };
        }
        self.refresh(
            || {
                let path =
                    path.filter(|path| fs::metadata(path).is_ok_and(|meta| meta.is_file()))?;
                fs::File::open(path).ok()
            },
            now,
        )
    }

    fn refresh(&mut self, open: impl FnOnce() -> Option<fs::File>, now: Instant) -> Snapshot {
        if self
            .checked_at
            .is_some_and(|last| now.duration_since(last) < CHECK_INTERVAL)
        {
            return self.models.clone();
        }
        self.checked_at = Some(now);
        let file = open().and_then(|file| {
            let meta = file.metadata().ok()?;
            let key = (meta.modified().ok()?, meta.len());
            (meta.is_file() && meta.len() <= MAX_CACHE_BYTES).then_some((file, key))
        });
        let key = file.as_ref().map(|(_, key)| *key);
        if key.is_some() && key == self.key {
            return self.models.clone();
        }
        self.key = None;
        self.models = file
            .and_then(|(file, key)| {
                let mut bytes = Vec::new();
                file.take(MAX_CACHE_BYTES + 1)
                    .read_to_end(&mut bytes)
                    .ok()?;
                self.key = Some(key);
                parse_catalog(&bytes)
            })
            .map(|models| Snapshot(models.into()))
            .unwrap_or_default();
        self.models.clone()
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub(crate) fn single_catalog(now: Instant) -> Snapshot {
    static CACHE: std::sync::OnceLock<Mutex<CacheState>> = std::sync::OnceLock::new();
    let path = (!cfg!(test)).then(|| {
        crate::providers::codex::auth::token_store::codex_auth_file()
            .with_file_name("models_cache.json")
    });
    CACHE
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .load(path.as_deref(), now)
}

fn catalog_entries() -> Snapshot {
    crate::codex_accounts::catalog()
}

pub fn catalog_models() -> Vec<CatalogModel> {
    catalog_entries()
        .iter()
        .map(|entry| entry.model.clone())
        .collect()
}

pub fn base_instructions(slug: &str) -> Option<Arc<str>> {
    catalog_entries()
        .iter()
        .find(|entry| entry.slug == slug)
        .and_then(|entry| entry.base_instructions.clone())
}

pub fn catalog_model(slug: &str) -> Option<CatalogModel> {
    catalog_models()
        .into_iter()
        .find(|model| model.slug == slug)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn catalog_ultrafast_from_tier_fields() {
        let models = json!({"models": [
            {"slug":"gpt-a","supported_in_api":true,"visibility":"list","service_tiers":[{"id":"ultrafast"}]},
            {"slug":"gpt-b","supported_in_api":true,"visibility":"list","additional_speed_tiers":["ultrafast"]},
            {"slug":"gpt-c","supported_in_api":true,"visibility":"list","service_tiers":[7]},
            {"slug":"gpt-d","supported_in_api":true,"visibility":"list","service_tiers":"ultrafast"}
        ]});
        let parsed = parse_catalog(&serde_json::to_vec(&models).unwrap()).unwrap();
        assert_eq!(
            parsed
                .iter()
                .map(|entry| entry.ultrafast)
                .collect::<Vec<_>>(),
            [Some(true), Some(true), Some(false), None]
        );
    }

    #[test]
    fn access_program_catalog_capabilities() {
        let models = json!({"models": [
            {"slug":"gpt-a","supported_in_api":true,"visibility":"list","available_access_programs":{"cyber":["standard","daybreak_blue"]}},
            {"slug":"gpt-b","supported_in_api":true,"visibility":"list","available_access_programs":{"cyber":[]}},
            {"slug":"gpt-c","supported_in_api":true,"visibility":"list","available_access_programs":{"cyber":["daybreak_red"]}},
            {"slug":"gpt-d","supported_in_api":true,"visibility":"list"},
            {"slug":"gpt-e","supported_in_api":true,"visibility":"list","available_access_programs":{"cyber":null}},
            {"slug":"gpt-f","supported_in_api":true,"visibility":"list","available_access_programs":{"cyber":["standard",7]}},
            {"slug":"gpt-g","supported_in_api":true,"visibility":"list","available_access_programs":7}
        ]});
        let parsed = parse_catalog(&serde_json::to_vec(&models).unwrap()).unwrap();
        assert_eq!(parsed.len(), 7);
        assert_eq!(
            parsed[0].available_cyber_access_programs,
            Some(vec!["standard".into(), "daybreak_blue".into()])
        );
        assert_eq!(parsed[1].available_cyber_access_programs, Some(vec![]));
        assert_eq!(
            parsed[2].available_cyber_access_programs,
            Some(vec!["daybreak_red".into()])
        );
        assert!(
            parsed[3..]
                .iter()
                .all(|model| model.available_cyber_access_programs.is_none())
        );
    }

    #[test]
    fn cache_snapshots_share_template_storage() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("models_cache.json");
        std::fs::write(&path, serde_json::to_vec(&json!({"models":[{"slug":"gpt-test","supported_in_api":true,"visibility":"list","model_messages":{"instructions_template":"SYNTHETIC BASE"}}]})).unwrap()).unwrap();
        let mut cache = CacheState::default();
        let first = cache.load(Some(&path), Instant::now());
        let second = cache.load(Some(&path), Instant::now());
        assert!(std::ptr::eq(
            first[0].base_instructions.as_ref().unwrap().as_ptr(),
            second[0].base_instructions.as_ref().unwrap().as_ptr()
        ));
    }

    #[test]
    fn keeps_only_nonempty_bounded_string_templates() {
        let values = [
            json!("a".repeat(262144)),
            json!("a".repeat(262145)),
            json!(7),
            json!(""),
        ];
        let models: Vec<_> = values.into_iter().enumerate().map(|(i, value)| json!({"slug":format!("gpt-test-{i}"),"supported_in_api":true,"visibility":"list","model_messages":{"instructions_template":value}})).collect();
        let parsed =
            parse_catalog(&serde_json::to_vec(&json!({"models":models})).unwrap()).unwrap();
        assert_eq!(parsed.len(), 4);
        assert_eq!(
            parsed[0].base_instructions.as_ref().map(|text| text.len()),
            Some(262144)
        );
        assert!(
            parsed[1..]
                .iter()
                .all(|model| model.base_instructions.is_none())
        );
    }

    fn fixture(slug: &str) -> Vec<u8> {
        serde_json::to_vec(
            &json!({"fetched_at":"2020-01-01T00:00:00Z", "client_version":"old", "models":[
                {"slug":slug,"supported_in_api":true,"visibility":"list","use_responses_lite":true}
            ]}),
        )
        .unwrap()
    }

    #[test]
    fn parses_metadata_without_trusting_incomplete_entries() {
        let models = parse_catalog(br#"{"models":[
            {"slug":"gpt-future","supported_in_api":true,"visibility":"list","use_responses_lite":true,"priority":3,"display_name":"Future"},
            {"slug":"gpt-hidden","supported_in_api":true,"visibility":"hide","priority":"high","display_name":7},
            {"slug":"gpt-denied","supported_in_api":false,"visibility":"list"},
            {"slug":"gpt-incomplete"},
            {"slug":"gpt-bad","supported_in_api":"true","visibility":"list"},
            {"slug":"gpt-future","supported_in_api":false,"visibility":"hide"},
            {"slug":"gpt-unknown-visibility","supported_in_api":true,"visibility":"unknown"}
        ]}"#).unwrap();
        assert_eq!(models.len(), 3);
        assert!(models[0].use_responses_lite);
        assert_eq!(models[0].priority, Some(3));
        assert_eq!(models[0].display_name.as_deref(), Some("Future"));
        assert!(!models[1].listed);
        assert_eq!(
            (models[1].priority, models[1].display_name.as_deref()),
            (None, None)
        );
        assert!(!models[1].use_responses_lite);
        assert!(!models[2].supported_in_api);
    }

    #[test]
    fn rejects_reserved_or_unsafe_slugs() {
        for slug in [
            "",
            "../gpt-test",
            "gpt-test\n",
            "gpt-test[1m]",
            "gpt-test-fast",
            "gpt-test-ultrafast",
            "opus",
            "claude-sonnet-5",
            "-test",
        ] {
            assert!(!valid_slug(slug), "{slug:?}");
        }
        assert!(!valid_slug(&"a".repeat(129)));
        for alias in [
            "terra",
            "sol",
            "astra",
            "claude-terra",
            "claude-sol",
            "claude-astra",
            "claude-luna",
            "anthropic-terra",
            "anthropic-sol",
            "anthropic-astra",
            "anthropic-luna",
        ] {
            assert!(!valid_slug(alias));
        }
        assert!(valid_slug("gpt-7.2-codex"));
        assert!(valid_slug("anthropic-other"));
    }

    #[test]
    fn invalid_or_oversized_catalog_is_not_an_extension() {
        for bytes in [b"not json".as_slice(), b"[]", b"{}", b"{\"models\":null}"] {
            assert!(parse_catalog(bytes).is_none());
        }
        assert!(parse_catalog(&vec![b' '; MAX_CACHE_BYTES as usize + 1]).is_none());
        let many = serde_json::to_vec(&json!({"models":vec![json!({}); MAX_MODELS + 1]})).unwrap();
        assert!(parse_catalog(&many).is_none());
        assert_eq!(parse_catalog(b"{\"models\":[]}").unwrap(), vec![]);
    }

    #[test]
    fn a_home_slot_reads_its_file_at_most_once_per_second() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("models_cache.json");
        let slot = Slot::default();
        let reads = std::cell::Cell::new(0);
        let load = |now| {
            slot.load(
                || {
                    reads.set(reads.get() + 1);
                    fs::File::open(&path).ok()
                },
                now,
            )
        };
        let now = Instant::now();
        fs::write(&path, fixture("gpt-a")).unwrap();
        assert_eq!(load(now)[0].slug, "gpt-a");
        fs::write(&path, fixture("gpt-later")).unwrap();
        assert_eq!(load(now + CHECK_INTERVAL / 2)[0].slug, "gpt-a");
        assert_eq!(reads.get(), 1);
        assert_eq!(load(now + CHECK_INTERVAL)[0].slug, "gpt-later");
        assert_eq!(reads.get(), 2);
    }

    #[test]
    fn snapshots_refresh_and_never_cross_paths() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.json");
        let b = dir.path().join("b.json");
        fs::write(&a, fixture("gpt-a")).unwrap();
        fs::write(&b, fixture("gpt-b")).unwrap();
        let now = Instant::now();
        let later = now + CHECK_INTERVAL;
        let mut state = CacheState::default();
        assert_eq!(state.load(Some(&a), now)[0].slug, "gpt-a");
        assert_eq!(state.load(Some(&b), now)[0].slug, "gpt-b");
        fs::write(&b, b"broken").unwrap();
        assert_eq!(state.load(Some(&b), now)[0].slug, "gpt-b");
        assert!(state.load(Some(&b), later).is_empty());
        fs::write(&b, fixture("gpt-restored")).unwrap();
        assert_eq!(
            state.load(Some(&b), later + CHECK_INTERVAL)[0].slug,
            "gpt-restored"
        );
        fs::remove_file(&b).unwrap();
        assert!(state.load(Some(&b), later + CHECK_INTERVAL * 2).is_empty());
        assert!(state.load(None, later + CHECK_INTERVAL * 3).is_empty());
        assert!(
            state
                .load(Some(dir.path()), later + CHECK_INTERVAL * 4)
                .is_empty()
        );
    }
}
