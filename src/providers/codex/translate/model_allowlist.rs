use std::{
    borrow::Cow,
    collections::BTreeSet,
    sync::{Mutex, PoisonError},
};

use once_cell::sync::Lazy;

use crate::config::{self, PinSet, PinVersion, codex_auth::AuthSource};

use super::model_catalog::{CatalogModel, catalog_model, catalog_models, valid_slug};
use super::request::ServiceTier;

pub const ALLOWED_MODELS: &[&str] = &[
    "gpt-5.2",
    "gpt-5.3-codex",
    "gpt-5.3-codex-spark",
    "gpt-5.4",
    "gpt-5.4-mini",
    "gpt-5.5",
    "gpt-5.6-luna",
    "gpt-5.6-sol",
    "gpt-5.6-terra",
    "gpt-6-astra",
    "gpt-6-luna",
    "gpt-6-sol",
    "gpt-6.1-sol",
    "gpt-6.1-terra",
];

const FULL_LANE_MODELS: &[&str] = &[
    "gpt-5.6-sol",
    "gpt-5.6-terra",
    "gpt-6-astra",
    "gpt-6-sol",
    "gpt-6.1-sol",
    "gpt-6.1-terra",
    "gpt-6.2-sol",
    "gpt-6.2-astra",
];

const OPUS_TARGETS: &[&str] = &["gpt-6-sol", "gpt-6.1-sol", "gpt-6-astra", "gpt-5.6-sol"];
const SONNET_TARGETS: &[&str] = &["gpt-5.6-terra"];
const HAIKU_TARGETS: &[&str] = &["gpt-6-luna", "gpt-5.6-luna"];

pub const MODEL_ALIASES: &[(&str, &[&str])] = &[
    ("haiku", HAIKU_TARGETS),
    ("claude-haiku-4-5", HAIKU_TARGETS),
    ("claude-haiku-4-5-20251001", HAIKU_TARGETS),
    ("claude-haiku-5-5", HAIKU_TARGETS),
    ("sonnet", SONNET_TARGETS),
    ("claude-sonnet-4-6", SONNET_TARGETS),
    ("claude-sonnet-5", SONNET_TARGETS),
    ("claude-sonnet-5-5", SONNET_TARGETS),
    ("opus", OPUS_TARGETS),
    ("claude-opus-4-7", OPUS_TARGETS),
    ("claude-opus-4-8", OPUS_TARGETS),
    ("claude-opus-5", OPUS_TARGETS),
    ("claude-opus-5-5", OPUS_TARGETS),
    ("fable", OPUS_TARGETS),
    ("claude-fable-5", OPUS_TARGETS),
    ("claude-fable-5-1", OPUS_TARGETS),
];

pub const FAMILY_ALIASES: &[&str] = &["terra", "sol", "astra", "luna"];

pub fn is_family_alias(model: &str) -> bool {
    canonical_family(model).is_some()
}

pub(in crate::providers::codex) fn canonical_family(model: &str) -> Option<&'static str> {
    let stripped = model.strip_prefix("claude-").unwrap_or(model);
    FAMILY_ALIASES
        .iter()
        .copied()
        .find(|candidate| *candidate == stripped)
}

pub(in crate::providers::codex) fn version(id: &str, family: &str) -> Option<[String; 3]> {
    let suffix = format!("-{family}");
    let numbers = id.strip_prefix("gpt-")?.strip_suffix(&suffix)?;
    let parts: Vec<_> = numbers.split('.').collect();
    if parts.is_empty()
        || parts.len() > 3
        || parts
            .iter()
            .any(|p| p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()))
    {
        return None;
    }
    let mut result = [String::from("0"), String::from("0"), String::from("0")];
    for (i, part) in parts.iter().enumerate() {
        let n = part.trim_start_matches('0');
        result[i] = if n.is_empty() { "0" } else { n }.to_string();
    }
    Some(result)
}

pub(super) fn model_family(id: &str) -> Option<&'static str> {
    FAMILY_ALIASES
        .iter()
        .copied()
        .find(|family| version(id, family).is_some())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::providers::codex) struct PendingPinFallback {
    pub source: AuthSource,
    pub family: &'static str,
    pub pin: PinVersion,
    pub selected: String,
}

impl PendingPinFallback {
    pub(in crate::providers::codex) fn log(&self) {
        log_pin_fallback(self.source, self.family, &self.pin, &self.selected);
    }
}

static PIN_FALLBACK_LOG: Lazy<Mutex<[[Option<PinVersion>; 4]; 2]>> =
    Lazy::new(|| Mutex::new(Default::default()));

fn log_pin_fallback(source: AuthSource, family: &str, pin: &PinVersion, selected: &str) {
    let source_index = match source {
        AuthSource::ChatGpt => 0,
        AuthSource::ApiKey => 1,
    };
    let Some(family_index) = FAMILY_ALIASES
        .iter()
        .position(|candidate| *candidate == family)
    else {
        return;
    };
    let should_log = {
        let mut state = PIN_FALLBACK_LOG
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let slot = &mut state[source_index][family_index];
        if slot.as_ref() == Some(pin) {
            false
        } else {
            *slot = Some(pin.clone());
            true
        }
    };
    if should_log {
        let source_name = match source {
            AuthSource::ChatGpt => "chatgpt",
            AuthSource::ApiKey => "api-key",
        };
        crate::logging::create_logger("codex").info(
            "codex_pin_version_fallback",
            Some(serde_json::Map::from_iter([
                ("source".to_string(), serde_json::json!(source_name)),
                ("family".to_string(), serde_json::json!(family)),
                ("pin".to_string(), serde_json::json!(pin.to_string())),
                ("model".to_string(), serde_json::json!(selected)),
            ])),
        );
    }
}

pub fn resolve_alias(model: &str) -> Option<Cow<'static, str>> {
    if !is_family_alias(model) {
        return alias_target(model).map(Cow::Borrowed);
    }
    resolve_family(model).map(|resolved| Cow::Owned(resolved.model))
}

pub(in crate::providers::codex) fn resolve_family(model: &str) -> Option<ResolvedModel> {
    let pins = config::codex_pin_version();
    resolve_family_with_pin(model, &pins)
}

fn resolve_family_with_pin(model: &str, pins: &PinSet) -> Option<ResolvedModel> {
    let family = canonical_family(model)?;
    let pin = pins.for_family(family);
    let (mut resolved, used_fallback) = resolve_family_candidates(family, &catalog_models(), pins)?;
    if used_fallback && let Some(pin) = pin {
        resolved.pin_fallbacks.push(PendingPinFallback {
            source: AuthSource::ChatGpt,
            family,
            pin: pin.clone(),
            selected: resolved.model.clone(),
        });
    }
    Some(resolved)
}

#[cfg(test)]
pub(crate) fn resolve_family_in(model: &str, catalog: &[CatalogModel]) -> Option<ResolvedModel> {
    resolve_family_in_with_pin(model, catalog, &PinSet::default())
}

