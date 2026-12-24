use crate::paths;

pub fn auto_review_model() -> Option<String> {
    let env = paths::environment_snapshot();
    if let Some(raw) = env
        .get("DUOLANE_AUTO_REVIEW_MODEL")
        .filter(|raw| !raw.is_empty())
    {
        return Some(raw.clone());
    }
    super::read_file_config(&paths::config_dir())
        .and_then(|file| file.auto_review_model)
        .filter(|model| !model.is_empty())
}

pub(super) fn valid_auto_review_effort(value: &str) -> bool {
    matches!(value, "none" | "low" | "medium" | "high" | "xhigh" | "max")
}

pub fn auto_review_effort() -> Option<String> {
    std::env::var("DUOLANE_AUTO_REVIEW_EFFORT")
        .ok()
        .filter(|value| valid_auto_review_effort(value))
        .or_else(|| {
            super::read_file_config(&paths::config_dir())?
                .auto_review_effort?
                .as_str()
                .filter(|value| valid_auto_review_effort(value))
                .map(str::to_owned)
        })
}
