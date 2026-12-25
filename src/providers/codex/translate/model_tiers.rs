use super::model_allowlist::{ALLOWED_MODELS, is_allowed_model_in, is_family_alias};
use super::model_catalog::{CatalogModel, catalog_models};
use super::request::ServiceTier;

pub const ULTRAFAST_MODELS: &[&str] = &["gpt-6-astra", "gpt-6.1-sol"];

const FAST_SUFFIX: &str = "-fast";
const ULTRAFAST_SUFFIX: &str = "-ultrafast";

pub fn split_tier_suffix(model: &str) -> Option<(&str, ServiceTier)> {
    let catalog = match model.strip_suffix(ULTRAFAST_SUFFIX) {
        Some(base) if is_family_alias(base) => Vec::new(),
        Some(_) => catalog_models(),
        None => {
            let base = model.strip_suffix(FAST_SUFFIX)?;
            if is_family_alias(base) || ALLOWED_MODELS.contains(&base) {
                Vec::new()
            } else {
                catalog_models()
            }
        }
    };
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

pub(super) fn tier_model_variants_in(model: &str, catalog: &[CatalogModel]) -> Vec<String> {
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

#[cfg(test)]
mod tests {
    use super::*;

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
    fn tier_model_variants_lists_supported_suffixes() {
        assert_eq!(
            tier_model_variants("gpt-6-astra"),
            ["gpt-6-astra-fast", "gpt-6-astra-ultrafast"]
        );
        assert_eq!(tier_model_variants("gpt-6-sol"), ["gpt-6-sol-fast"]);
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
}