pub(crate) fn resolve_family_in_with_pin(
    model: &str,
    catalog: &[CatalogModel],
    pins: &PinSet,
) -> Option<ResolvedModel> {
    let family = model.strip_prefix("claude-").unwrap_or(model);
    resolve_family_candidates(family, catalog, pins).and_then(|(mut resolved, fallback)| {
        if fallback && let Some(pin) = pins.for_family(family) {
            resolved.pin_fallbacks.push(PendingPinFallback {
                source: AuthSource::ChatGpt,
                family: canonical_family(family)?,
                pin: pin.clone(),
                selected: resolved.model.clone(),
            });
        }
        Some(resolved)
    })
}

fn select_family_candidate(
    mut candidates: Vec<(String, [String; 3], bool)>,
) -> Option<ResolvedModel> {
    candidates.sort_by(|a, b| compare_family_versions((&a.0, &a.1), (&b.0, &b.1)));
    candidates.into_iter().next().map(|(model, _, lite)| {
        let family_catalog_lite = (!ALLOWED_MODELS.contains(&model.as_str())).then_some(lite);
        ResolvedModel {
            model,
            service_tier: None,
            family_catalog_lite,
            pins: PinSet::default(),
            pin_fallbacks: Vec::new(),
        }
    })
}

fn resolve_family_candidates(
    family: &str,
    catalog: &[CatalogModel],
    pins: &PinSet,
) -> Option<(ResolvedModel, bool)> {
    let pin = pins.for_family(family);
    let catalog_candidates: Vec<_> = catalog
        .iter()
        .filter(|entry| entry.listed && entry.supported_in_api)
        .filter_map(|entry| {
            version(&entry.slug, family).map(|v| (entry.slug.clone(), v, entry.use_responses_lite))
        })
        .collect();
    let builtin_candidates = || -> Vec<_> {
        ALLOWED_MODELS
            .iter()
            .filter_map(|id| version(id, family).map(|v| ((*id).to_string(), v, false)))
            .collect()
    };
    if let Some(pin) = pin {
        let matching_catalog: Vec<_> = catalog_candidates
            .iter()
            .filter(|(_, v, _)| pin.matches(v))
            .cloned()
            .collect();
        if !matching_catalog.is_empty() {
            return select_family_candidate(matching_catalog).map(|resolved| (resolved, false));
        }
        let matching_builtin: Vec<_> = builtin_candidates()
            .into_iter()
            .filter(|(_, v, _)| pin.matches(v))
            .collect();
        if !matching_builtin.is_empty() {
            return select_family_candidate(matching_builtin).map(|resolved| (resolved, false));
        }
        if let Some(pin) = pins.own_pin(family) {
            return Some((
                ResolvedModel {
                    model: format!("gpt-{pin}-{family}"),
                    service_tier: None,
                    family_catalog_lite: None,
                    pins: PinSet::default(),
                    pin_fallbacks: Vec::new(),
                },
                false,
            ));
        }
        let unpinned = if catalog_candidates.is_empty() {
            builtin_candidates()
        } else {
            catalog_candidates
        };
        return select_family_candidate(unpinned).map(|resolved| (resolved, true));
    }
    let unpinned = if catalog_candidates.is_empty() {
        builtin_candidates()
    } else {
        catalog_candidates
    };
    select_family_candidate(unpinned).map(|resolved| (resolved, false))
}

pub(crate) fn compare_family_versions(
    a: (&str, &[String; 3]),
    b: (&str, &[String; 3]),
) -> std::cmp::Ordering {
    for (x, y) in a.1.iter().zip(b.1) {
        let order = y.len().cmp(&x.len()).then_with(|| y.cmp(x));
        if !order.is_eq() {
            return order;
        }
    }
    a.0.cmp(b.0)
}

pub fn alias_target(model: &str) -> Option<&'static str> {
    alias_target_in(model, listed_catalog_models)
}

fn alias_target_in(model: &str, catalog: impl FnOnce() -> Vec<String>) -> Option<&'static str> {
    let targets = MODEL_ALIASES.iter().find(|(alias, _)| *alias == model)?.1;
    let catalog = catalog();
    Some(
        targets
            .iter()
            .copied()
            .find(|target| catalog.iter().any(|m| m == target))
            .unwrap_or(targets[0]),
    )
}

#[derive(Debug, Clone)]
pub struct ResolvedModel {
    pub model: String,
    pub service_tier: Option<ServiceTier>,
    family_catalog_lite: Option<bool>,
    pins: PinSet,
    pin_fallbacks: Vec<PendingPinFallback>,
}

impl ResolvedModel {
    pub(in crate::providers::codex) fn from_api(model: super::model_api::ApiResolvedModel) -> Self {
        Self {
            model: model.model,
            service_tier: model.service_tier,
            family_catalog_lite: Some(false),
            pins: PinSet::default(),
            pin_fallbacks: model.pin_fallback.into_iter().collect(),
        }
    }

    pub(in crate::providers::codex) fn with_request_pin(mut self, pins: PinSet) -> Self {
        self.pins = pins;
        self
    }

    pub(in crate::providers::codex) fn log_pin_fallbacks(&self) {
        for fallback in &self.pin_fallbacks {
            fallback.log();
        }
    }

    pub(in crate::providers::codex) fn take_pin_fallbacks(&mut self) -> Vec<PendingPinFallback> {
        std::mem::take(&mut self.pin_fallbacks)
    }

    pub(in crate::providers::codex) fn assert_allowed(&self) -> Result<(), ModelNotAllowedError> {
        if self.family_catalog_lite.is_some() {
            Ok(())
        } else {
            assert_allowed_model(&self.model)
        }
    }

    pub(in crate::providers::codex) fn uses_responses_lite(&self, full_lane: bool) -> bool {
        if full_lane && FULL_LANE_MODELS.contains(&self.model.as_str()) {
            return false;
        }
        self.family_catalog_lite
            .unwrap_or_else(|| uses_responses_lite_with_full_lane(&self.model, full_lane))
    }
}

fn is_unlisted_family_id(model: &str) -> bool {
    valid_slug(model) && model_family(model).is_some()
}

pub fn is_allowed_model_in(model: &str, catalog: &[CatalogModel]) -> bool {
    ALLOWED_MODELS.contains(&model)
        || catalog
            .iter()
            .find(|entry| entry.slug == model)
            .map_or_else(
                || is_unlisted_family_id(model),
                |entry| entry.supported_in_api,
            )
}

pub fn is_allowed_model(model: &str) -> bool {
    is_allowed_model_in(model, &catalog_models())
}

pub fn allowed_models() -> Vec<String> {
    let mut set: BTreeSet<String> = ALLOWED_MODELS.iter().map(|m| (*m).to_string()).collect();
    for entry in catalog_models() {
        if entry.supported_in_api && entry.listed {
            set.insert(entry.slug);
        }
    }
    set.into_iter().collect()
}

