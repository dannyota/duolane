use std::collections::BTreeSet;

use super::model_allowlist::{
    ALLOWED_MODELS, FAMILY_ALIASES, MODEL_ALIASES, PendingPinFallback, canonical_family,
    compare_family_versions, is_family_alias, version,
};
use super::model_catalog::valid_slug;
use super::request::ServiceTier;
use crate::config::{PinSet, codex_auth::AuthSource};

#[derive(Debug, Clone)]
pub struct ApiResolvedModel {
    pub model: String,
    pub service_tier: Option<ServiceTier>,
    pub(in crate::providers::codex) pin_fallback: Option<PendingPinFallback>,
}

impl ApiResolvedModel {
    pub fn uses_responses_lite(&self) -> bool {
        false
    }
}

fn valid_id(id: &str) -> bool {
    valid_slug(id)
        && (ALLOWED_MODELS.contains(&id)
            || FAMILY_ALIASES
                .iter()
                .any(|family| version(id, family).is_some()))
}

fn parse_tier(normalized: &str) -> Option<(&str, Option<ServiceTier>)> {
    let (base, service_tier) = if let Some(base) = normalized.strip_suffix("-ultrafast") {
        (base, Some(ServiceTier::Priority))
    } else if let Some(base) = normalized.strip_suffix("-fast") {
        (base, Some(ServiceTier::Priority))
    } else {
        (normalized, None)
    };
    if service_tier.is_some() && !valid_id(base) && !is_family_alias(base) {
        return None;
    }
    Some((base, service_tier))
}

pub fn resolve_api_model(requested: &str, catalog: Option<&[String]>) -> Option<ApiResolvedModel> {
    let pins = crate::config::codex_pin_version();
    resolve_api_model_with_pin(requested, catalog, &pins)
}

pub(crate) fn resolve_api_model_with_pin(
    requested: &str,
    catalog: Option<&[String]>,
    pins: &PinSet,
) -> Option<ApiResolvedModel> {
    let normalized = crate::registry::normalize_incoming_model(requested);
    let (base, service_tier) = parse_tier(&normalized)?;
    let fallback: Vec<String> = ALLOWED_MODELS.iter().map(|id| (*id).to_string()).collect();
    let candidates = catalog.unwrap_or(&fallback);
    let mut pin_fallback = None;
    let model = if let Some(family) = canonical_family(base) {
        let mut models: Vec<_> = candidates
            .iter()
            .filter(|id| valid_id(id))
            .filter_map(|id| version(id, family).map(|v| (id, v)))
            .collect();
        if let Some(pin) = pins.for_family(family) {
            let mut matching: Vec<_> = models
                .iter()
                .filter(|(_, v)| pin.matches(v))
                .cloned()
                .collect();
            if !matching.is_empty() {
                matching.sort_by(|a, b| compare_family_versions((a.0, &a.1), (b.0, &b.1)));
                matching[0].0.to_string()
            } else if let Some(pin) = pins.own_pin(family) {
                let id = format!("gpt-{pin}-{family}");
                if !valid_id(&id) || catalog.is_some_and(|ids| !ids.contains(&id)) {
                    return None;
                }
                id
            } else {
                models.sort_by(|a, b| compare_family_versions((a.0, &a.1), (b.0, &b.1)));
                let selected = models.first()?.0.to_string();
                pin_fallback = Some(PendingPinFallback {
                    source: AuthSource::ApiKey,
                    family,
                    pin: pin.clone(),
                    selected: selected.clone(),
                });
                selected
            }
        } else {
            models.sort_by(|a, b| compare_family_versions((a.0, &a.1), (b.0, &b.1)));
            models.first()?.0.to_string()
        }
    } else if let Some((_, targets)) = MODEL_ALIASES.iter().find(|(alias, _)| *alias == base) {
        targets
            .iter()
            .find(|target| candidates.iter().any(|id| id == **target))?
            .to_string()
    } else {
        if !valid_id(base) || catalog.is_some_and(|ids| !ids.iter().any(|id| id == base)) {
            return None;
        }
        base.to_string()
    };
    Some(ApiResolvedModel {
        model,
        service_tier,
        pin_fallback,
    })
}