pub fn listed_catalog_models() -> Vec<String> {
    catalog_models()
        .into_iter()
        .filter(|entry| entry.listed && entry.supported_in_api)
        .map(|entry| entry.slug)
        .collect()
}

pub fn allowed_models_display() -> String {
    listed_models().join(", ")
}

pub fn listed_models() -> Vec<String> {
    let mut models: Vec<String> = allowed_models()
        .into_iter()
        .flat_map(|m| {
            let variants = tier_model_variants(&m);
            std::iter::once(m).chain(variants)
        })
        .collect();
    for family in FAMILY_ALIASES {
        models.push((*family).to_string());
        models.push(format!("claude-{family}"));
        models.push(format!("{family}-fast"));
        models.push(format!("claude-{family}-fast"));
    }
    models.sort_unstable();
    models
}

pub const ULTRAFAST_MODELS: &[&str] = &["gpt-6-astra", "gpt-6.1-sol"];

const FAST_SUFFIX: &str = "-fast";
const ULTRAFAST_SUFFIX: &str = "-ultrafast";

pub fn split_tier_suffix(model: &str) -> Option<(&str, ServiceTier)> {
    let catalog = catalog_models();
    split_tier_suffix_with(model, |id| is_allowed_model_in(id, &catalog), &catalog)
}

pub(crate) fn split_tier_suffix_with<'a>(
    model: &'a str,
    is_allowed: impl FnOnce(&str) -> bool,
    catalog: &[CatalogModel],
) -> Option<(&'a str, ServiceTier)> {
    if let Some(base) = model.strip_suffix(ULTRAFAST_SUFFIX) {
        return (is_family_alias(base)
            || (is_allowed(base) && supports_ultrafast_in(base, catalog)))
        .then_some((base, ServiceTier::Ultrafast));
    }
    let base = model.strip_suffix(FAST_SUFFIX)?;
    (is_family_alias(base) || is_allowed(base)).then_some((base, ServiceTier::Priority))
}

pub fn supports_ultrafast_in(model: &str, catalog: &[CatalogModel]) -> bool {
    catalog
        .iter()
        .find(|entry| entry.slug == model)
        .and_then(|entry| entry.ultrafast)
        .unwrap_or_else(|| ULTRAFAST_MODELS.contains(&model))
}

pub fn tier_model_variants(model: &str) -> Vec<String> {
    tier_model_variants_in(model, &catalog_models())
}

fn tier_model_variants_in(model: &str, catalog: &[CatalogModel]) -> Vec<String> {
    let mut variants = vec![format!("{model}{FAST_SUFFIX}")];
    if supports_ultrafast_in(model, catalog) {
        variants.push(format!("{model}{ULTRAFAST_SUFFIX}"));
    }
    variants
}

pub fn service_tier_for_model(model: &str, tier: ServiceTier) -> ServiceTier {
    service_tier_for_model_in(model, tier, &catalog_models())
}

fn service_tier_for_model_in(
    model: &str,
    tier: ServiceTier,
    catalog: &[CatalogModel],
) -> ServiceTier {
    match tier {
        ServiceTier::Ultrafast if !supports_ultrafast_in(model, catalog) => ServiceTier::Priority,
        tier => tier,
    }
}

pub(in crate::providers::codex) fn resolve_tier_model_alias(model: &str) -> ResolvedModel {
    match split_tier_suffix(model) {
        Some((base, tier)) => ResolvedModel {
            model: base.to_string(),
            service_tier: Some(tier),
            family_catalog_lite: None,
            pins: PinSet::default(),
            pin_fallbacks: Vec::new(),
        },
        None => ResolvedModel {
            model: model.to_string(),
            service_tier: None,
            family_catalog_lite: None,
            pins: PinSet::default(),
            pin_fallbacks: Vec::new(),
        },
    }
}

pub fn resolve_model_request(model: &str) -> ResolvedModel {
    resolve_model_request_with_config_override(model, true)
}

pub fn resolve_model_request_with_config_override(
    model: &str,
    apply_config_override: bool,
) -> ResolvedModel {
    let override_model = apply_config_override.then(config::codex_model).flatten();
    let pins = config::codex_pin_version();
    resolve_with_model_override_and_pin(model, override_model.as_deref(), &pins)
}

pub(in crate::providers::codex) fn resolve_model_request_for_request(
    model: &str,
    override_model: Option<&str>,
    pins: &PinSet,
) -> ResolvedModel {
    resolve_with_model_override_and_pin(model, override_model, pins)
}

pub(in crate::providers::codex) fn resolve_model_request_for_codex_request(
    model: &str,
    apply_config_override: bool,
) -> ResolvedModel {
    let override_model = apply_config_override.then(config::codex_model).flatten();
    let pins = config::codex_pin_version_for_request();
    resolve_with_model_override_and_pin(model, override_model.as_deref(), &pins)
}

pub fn family_alias_with_tier(model: &str) -> Option<(&str, Option<ServiceTier>)> {
    if is_family_alias(model) {
        Some((model, None))
    } else {
        split_tier_suffix(model)
            .filter(|(base, _)| is_family_alias(base))
            .map(|(base, tier)| (base, Some(tier)))
    }
}

fn resolve_family_with_tier_and_pin(model: &str, pins: &PinSet) -> Option<ResolvedModel> {
    let (base, tier) = family_alias_with_tier(model)?;
    let mut resolved = resolve_family_with_pin(base, pins)?;
    resolved.service_tier = tier;
    Some(resolved)
}

#[cfg(test)]
fn resolve_with_model_override(model: &str, override_model: Option<&str>) -> ResolvedModel {
    resolve_with_model_override_and_pin(model, override_model, &PinSet::default())
}

fn resolve_with_model_override_and_pin(
    model: &str,
    override_model: Option<&str>,
    pins: &PinSet,
) -> ResolvedModel {
    let mut resolved = match override_model {
        Some(val) if !val.is_empty() => {
            let requested_tier = family_alias_with_tier(model)
                .map(|(_, tier)| tier)
                .unwrap_or_else(|| {
                    resolve_tier_model_alias(alias_target(model).unwrap_or(model)).service_tier
                });
            let mut resolved = resolve_family_with_tier_and_pin(val, pins)
                .unwrap_or_else(|| resolve_tier_model_alias(val));
            resolved.service_tier = resolved.service_tier.or(requested_tier);
            resolved
        }
        _ => resolve_family_with_tier_and_pin(model, pins)
            .unwrap_or_else(|| resolve_tier_model_alias(alias_target(model).unwrap_or(model))),
    };
    resolved.pins = pins.clone();
    resolved
}

pub fn resolve_model(model: &str) -> String {
    resolve_model_request(model).model
}

#[derive(Debug, Clone)]
pub struct ModelNotAllowedError {
    pub model: String,
}

impl std::fmt::Display for ModelNotAllowedError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Model not allowed: {}", self.model)
    }
}