pub fn resolve_api_model_with_override(
    requested: &str,
    catalog: Option<&[String]>,
    override_model: Option<&str>,
) -> Option<ApiResolvedModel> {
    let pins = crate::config::codex_pin_version();
    resolve_api_model_with_override_and_pin(requested, catalog, override_model, &pins)
}

pub(crate) fn resolve_api_model_with_override_and_pin(
    requested: &str,
    catalog: Option<&[String]>,
    override_model: Option<&str>,
    pins: &PinSet,
) -> Option<ApiResolvedModel> {
    let Some(override_model) = override_model.filter(|model| !model.is_empty()) else {
        return resolve_api_model_with_pin(requested, catalog, pins);
    };
    let mut resolved = resolve_api_model_with_pin(override_model, catalog, pins)?;
    let normalized = crate::registry::normalize_incoming_model(requested);
    let (_, requested_tier) = parse_tier(&normalized)?;
    resolved.service_tier = resolved.service_tier.or(requested_tier);
    Some(resolved)
}

pub fn source_model_union(
    order: &[AuthSource],
    chatgpt: Option<&[String]>,
    api: Option<Option<&[String]>>,
    pins: &PinSet,
) -> Vec<String> {
    let mut ids = BTreeSet::new();
    if order.contains(&AuthSource::ChatGpt)
        && let Some(chatgpt) = chatgpt
    {
        ids.extend(chatgpt.iter().cloned());
    }
    if order.contains(&AuthSource::ApiKey)
        && let Some(api) = api
    {
        let fallback: Vec<String> = ALLOWED_MODELS.iter().map(|id| (*id).to_string()).collect();
        let catalog = api.unwrap_or(&fallback);
        for id in catalog.iter().filter(|id| valid_id(id)) {
            ids.insert(id.clone());
            ids.insert(format!("{id}-fast"));
            ids.insert(format!("{id}-ultrafast"));
        }
        for family in FAMILY_ALIASES {
            if resolve_api_model_with_pin(family, api, pins).is_some() {
                ids.insert((*family).to_string());
                ids.insert(format!("claude-{family}"));
                ids.insert(format!("{family}-fast"));
                ids.insert(format!("claude-{family}-fast"));
            }
        }
    }
    ids.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::codex_auth::AuthSource;
    use crate::providers::codex::translate::request::ServiceTier;

    #[test]
    fn api_key_own_pin_miss_skips_source_without_id() {
        let pins = PinSet::parse_env("astra=6.3").unwrap();
        let missing = vec!["gpt-6.2-astra".to_string()];
        assert!(resolve_api_model_with_pin("astra", Some(&missing), &pins).is_none());
        let no_list = resolve_api_model_with_pin("astra", None, &pins).unwrap();
        assert_eq!(no_list.model, "gpt-6.3-astra");
        assert!(no_list.pin_fallback.is_none());
        let found = vec!["gpt-6.3-astra".to_string()];
        assert_eq!(
            resolve_api_model_with_pin("astra", Some(&found), &pins)
                .unwrap()
                .model,
            "gpt-6.3-astra"
        );
    }

    #[test]
    fn override_resolves_in_api_catalog_and_preserves_requested_tier() {
        let catalog = vec!["gpt-99-sol".to_string()];
        let model =
            resolve_api_model_with_override("gpt-98-sol-fast", Some(&catalog), Some("gpt-99-sol"))
                .unwrap();
        assert_eq!(model.model, "gpt-99-sol");
        assert_eq!(model.service_tier, Some(ServiceTier::Priority));
        assert!(
            resolve_api_model_with_override("gpt-99-sol", Some(&catalog), Some("gpt-98-sol"))
                .is_none()
        );
        assert!(resolve_api_model_with_override("gpt-98-sol", Some(&catalog), None).is_none());
        assert!(
            resolve_api_model_with_override(
                "claude-opus-5-fast",
                Some(&catalog),
                Some("gpt-99-sol")
            )
            .is_none()
        );
        assert!(
            resolve_api_model_with_override(
                "claude-opus-5-fast",
                Some(&catalog),
                Some("gpt-99-sol-fast")
            )
            .is_none()
        );
        assert!(
            resolve_api_model_with_override("claude-opus-5", Some(&catalog), Some("gpt-99-sol"))
                .is_some()
        );
    }

    #[test]
    fn aliases_resolve_against_each_source_and_numeric_versions() {
        let first = vec!["gpt-9-sol".into(), "gpt-10-sol".into()];
        let second = vec!["gpt-11-sol".into()];
        assert_eq!(
            resolve_api_model("sol[1m]", Some(&first)).unwrap().model,
            "gpt-10-sol"
        );
        assert_eq!(
            resolve_api_model("sol[1m]", Some(&second)).unwrap().model,
            "gpt-11-sol"
        );
        assert_eq!(
            resolve_api_model("opus", Some(&["gpt-6-astra".into()]))
                .unwrap()
                .model,
            "gpt-6-astra"
        );
    }

    #[test]
    fn known_catalog_is_authoritative_and_exact_remains_exact() {
        assert!(resolve_api_model("sol", Some(&[])).is_none());
        assert!(resolve_api_model("gpt-5.5", Some(&[])).is_none());
        assert_eq!(
            resolve_api_model("gpt-99-sol", None).unwrap().model,
            "gpt-99-sol"
        );
        assert!(resolve_api_model("gpt-99-sol", Some(&["gpt-100-sol".into()])).is_none());
        assert!(resolve_api_model("sol", None).is_some());
        assert!(resolve_api_model("unrelated", None).is_none());
    }

    #[test]
    fn api_tier_is_priority_and_never_lite() {
        let resolved = resolve_api_model("gpt-6-astra-ultrafast", None).unwrap();
        assert_eq!(resolved.service_tier, Some(ServiceTier::Priority));
        assert!(!resolved.uses_responses_lite());
        assert!(resolve_api_model("gpt-6-astra-fast-fast", None).is_none());
    }

    #[test]
    fn tier_suffixes_apply_to_family_aliases_and_exact_ids() {
        let catalog = vec!["gpt-6-astra".to_string(), "gpt-99-sol".to_string()];
        for alias in ["sol-fast", "claude-sol-ultrafast"] {
            let resolved = resolve_api_model(alias, Some(&catalog)).unwrap();
            assert_eq!(resolved.model, "gpt-99-sol");
            assert_eq!(resolved.service_tier, Some(ServiceTier::Priority));
        }
        for alias in [
            "sol-fast-fast",
            "anthropic-sol",
            "opus-fast",
            "claude-opus-5-ultrafast",
        ] {
            assert!(resolve_api_model(alias, Some(&catalog)).is_none());
        }
        assert!(resolve_api_model("sol", Some(&catalog)).is_some());
        for suffix in ["fast", "ultrafast"] {
            let resolved =
                resolve_api_model(&format!("gpt-99-sol-{suffix}"), Some(&catalog)).unwrap();
            assert_eq!(resolved.service_tier, Some(ServiceTier::Priority));
        }
        let ids = source_model_union(
            &[AuthSource::ApiKey],
            None,
            Some(Some(&catalog)),
            &PinSet::default(),
        );
        assert!(ids.contains(&"sol".to_string()));
        assert!(ids.contains(&"gpt-99-sol-fast".to_string()));
        assert!(ids.contains(&"sol-fast".to_string()));
        assert!(ids.contains(&"claude-sol-fast".to_string()));
        assert!(!ids.contains(&"claude-sol-ultrafast".to_string()));
        assert!(!ids.contains(&"anthropic-sol".to_string()));
    }

    #[test]
    fn api_discovery_before_first_list_keeps_pinned_alias() {
        let pins = PinSet::parse_env("astra=6.3").unwrap();
        let ids = source_model_union(&[AuthSource::ApiKey], None, Some(None), &pins);
        assert!(ids.contains(&"astra".to_string()));
    }

    #[test]
    fn api_discovery_hides_alias_its_pin_cannot_serve() {
        let catalog = vec!["gpt-6.2-astra".to_string()];
        let pinned = PinSet::parse_env("astra=6.3").unwrap();
        let ids = source_model_union(&[AuthSource::ApiKey], None, Some(Some(&catalog)), &pinned);
        assert!(!ids.contains(&"astra".to_string()));
        let ids = source_model_union(
            &[AuthSource::ApiKey],
            None,
            Some(Some(&catalog)),
            &PinSet::default(),
        );
        assert!(ids.contains(&"astra".to_string()));
    }

    #[test]
    fn discovery_uses_only_enabled_credential_catalogs() {
        let api = vec!["gpt-99-sol".into()];
        let chat = vec!["gpt-88-luna".into()];
        let ids = source_model_union(
            &[AuthSource::ApiKey],
            Some(&chat),
            Some(Some(&api)),
            &PinSet::default(),
        );
        assert!(ids.contains(&"gpt-99-sol".to_string()));
        assert!(ids.contains(&"sol".to_string()));
        assert!(!ids.contains(&"gpt-88-luna".to_string()));
        assert!(
            source_model_union(&[AuthSource::ApiKey], Some(&chat), None, &PinSet::default())
                .is_empty()
        );
        assert!(
            source_model_union(
                &[AuthSource::ApiKey],
                None,
                Some(Some(&[])),
                &PinSet::default()
            )
            .is_empty()
        );
        assert!(
            source_model_union(&[AuthSource::ApiKey], None, Some(None), &PinSet::default())
                .contains(&"gpt-5.5".to_string())
        );
    }
    #[tokio::test]
    async fn serve_registry_uses_live_api_catalog_and_caller_chatgpt_readiness() {
        use crate::{
            config::AliasProvider, providers::codex::source_startup::StartupInput,
            registry::Registry,
        };
        use axum::{Json, Router, routing::get};
        let dir = tempfile::tempdir().unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/v1", listener.local_addr().unwrap());
        let app = Router::new().route(
            "/v1/models",
            get(|| async { Json(serde_json::json!({"data": [{"id": "gpt-99-sol"}]})) }),
        );
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let registry = Registry::for_serve_with_input(
            AliasProvider::Anthropic,
            StartupInput {
                config_dir: dir.path().to_owned(),
                order: Some("chatgpt,api-key".into()),
                key: Some("toy-key".into()),
                base_url: Some(base.into()),
            },
        )
        .await
        .unwrap();
        assert_eq!(
            registry.resolve_api_model("sol").unwrap().model,
            "gpt-99-sol"
        );
        assert!(registry.resolve_api_model("gpt-5.5").is_none());
        assert!(
            registry
                .source_models(None)
                .unwrap()
                .contains(&"gpt-99-sol".to_string())
        );
        let chat = vec!["gpt-88-luna".to_string()];
        assert!(
            registry
                .source_models(Some(&chat))
                .unwrap()
                .contains(&chat[0])
        );
        assert!(!registry.source_models(None).unwrap().contains(&chat[0]));
        assert!(
            Registry::new(AliasProvider::Anthropic)
                .source_models(Some(&chat))
                .is_none()
        );
        server.abort();
    }

    #[test]
    fn pin_selection_for_api_catalog_empty_list_and_builtins() {
        let p60 = PinSet::parse_env("6.0").unwrap();
        let p61 = PinSet::parse_env("6.1").unwrap();
        let p65 = PinSet::parse_env("6.5").unwrap();

        let fetched = vec![
            "gpt-6-sol".to_string(),
            "gpt-6.1-sol".to_string(),
            "gpt-6.1.2-sol".to_string(),
            "gpt-6.2-sol".to_string(),
            "gpt-6-astra".to_string(),
            "gpt-6.2-astra".to_string(),
            "gpt-6.1-terra".to_string(),
            "gpt-6.2-terra".to_string(),
            "gpt-6.1-luna".to_string(),
            "gpt-6.2-luna".to_string(),
        ];
        let matched = resolve_api_model_with_pin("sol", Some(&fetched), &p61).unwrap();
        assert_eq!(matched.model, "gpt-6.1.2-sol");
        assert!(matched.pin_fallback.is_none());
        assert_eq!(
            resolve_api_model_with_pin("claude-sol-fast", Some(&fetched), &p60)
                .unwrap()
                .model,
            "gpt-6-sol"
        );
        let fell_back = resolve_api_model_with_pin("sol", Some(&fetched), &p65).unwrap();
        assert_eq!(fell_back.model, "gpt-6.2-sol");
        assert_eq!(
            fell_back.pin_fallback,
            Some(PendingPinFallback {
                source: AuthSource::ApiKey,
                family: "sol",
                pin: crate::config::PinVersion::parse("6.5").unwrap().unwrap(),
                selected: "gpt-6.2-sol".to_string(),
            })
        );
        let no_61 = vec!["gpt-6.2-sol".to_string()];
        assert_eq!(
            resolve_api_model_with_pin("sol", Some(&no_61), &p61)
                .unwrap()
                .model,
            "gpt-6.2-sol"
        );
        assert!(resolve_api_model_with_pin("terra", Some(&no_61), &p61).is_none());
        assert!(resolve_api_model_with_pin("sol", Some(&[]), &p61).is_none());

        assert_eq!(
            resolve_api_model_with_pin("sol", None, &p60).unwrap().model,
            "gpt-6-sol"
        );
        assert_eq!(
            resolve_api_model_with_pin("sol", None, &p65).unwrap().model,
            "gpt-6.1-sol"
        );

        let override_alias = resolve_api_model_with_override_and_pin(
            "terra-fast",
            Some(&fetched),
            Some("claude-sol"),
            &p60,
        )
        .unwrap();
        assert_eq!(override_alias.model, "gpt-6-sol");
        assert_eq!(override_alias.service_tier, Some(ServiceTier::Priority));

        let override_exact = resolve_api_model_with_override_and_pin(
            "sol",
            Some(&fetched),
            Some("gpt-6.2-sol"),
            &p60,
        )
        .unwrap();
        assert_eq!(override_exact.model, "gpt-6.2-sol");

        let mixed = PinSet::parse_env("6.1, astra=6.0, luna=").unwrap();
        assert_eq!(
            resolve_api_model_with_pin("astra", Some(&fetched), &mixed)
                .unwrap()
                .model,
            "gpt-6-astra"
        );
        assert_eq!(
            resolve_api_model_with_pin("sol", Some(&fetched), &mixed)
                .unwrap()
                .model,
            "gpt-6.1.2-sol"
        );
        assert_eq!(
            resolve_api_model_with_pin("luna", Some(&fetched), &mixed)
                .unwrap()
                .model,
            "gpt-6.2-luna"
        );

        let astra_only = PinSet::parse_env("astra=6.0").unwrap();
        assert_eq!(
            resolve_api_model_with_pin("astra", Some(&fetched), &astra_only)
                .unwrap()
                .model,
            "gpt-6-astra"
        );
        assert_eq!(
            resolve_api_model_with_pin("terra", Some(&fetched), &astra_only)
                .unwrap()
                .model,
            "gpt-6.2-terra"
        );
    }
}