pub fn assert_allowed_model(model: &str) -> Result<(), ModelNotAllowedError> {
    if is_allowed_model(model) {
        Ok(())
    } else {
        Err(ModelNotAllowedError {
            model: model.to_string(),
        })
    }
}

pub fn uses_responses_lite(model: &str) -> bool {
    matches!(
        model,
        "gpt-5.6-luna"
            | "gpt-5.6-sol"
            | "gpt-5.6-terra"
            | "gpt-6-astra"
            | "gpt-6-luna"
            | "gpt-6-sol"
            | "gpt-6.1-sol"
            | "gpt-6.1-terra"
    ) || (!ALLOWED_MODELS.contains(&model)
        && catalog_model(model).map_or_else(
            || is_unlisted_family_id(model),
            |entry| entry.supported_in_api && entry.use_responses_lite,
        ))
}

pub fn uses_responses_lite_with_full_lane(model: &str, full_lane: bool) -> bool {
    if full_lane && FULL_LANE_MODELS.contains(&model) {
        return false;
    }
    uses_responses_lite(model)
}

pub fn full_lane_web_search_model(resolved: &ResolvedModel) -> Cow<'_, str> {
    full_lane_web_search_model_in(resolved, catalog_models, &resolved.pins).0
}

pub(in crate::providers::codex) fn apply_full_lane_web_search_model(resolved: &mut ResolvedModel) {
    let (model, fallback) = full_lane_web_search_model_in(resolved, catalog_models, &resolved.pins);
    let next = model.into_owned();
    if resolved.model != next {
        resolved.family_catalog_lite = None;
        resolved.model = next;
    }
    if let Some(fallback) = fallback {
        resolved.pin_fallbacks.push(fallback);
    }
}

fn full_lane_web_search_model_in<'a>(
    resolved: &'a ResolvedModel,
    catalog: impl FnOnce() -> Vec<CatalogModel>,
    pins: &PinSet,
) -> (Cow<'a, str>, Option<PendingPinFallback>) {
    let model = resolved.model.as_str();
    match model {
        "gpt-5.6-luna" => (Cow::Borrowed("gpt-5.6-sol"), None),
        "gpt-6-luna" => (Cow::Borrowed("gpt-6-sol"), None),
        _ if version(model, "luna").is_some() && resolved.uses_responses_lite(false) => {
            let sibling = format!("{}-sol", model.strip_suffix("-luna").unwrap_or(model));
            let catalog: Vec<_> = catalog()
                .into_iter()
                .filter(|entry| {
                    !entry.use_responses_lite
                        || ALLOWED_MODELS.contains(&entry.slug.as_str())
                        || FULL_LANE_MODELS.contains(&entry.slug.as_str())
                })
                .collect();
            if ALLOWED_MODELS.contains(&sibling.as_str())
                || FULL_LANE_MODELS.contains(&sibling.as_str())
                || catalog
                    .iter()
                    .any(|entry| entry.slug == sibling && entry.listed && entry.supported_in_api)
            {
                (Cow::Owned(sibling), None)
            } else {
                let sol_pin = pins.for_family("sol");
                resolve_family_candidates("sol", &catalog, pins)
                    .map(|(resolved, used_fallback)| {
                        let fallback =
                            used_fallback
                                .then(|| sol_pin.cloned())
                                .flatten()
                                .map(|pin| PendingPinFallback {
                                    source: AuthSource::ChatGpt,
                                    family: "sol",
                                    pin,
                                    selected: resolved.model.clone(),
                                });
                        (Cow::Owned(resolved.model), fallback)
                    })
                    .unwrap_or((Cow::Borrowed(model), None))
            }
        }
        _ => (Cow::Borrowed(model), None),
    }
}

pub fn is_valid_model_for_codex(model: &str) -> bool {
    if is_family_alias(model) || is_allowed_model(model) {
        return true;
    }
    if split_tier_suffix(model).is_some() {
        return true;
    }
    MODEL_ALIASES.iter().any(|(alias, _)| *alias == model)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ultrafast_suffix_follows_catalog() {
        let mut supported = catalog_entry("gpt-6.2-astra", false);
        supported.ultrafast = Some(true);
        let mut denied = catalog_entry("gpt-6-astra", false);
        denied.ultrafast = Some(false);
        let catalog = [supported, denied];
        assert_eq!(
            split_tier_suffix_with(
                "gpt-6.2-astra-ultrafast",
                |id| is_allowed_model_in(id, &catalog),
                &catalog
            ),
            Some(("gpt-6.2-astra", ServiceTier::Ultrafast))
        );
        assert_eq!(
            split_tier_suffix_with(
                "gpt-6-astra-ultrafast",
                |id| is_allowed_model_in(id, &catalog),
                &catalog
            ),
            None
        );
        assert_eq!(
            service_tier_for_model_in("gpt-6-astra", ServiceTier::Ultrafast, &catalog),
            ServiceTier::Priority
        );
        assert_eq!(
            service_tier_for_model_in("gpt-6.2-astra", ServiceTier::Ultrafast, &catalog),
            ServiceTier::Ultrafast
        );
        assert_eq!(
            tier_model_variants_in("gpt-6.2-astra", &catalog),
            ["gpt-6.2-astra-fast", "gpt-6.2-astra-ultrafast"]
        );
        assert_eq!(
            tier_model_variants_in("gpt-6-astra", &catalog),
            ["gpt-6-astra-fast"]
        );
        assert!(supports_ultrafast_in("gpt-6-astra", &[]));
        assert!(!supports_ultrafast_in("gpt-6.2-astra", &[]));
    }

    #[test]
    fn unlisted_family_id_rejects_ultrafast_suffix() {
        let allowed = |id: &str| is_allowed_model_in(id, &[]);
        assert_eq!(
            split_tier_suffix_with("gpt-6.3-astra-fast", allowed, &[]),
            Some(("gpt-6.3-astra", ServiceTier::Priority))
        );
        assert_eq!(
            split_tier_suffix_with("gpt-6.3-astra-ultrafast", allowed, &[]),
            None
        );
        assert_eq!(
            split_tier_suffix_with("astra-ultrafast", allowed, &[]),
            Some(("astra", ServiceTier::Ultrafast))
        );
    }

    #[test]
    fn unlisted_family_id_is_allowed() {
        for id in ["gpt-6.3-astra", "gpt-7-luna"] {
            assert!(is_allowed_model_in(id, &[]));
        }
        for id in [
            "gpt-6.1.2.3-luna",
            "gpt-6.3-astro",
            "gpt-.3-sol",
            &format!("gpt-{}-sol", "1".repeat(129)),
        ] {
            assert!(!is_allowed_model_in(id, &[]));
        }
    }

    #[test]
    fn catalog_entry_not_in_api_excludes_unlisted_id() {
        let entry = CatalogModel {
            slug: "gpt-6.3-astra".to_string(),
            use_responses_lite: false,
            supported_in_api: false,
            listed: true,
            priority: None,
            display_name: None,
            ultrafast: None,
            available_cyber_access_programs: None,
        };
        assert!(!is_allowed_model_in(
            &entry.slug,
            std::slice::from_ref(&entry)
        ));
        let builtin = CatalogModel {
            slug: "gpt-6.1-terra".to_string(),
            ..entry
        };
        assert!(is_allowed_model_in(
            &builtin.slug,
            std::slice::from_ref(&builtin)
        ));
    }

    #[test]
    fn unlisted_family_id_uses_lite_unless_full_lane_known() {
        assert!(uses_responses_lite_with_full_lane("gpt-6.3-astra", false));
        assert!(uses_responses_lite_with_full_lane("gpt-6.3-astra", true));
        assert!(uses_responses_lite_with_full_lane("gpt-6.2-astra", false));
        assert!(!uses_responses_lite_with_full_lane("gpt-6.2-astra", true));
    }

    #[test]
    fn selected_family_model_remains_valid_after_catalog_removal() {
        let id = "gpt-99.1-sol";
        assert!(is_allowed_model(id));
        for lite in [true, false] {
            let resolved = resolve_family_in(
                "claude-sol",
                &[CatalogModel {
                    ultrafast: None,
                    available_cyber_access_programs: None,
                    slug: id.to_string(),
                    use_responses_lite: lite,
                    supported_in_api: true,
                    listed: true,
                    priority: None,
                    display_name: None,
                }],
            )
            .unwrap();
            assert_eq!(resolved.model, id);
            assert!(resolved.assert_allowed().is_ok());
            assert_eq!(resolved.uses_responses_lite(true), lite);
        }
    }

    #[test]
    fn unlisted_luna_search_moves_to_known_full_lane_sol() {
        let resolved = resolve_model_request_for_request("gpt-6.2-luna", None, &PinSet::default());
        assert_eq!(
            full_lane_web_search_model_in(&resolved, Vec::new, &PinSet::default()).0,
            "gpt-6.2-sol"
        );
    }

    #[test]
    fn unlisted_luna_search_never_invents_sol() {
        let resolved = resolve_model_request_for_request("gpt-6.9-luna", None, &PinSet::default());
        assert_eq!(
            full_lane_web_search_model_in(&resolved, Vec::new, &PinSet::default()).0,
            "gpt-6.1-sol"
        );
        assert_eq!(
            full_lane_web_search_model_in(&resolved, Vec::new, &pins("sol=6.3")).0,
            "gpt-6.3-sol"
        );
    }

    #[test]
    fn lite_luna_maps_to_sol_after_catalog_removal() {
        let resolved = resolve_family_in(
            "luna",
            &[CatalogModel {
                ultrafast: None,
                available_cyber_access_programs: None,
                slug: "gpt-99-luna".to_string(),
                use_responses_lite: true,
                supported_in_api: true,
                listed: true,
                priority: None,
                display_name: None,
            }],
        )
        .unwrap();
        assert_eq!(
            full_lane_web_search_model_in(&resolved, Vec::new, &PinSet::default()).0,
            "gpt-6.1-sol"
        );
    }

    #[test]
    fn web_search_uses_known_full_lane_sibling_marked_lite() {
        let catalog: Vec<_> = ["gpt-6.2-luna", "gpt-6.2-sol"]
            .into_iter()
            .map(|slug| CatalogModel {
                ultrafast: None,
                available_cyber_access_programs: None,
                slug: slug.to_string(),
                use_responses_lite: true,
                supported_in_api: true,
                listed: true,
                priority: None,
                display_name: None,
            })
            .collect();
        let resolved = resolve_family_in("luna", &catalog).unwrap();
        assert_eq!(
            full_lane_web_search_model_in(&resolved, || catalog, &PinSet::default()).0,
            "gpt-6.2-sol"
        );
    }

    #[test]
    fn full_lane_overrides_catalog_for_known_family_models() {
        for (family, id) in [("sol", "gpt-6.2-sol"), ("astra", "gpt-6.2-astra")] {
            let catalog = [CatalogModel {
                ultrafast: None,
                available_cyber_access_programs: None,
                slug: id.to_string(),
                use_responses_lite: true,
                supported_in_api: true,
                listed: true,
                priority: None,
                display_name: None,
            }];
            let resolved = resolve_family_in(family, &catalog).unwrap();
            assert_eq!(resolved.model, id);
            assert!(resolved.uses_responses_lite(false));
            assert!(!resolved.uses_responses_lite(true));
        }
    }

    #[test]
    fn haiku_resolves_to_luna() {
        let r = resolve_model_request("haiku");
        assert_eq!(r.model, "gpt-6-luna");
    }

    #[test]
    fn full_lane_covers_all_lite_models_except_luna() {
        for model in [
            "gpt-5.6-sol",
            "gpt-5.6-terra",
            "gpt-6-astra",
            "gpt-6-sol",
            "gpt-6.1-sol",
            "gpt-6.1-terra",
        ] {
            assert!(uses_responses_lite_with_full_lane(model, false), "{model}");
            assert!(!uses_responses_lite_with_full_lane(model, true), "{model}");
        }
        for model in ["gpt-6.2-sol", "gpt-6.2-astra"] {
            assert!(!uses_responses_lite_with_full_lane(model, true), "{model}");
        }
        for model in ["gpt-5.6-luna", "gpt-6-luna"] {
            assert!(uses_responses_lite_with_full_lane(model, false), "{model}");
            assert!(uses_responses_lite_with_full_lane(model, true), "{model}");
        }
        for model in ["gpt-5.2", "gpt-5.3-codex", "gpt-5.4", "gpt-5.5"] {
            assert!(!uses_responses_lite_with_full_lane(model, false), "{model}");
            assert!(!uses_responses_lite_with_full_lane(model, true), "{model}");
        }
    }

    #[test]
    fn web_search_upgrades_luna_to_full_lane_sibling() {
        for (model, expected) in [
            ("gpt-5.6-luna", "gpt-5.6-sol"),
            ("gpt-5.6-sol", "gpt-5.6-sol"),
            ("gpt-5.6-terra", "gpt-5.6-terra"),
            ("gpt-5.4", "gpt-5.4"),
            ("gpt-6-luna", "gpt-6-sol"),
            ("gpt-6-sol", "gpt-6-sol"),
        ] {
            let resolved = resolve_tier_model_alias(model);
            assert_eq!(full_lane_web_search_model(&resolved), expected);
        }
    }

    #[test]
    fn sonnet_resolves_to_terra() {
        let r = resolve_model_request("sonnet");
        assert_eq!(r.model, "gpt-5.6-terra");
    }

    #[test]
    fn sonnet_5_resolves_to_terra() {
        let r = resolve_model_request("claude-sonnet-5");
        assert_eq!(r.model, "gpt-5.6-terra");
    }

    #[test]
    fn opus_resolves_to_sol() {
        let r = resolve_model_request("opus");
        assert_eq!(r.model, "gpt-6-sol");
    }

    #[test]
    fn opus_aliases_resolve_to_sol() {
        for model in ["claude-opus-4-8", "claude-opus-5", "claude-opus-5-5"] {
            let r = resolve_model_request(model);
            assert_eq!(r.model, "gpt-6-sol");
        }
    }

    #[test]
    fn fable_5_resolves_to_sol() {
        for model in ["fable", "claude-fable-5"] {
            let r = resolve_model_request(model);
            assert_eq!(r.model, "gpt-6-sol");
        }
    }

    #[test]
    fn gpt_6_sol_fast_adds_priority() {
        for model in ["gpt-6-sol", "gpt-6.1-sol", "gpt-6.1-terra"] {
            let r = resolve_model_request(&format!("{model}-fast"));
            assert_eq!(r.model, model);
            assert_eq!(r.service_tier, Some(ServiceTier::Priority));
        }
    }

    #[test]
    fn gpt_6_models_use_responses_lite() {
        assert!(uses_responses_lite("gpt-6-sol"));
        assert!(uses_responses_lite("gpt-6-luna"));
        assert!(uses_responses_lite("gpt-6.1-sol"));
        assert!(uses_responses_lite("gpt-6.1-terra"));
    }

    #[test]
    fn alias_prefers_the_first_target_the_catalog_lists() {
        let catalog = ["gpt-6-astra".to_string(), "gpt-5.6-terra".to_string()];
        assert_eq!(
            alias_target_in("opus", || catalog.to_vec()),
            Some("gpt-6-astra")
        );
        assert_eq!(
            alias_target_in("claude-fable-5-1", || catalog.to_vec()),
            Some("gpt-6-astra")
        );
        assert_eq!(
            alias_target_in("haiku", || catalog.to_vec()),
            Some("gpt-6-luna")
        );
        assert_eq!(alias_target_in("opus", Vec::new), Some("gpt-6-sol"));
        assert_eq!(alias_target_in("gpt-6-astra", || catalog.to_vec()), None);
    }

    #[test]
    fn listed_models_pair_every_model_with_fast() {
        let listed = listed_models();
        for model in ALLOWED_MODELS {
            assert!(listed.iter().any(|m| m == model));
            assert!(listed.contains(&format!("{model}-fast")));
        }
    }

    #[test]
    fn family_tier_suffixes_preserve_requested_tier() {
        for (model, target, tier) in [
            ("sol-fast", "gpt-6.1-sol", ServiceTier::Priority),
            (
                "claude-astra-ultrafast",
                "gpt-6-astra",
                ServiceTier::Ultrafast,
            ),
            ("luna-ultrafast", "gpt-6-luna", ServiceTier::Ultrafast),
        ] {
            let resolved = resolve_with_model_override(model, None);
            assert_eq!(resolved.model, target);
            assert_eq!(resolved.service_tier, Some(tier));
        }
        for model in ["sol-fast-fast", "opus-fast", "anthropic-sol"] {
            assert!(!is_valid_model_for_codex(model));
        }
    }

    #[test]
    fn fast_suffix_adds_priority() {
        let r = resolve_model_request("gpt-5.6-sol-fast");
        assert_eq!(r.model, "gpt-5.6-sol");
        assert_eq!(r.service_tier, Some(ServiceTier::Priority));
    }

    #[test]
    fn ultrafast_suffix_adds_ultrafast_tier() {
        for model in ULTRAFAST_MODELS {
            let name = format!("{model}-ultrafast");
            assert!(is_valid_model_for_codex(&name), "{name}");
            let r = resolve_with_model_override(&name, None);
            assert_eq!(r.model, *model);
            assert_eq!(r.service_tier, Some(ServiceTier::Ultrafast));
            assert!(assert_allowed_model(&r.model).is_ok());
        }
    }

    #[test]
    fn ultrafast_suffix_is_rejected_for_models_without_the_tier() {
        for model in ALLOWED_MODELS {
            if ULTRAFAST_MODELS.contains(model) {
                continue;
            }
            let name = format!("{model}-ultrafast");
            assert!(!is_valid_model_for_codex(&name), "{name}");
            assert_eq!(split_tier_suffix(&name), None, "{name}");
            let r = resolve_with_model_override(&name, None);
            assert_eq!(r.service_tier, None, "{name}");
            assert!(assert_allowed_model(&r.model).is_err(), "{name}");
        }
    }

    #[test]
    fn ultrafast_models_are_registered() {
        for model in ULTRAFAST_MODELS {
            assert!(ALLOWED_MODELS.contains(model), "{model}");
        }
    }

    #[test]
    fn service_tier_narrows_to_what_the_model_offers() {
        for (model, tier, expected) in [
            (
                "gpt-6-astra",
                ServiceTier::Ultrafast,
                ServiceTier::Ultrafast,
            ),
            ("gpt-6-astra", ServiceTier::Priority, ServiceTier::Priority),
            ("gpt-6-astra", ServiceTier::Flex, ServiceTier::Flex),
            (
                "gpt-6.1-sol",
                ServiceTier::Ultrafast,
                ServiceTier::Ultrafast,
            ),
            ("gpt-6-sol", ServiceTier::Ultrafast, ServiceTier::Priority),
            ("gpt-6-luna", ServiceTier::Ultrafast, ServiceTier::Priority),
            ("gpt-6-sol", ServiceTier::Priority, ServiceTier::Priority),
            ("gpt-6-sol", ServiceTier::Flex, ServiceTier::Flex),
        ] {
            assert_eq!(
                service_tier_for_model(model, tier.clone()),
                expected,
                "{model} {tier:?}"
            );
        }
    }

    #[test]
    fn tier_suffix_is_stripped_once() {
        assert_eq!(
            split_tier_suffix("gpt-6-astra-fast"),
            Some(("gpt-6-astra", ServiceTier::Priority))
        );
        assert_eq!(split_tier_suffix("gpt-6-astra-fast-fast"), None);
        assert_eq!(split_tier_suffix("gpt-6-astra-ultrafast-fast"), None);
        assert_eq!(split_tier_suffix("gpt-6-astra"), None);
        assert_eq!(split_tier_suffix("-fast"), None);
    }

    #[test]
    fn tier_model_variants_lists_supported_suffixes() {
        assert_eq!(
            tier_model_variants("gpt-6-astra"),
            ["gpt-6-astra-fast", "gpt-6-astra-ultrafast"]
        );
        assert_eq!(tier_model_variants("gpt-6-sol"), ["gpt-6-sol-fast"]);
    }

    #[test]
    fn family_override_resolves_and_preserves_tier_precedence() {
        for (requested, configured, expected_model, expected_tier) in [
            (
                "gpt-6-astra-ultrafast",
                "claude-sol-fast",
                "gpt-6.1-sol",
                ServiceTier::Priority,
            ),
            (
                "gpt-6-astra-ultrafast",
                "luna",
                "gpt-6-luna",
                ServiceTier::Ultrafast,
            ),
            (
                "gpt-6-sol-fast",
                "astra-ultrafast",
                "gpt-6-astra",
                ServiceTier::Ultrafast,
            ),
        ] {
            let result = resolve_with_model_override(requested, Some(configured));
            assert_eq!(result.model, expected_model);
            assert_eq!(result.service_tier, Some(expected_tier));
        }
    }

    #[test]
    fn model_override_merges_tier_suffixes() {
        let cases: &[(&str, Option<&str>, &str, Option<ServiceTier>)] = &[
            ("gpt-6-sol", None, "gpt-6-sol", None),
            ("gpt-6-sol", Some(""), "gpt-6-sol", None),
            (
                "gpt-6-sol-fast",
                None,
                "gpt-6-sol",
                Some(ServiceTier::Priority),
            ),
            (
                "gpt-6-sol",
                Some("gpt-6-astra-fast"),
                "gpt-6-astra",
                Some(ServiceTier::Priority),
            ),
            (
                "gpt-6-sol-fast",
                Some("gpt-6-astra"),
                "gpt-6-astra",
                Some(ServiceTier::Priority),
            ),
            (
                "gpt-6-sol",
                Some("gpt-6-astra-ultrafast"),
                "gpt-6-astra",
                Some(ServiceTier::Ultrafast),
            ),
            (
                "gpt-6-sol-fast",
                Some("gpt-6-astra-ultrafast"),
                "gpt-6-astra",
                Some(ServiceTier::Ultrafast),
            ),
            (
                "gpt-6-astra-ultrafast",
                Some("gpt-6-astra-fast"),
                "gpt-6-astra",
                Some(ServiceTier::Priority),
            ),
            (
                "gpt-6-astra-ultrafast",
                Some("gpt-6-astra"),
                "gpt-6-astra",
                Some(ServiceTier::Ultrafast),
            ),
            (
                "gpt-6-astra-ultrafast",
                Some("gpt-6-sol"),
                "gpt-6-sol",
                Some(ServiceTier::Ultrafast),
            ),
            ("opus", Some("gpt-6-astra"), "gpt-6-astra", None),
        ];
        for (requested, override_model, model, tier) in cases {
            let r = resolve_with_model_override(requested, *override_model);
            assert_eq!(r.model, *model, "{requested} + {override_model:?}");
            assert_eq!(&r.service_tier, tier, "{requested} + {override_model:?}");
        }
    }

    #[test]
    fn allowed_models_accept_base() {
        assert!(assert_allowed_model("gpt-5.4").is_ok());
        assert!(assert_allowed_model("gpt-5.6-sol").is_ok());
        assert!(assert_allowed_model("gpt-5.6-terra").is_ok());
        assert!(assert_allowed_model("gpt-6-astra").is_ok());
        assert!(assert_allowed_model("gpt-5.6-luna").is_ok());
        assert!(assert_allowed_model("gpt-6.1-sol").is_ok());
        assert!(assert_allowed_model("gpt-6.1-terra").is_ok());
    }

    #[test]
    fn not_allowed_rejected() {
        assert!(assert_allowed_model("gpt-7").is_err());
        assert!(assert_allowed_model("gpt-7-fast").is_err());
    }

    #[test]
    fn allowed_models_listing_contains_baseline() {
        let listing = allowed_models();
        for baseline in ALLOWED_MODELS {
            assert!(listing.iter().any(|m| m == baseline), "{baseline} missing");
        }
        assert!(allowed_models_display().contains("gpt-6-astra"));
    }

    fn catalog_entry(slug: &str, lite: bool) -> CatalogModel {
        CatalogModel {
            ultrafast: None,
            available_cyber_access_programs: None,
            slug: slug.to_string(),
            use_responses_lite: lite,
            supported_in_api: true,
            listed: true,
            priority: None,
            display_name: None,
        }
    }

    fn pin(raw: &str) -> PinVersion {
        PinVersion::parse(raw).unwrap().unwrap()
    }

    fn pins(raw: &str) -> PinSet {
        PinSet::parse_env(raw).unwrap()
    }

    #[test]
    fn own_pin_miss_selects_exact_unlisted_id() {
        let catalog = [catalog_entry("gpt-6.2-astra", true)];
        let own = resolve_family_in_with_pin("astra", &catalog, &pins("astra=06.3")).unwrap();
        assert_eq!(own.model, "gpt-6.3-astra");
        assert!(own.pin_fallbacks.is_empty());
        assert_eq!(own.family_catalog_lite, None);
        let wildcard = resolve_family_in_with_pin("astra", &catalog, &pins("6.9")).unwrap();
        assert_eq!(wildcard.model, "gpt-6.2-astra");
        assert_eq!(wildcard.pin_fallbacks.len(), 1);
    }

    #[test]
    fn own_pin_exact_id_obeys_eligibility() {
        let long_pin = format!("astra={}", "1".repeat(130));
        let resolved = resolve_family_in_with_pin("astra", &[], &pins(&long_pin)).unwrap();
        assert!(resolved.assert_allowed().is_err());
        let mut denied = catalog_entry("gpt-6.3-astra", false);
        denied.supported_in_api = false;
        let resolved =
            resolve_family_in_with_pin("astra", &[denied.clone()], &pins("astra=6.3")).unwrap();
        assert!(!is_allowed_model_in(&resolved.model, &[denied]));
    }

    #[test]
    fn pin_selects_chatgpt_catalog_builtin_and_fallback_candidates() {
        let catalog = [
            catalog_entry("gpt-6-sol", true),
            catalog_entry("gpt-6.1-terra", true),
            catalog_entry("gpt-6.1.5-terra", false),
            catalog_entry("gpt-6.2-terra", false),
            catalog_entry("gpt-6.2-sol", false),
            catalog_entry("gpt-6.2-astra", true),
            catalog_entry("gpt-7-sol", false),
        ];

        assert_eq!(
            resolve_family_in_with_pin("terra", &catalog, &pins("6.1"))
                .unwrap()
                .model,
            "gpt-6.1.5-terra"
        );
        assert_eq!(
            resolve_family_in_with_pin("claude-terra", &catalog, &pins("6.1.0"))
                .unwrap()
                .model,
            "gpt-6.1-terra"
        );
        assert_eq!(
            resolve_family_in_with_pin("terra", &catalog, &pins("6.1.5"))
                .unwrap()
                .model,
            "gpt-6.1.5-terra"
        );
        assert_eq!(
            resolve_family_in_with_pin("sol", &catalog, &pins("6"))
                .unwrap()
                .model,
            "gpt-6.2-sol"
        );
        assert_eq!(
            resolve_family_in_with_pin("sol", &catalog, &pins("6.0"))
                .unwrap()
                .model,
            "gpt-6-sol"
        );
        let builtin_match = resolve_family_in_with_pin("sol", &catalog, &pins("6.1")).unwrap();
        assert_eq!(builtin_match.model, "gpt-6.1-sol");
        assert!(builtin_match.uses_responses_lite(false));
        assert!(!builtin_match.uses_responses_lite(true));
        assert_eq!(
            resolve_family_in_with_pin("astra", &catalog, &pins("6.1"))
                .unwrap()
                .model,
            "gpt-6.2-astra"
        );
        assert_eq!(
            resolve_family_in_with_pin("luna", &catalog, &pins("6.1"))
                .unwrap()
                .model,
            "gpt-6-luna"
        );
    }

    #[test]
    fn pin_set_selects_per_family_wildcard_and_unpinned_including_luna_search() {
        let catalog = [
            catalog_entry("gpt-6-astra", true),
            catalog_entry("gpt-6.2-astra", true),
            catalog_entry("gpt-6.1-terra", true),
            catalog_entry("gpt-6.2-terra", false),
            catalog_entry("gpt-6-luna", true),
            catalog_entry("gpt-6.1-luna", true),
            catalog_entry("gpt-6.2-luna", true),
        ];

        let mixed = pins("6.1, astra=6.0, luna=");
        assert_eq!(
            resolve_family_in_with_pin("astra", &catalog, &mixed)
                .unwrap()
                .model,
            "gpt-6-astra"
        );
        assert_eq!(
            resolve_family_in_with_pin("terra", &catalog, &mixed)
                .unwrap()
                .model,
            "gpt-6.1-terra"
        );
        assert_eq!(
            resolve_family_in_with_pin("luna", &catalog, &mixed)
                .unwrap()
                .model,
            "gpt-6.2-luna"
        );

        let astra_only = pins("astra=6.0");
        assert_eq!(
            resolve_family_in_with_pin("astra", &catalog, &astra_only)
                .unwrap()
                .model,
            "gpt-6-astra"
        );
        assert_eq!(
            resolve_family_in_with_pin("terra", &catalog, &astra_only)
                .unwrap()
                .model,
            "gpt-6.2-terra"
        );

        let luna_no_sibling = resolve_family_in_with_pin(
            "luna",
            &[catalog_entry("gpt-99-luna", true)],
            &PinSet::default(),
        )
        .unwrap();
        let search_catalog = vec![
            catalog_entry("gpt-6.2-sol", false),
            catalog_entry("gpt-6.1-sol", false),
            catalog_entry("gpt-6-sol", false),
        ];
        assert_eq!(
            full_lane_web_search_model_in(
                &luna_no_sibling,
                || search_catalog.clone(),
                &pins("luna=6.0, sol=6.1"),
            ),
            (Cow::Owned("gpt-6.1-sol".to_string()), None)
        );
        assert_eq!(
            full_lane_web_search_model_in(
                &luna_no_sibling,
                || search_catalog.clone(),
                &pins("6.1, luna=6.0"),
            ),
            (Cow::Owned("gpt-6.1-sol".to_string()), None)
        );
        assert_eq!(
            full_lane_web_search_model_in(
                &luna_no_sibling,
                || search_catalog.clone(),
                &pins("6.1, sol="),
            ),
            (Cow::Owned("gpt-6.2-sol".to_string()), None)
        );
        assert_eq!(
            full_lane_web_search_model_in(
                &luna_no_sibling,
                || search_catalog,
                &pins("luna=6.1, sol=6.5"),
            ),
            (Cow::Owned("gpt-6.5-sol".to_string()), None)
        );
    }

    #[test]
    fn pin_applies_to_tier_narrowing_overrides_and_luna_web_search() {
        let p60 = pins("6.0");
        let p61 = pins("6.1");
        let p65 = pins("6.5");
        let sol_ultrafast = resolve_with_model_override_and_pin("claude-sol-ultrafast", None, &p60);
        assert_eq!(sol_ultrafast.model, "gpt-6-sol");
        assert!(sol_ultrafast.pin_fallbacks.is_empty());
        assert_eq!(
            service_tier_for_model(&sol_ultrafast.model, sol_ultrafast.service_tier.unwrap()),
            ServiceTier::Priority
        );
        let sol_61_ultrafast = resolve_with_model_override_and_pin("sol-ultrafast", None, &p61);
        assert_eq!(sol_61_ultrafast.model, "gpt-6.1-sol");
        assert_eq!(
            service_tier_for_model(
                &sol_61_ultrafast.model,
                sol_61_ultrafast.service_tier.unwrap()
            ),
            ServiceTier::Ultrafast
        );

        let sol_fallback = resolve_with_model_override_and_pin("sol", None, &p65);
        assert_eq!(
            sol_fallback.pin_fallbacks,
            vec![PendingPinFallback {
                source: AuthSource::ChatGpt,
                family: "sol",
                pin: pin("6.5"),
                selected: sol_fallback.model.clone(),
            }]
        );

        let override_alias =
            resolve_with_model_override_and_pin("terra", Some("claude-sol-fast"), &p60);
        assert_eq!(override_alias.model, "gpt-6-sol");
        assert_eq!(override_alias.service_tier, Some(ServiceTier::Priority));

        let override_exact =
            resolve_with_model_override_and_pin("terra", Some("gpt-6.1-sol"), &p60);
        assert_eq!(override_exact.model, "gpt-6.1-sol");

        let claude_alias = resolve_with_model_override_and_pin("opus", None, &p61);
        assert_eq!(claude_alias.model, "gpt-6-sol");

        let luna_no_sibling = resolve_family_in_with_pin(
            "luna",
            &[catalog_entry("gpt-99-luna", true)],
            &PinSet::default(),
        )
        .unwrap();
        let search_catalog = vec![
            catalog_entry("gpt-6.2-sol", false),
            catalog_entry("gpt-6.1-sol", false),
        ];
        assert_eq!(
            full_lane_web_search_model_in(&luna_no_sibling, || search_catalog.clone(), &p61),
            (Cow::Owned("gpt-6.1-sol".to_string()), None)
        );
        assert_eq!(
            full_lane_web_search_model_in(&luna_no_sibling, || search_catalog.clone(), &p65),
            (
                Cow::Owned("gpt-6.2-sol".to_string()),
                Some(PendingPinFallback {
                    source: AuthSource::ChatGpt,
                    family: "sol",
                    pin: pin("6.5"),
                    selected: "gpt-6.2-sol".to_string(),
                })
            )
        );
        assert_eq!(
            full_lane_web_search_model_in(&luna_no_sibling, || search_catalog, &PinSet::default()),
            (Cow::Owned("gpt-6.2-sol".to_string()), None)
        );
        let sibling_catalog = vec![
            catalog_entry("gpt-6.2-luna", true),
            catalog_entry("gpt-6.2-sol", true),
            catalog_entry("gpt-6.1-sol", false),
        ];
        let luna_with_sibling =
            resolve_family_in_with_pin("luna", &sibling_catalog, &PinSet::default()).unwrap();
        assert_eq!(
            full_lane_web_search_model_in(&luna_with_sibling, || sibling_catalog, &p61),
            (Cow::Owned("gpt-6.2-sol".to_string()), None)
        );
    }
}
