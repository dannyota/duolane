use serde_json::Value;

use crate::anthropic::schema::MessagesRequest;
use crate::providers::translate_shared::read_effort;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Low,
    Medium,
    High,
    Xhigh,
}

impl Level {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::Xhigh => "xhigh",
        }
    }
}

#[derive(Debug)]
pub struct ModelSpec {
    pub id: &'static str,
    pub label: &'static str,
    pub aliases: &'static [&'static str],
    pub levels: &'static [Level],
    pub default_level: Level,
}

const CARBON_LEVELS: &[Level] = &[Level::Low, Level::Medium, Level::High];
const XHIGH_LEVELS: &[Level] = &[Level::Low, Level::Medium, Level::High, Level::Xhigh];

pub const MODELS: [ModelSpec; 4] = [
    ModelSpec {
        id: "gemini-4-carbon",
        label: "Gemini 4 Carbon",
        aliases: &["carbon", "claude-carbon"],
        levels: CARBON_LEVELS,
        default_level: Level::Medium,
    },
    ModelSpec {
        id: "gemini-4-neon",
        label: "Gemini 4 Neon",
        aliases: &["neon", "claude-neon"],
        levels: XHIGH_LEVELS,
        default_level: Level::High,
    },
    ModelSpec {
        id: "gemini-4-hydrogen",
        label: "Gemini 4 Hydrogen",
        aliases: &["hydrogen", "claude-hydrogen"],
        levels: XHIGH_LEVELS,
        default_level: Level::High,
    },
    ModelSpec {
        id: "gemini-helium",
        label: "Gemini Helium",
        aliases: &["helium", "claude-helium"],
        levels: XHIGH_LEVELS,
        default_level: Level::High,
    },
];

impl ModelSpec {
    pub fn highest_level(&self) -> Level {
        self.levels.last().copied().unwrap_or(self.default_level)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EffortSelection {
    pub level: Level,
    pub include_thoughts: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedModel {
    pub id: &'static str,
    pub level: Level,
    pub wire_model: String,
    pub effort: EffortSelection,
    pub include_thoughts: bool,
}

pub fn find_model(model: &str) -> Option<&'static ModelSpec> {
    MODELS
        .iter()
        .find(|spec| spec.id == model || spec.aliases.contains(&model))
}

pub fn looks_like_gemini(model: &str) -> bool {
    if find_model(model).is_some() {
        return true;
    }
    if model.starts_with("gemini-") {
        return true;
    }
    let mut base = model;
    while let Some(stripped) = base
        .strip_suffix("-ultrafast")
        .or_else(|| base.strip_suffix("-fast"))
    {
        base = stripped;
    }
    find_model(base).is_some()
}

pub fn supported_list() -> String {
    let mut names = Vec::new();
    for spec in &MODELS {
        names.push(spec.id);
        names.extend_from_slice(spec.aliases);
    }
    names.join(", ")
}

pub fn resolve_model(model: &str) -> Result<&'static ModelSpec, String> {
    if let Some(spec) = find_model(model) {
        return Ok(spec);
    }
    let mut base = model;
    while let Some(stripped) = base
        .strip_suffix("-ultrafast")
        .or_else(|| base.strip_suffix("-fast"))
    {
        base = stripped;
    }
    if find_model(base).is_some() {
        return Err(format!(
            "Gemini model \"{model}\" does not take a tier suffix"
        ));
    }
    if model.starts_with("gemini-") {
        return Err(format!(
            "Unknown Gemini model \"{model}\". Supported: {}",
            supported_list()
        ));
    }
    Err(format!(
        "Unknown model \"{model}\". Supported: {}",
        supported_list()
    ))
}

pub fn resolve_effort(spec: &ModelSpec, req: &MessagesRequest) -> Result<EffortSelection, String> {
    let thinking_disabled = req
        .extra
        .get("thinking")
        .and_then(Value::as_object)
        .and_then(|thinking| thinking.get("type"))
        .and_then(Value::as_str)
        == Some("disabled");
    let requested = read_effort(req).map_err(|error| error.to_string())?;
    let mut requested_level = requested.map(|effort| match effort {
        "low" => Level::Low,
        "medium" => Level::Medium,
        "high" => Level::High,
        "xhigh" => Level::Xhigh,
        _ => spec.highest_level(),
    });
    if crate::providers::codex::translate::request::is_compact_messages_request(req)
        && let Some(cap) = compact_effort_cap()
    {
        requested_level = Some(match requested_level {
            Some(level) if level <= cap => level,
            _ => cap,
        });
    }
    let level = if thinking_disabled {
        Level::Low
    } else {
        let level = requested_level.unwrap_or(spec.default_level);
        normalize_level(spec, level)
    };
    Ok(EffortSelection {
        level,
        include_thoughts: !thinking_disabled,
    })
}

pub fn resolve_request(model: &str, req: &MessagesRequest) -> Result<ResolvedModel, String> {
    let spec = resolve_model(model)?;
    let effort = resolve_effort(spec, req)?;
    let wire_model = format!("{}-{}", spec.id, effort.level.as_str());
    Ok(ResolvedModel {
        id: spec.id,
        level: effort.level,
        wire_model,
        include_thoughts: effort.include_thoughts,
        effort,
    })
}

fn normalize_level(spec: &ModelSpec, level: Level) -> Level {
    if spec.levels.contains(&level) {
        return level;
    }
    spec.levels
        .iter()
        .copied()
        .rev()
        .find(|offered| *offered <= level)
        .unwrap_or(spec.default_level)
}

fn compact_effort_cap() -> Option<Level> {
    match std::env::var("DUOLANE_COMPACT_EFFORT").ok().as_deref() {
        None | Some("") => Some(Level::Low),
        Some("off") => None,
        Some("low") | Some("none") => Some(Level::Low),
        Some("medium") => Some(Level::Medium),
        Some("high") => Some(Level::High),
        Some("xhigh") => Some(Level::Xhigh),
        Some("max") => Some(Level::Xhigh),
        Some(_) => Some(Level::Low),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn request(extra: Value) -> MessagesRequest {
        let mut value = json!({
            "model": "gemini-4-neon",
            "messages": [{"role": "user", "content": "hi"}]
        });
        if let (Some(target), Some(extra)) = (value.as_object_mut(), extra.as_object()) {
            for (key, val) in extra {
                target.insert(key.clone(), val.clone());
            }
        }
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn catalog_matches_exact_ids_and_aliases_before_tier_suffixes() {
        for (name, id, level) in [
            ("gemini-4-carbon", "gemini-4-carbon", "medium"),
            ("carbon", "gemini-4-carbon", "medium"),
            ("claude-carbon", "gemini-4-carbon", "medium"),
            ("gemini-4-neon", "gemini-4-neon", "high"),
            ("neon", "gemini-4-neon", "high"),
            ("claude-neon", "gemini-4-neon", "high"),
            ("hydrogen", "gemini-4-hydrogen", "high"),
            ("helium", "gemini-helium", "high"),
        ] {
            let resolved = resolve_request(name, &request(json!({}))).unwrap();
            assert_eq!(resolved.id, id, "{name}");
            assert_eq!(resolved.wire_model, format!("{id}-{level}"), "{name}");
        }
        assert!(looks_like_gemini("carbon-fast"));
        assert!(looks_like_gemini("claude-carbon-ultrafast"));
        let error = resolve_model("carbon-fast").unwrap_err();
        assert!(error.contains("tier suffix"), "{error}");
        assert!(resolve_request("gemini-4-argon", &request(json!({}))).is_err());
    }

    #[test]
    fn effort_mapping_matches_the_design_table() {
        let carbon = find_model("gemini-4-carbon").unwrap();
        let neon = find_model("gemini-4-neon").unwrap();
        let cases = [
            (json!({}), neon, Level::High, true),
            (
                json!({"output_config": {"effort": "low"}}),
                neon,
                Level::Low,
                true,
            ),
            (
                json!({"output_config": {"effort": "xhigh"}}),
                neon,
                Level::Xhigh,
                true,
            ),
            (
                json!({"output_config": {"effort": "xhigh"}}),
                carbon,
                Level::High,
                true,
            ),
            (
                json!({"output_config": {"effort": "max"}}),
                neon,
                Level::Xhigh,
                true,
            ),
            (
                json!({"thinking": {"type": "disabled"}}),
                neon,
                Level::Low,
                false,
            ),
        ];
        for (extra, spec, level, include) in cases {
            let selection = resolve_effort(spec, &request(extra.clone())).unwrap();
            assert_eq!(selection.level, level, "{extra}");
            assert_eq!(selection.include_thoughts, include, "{extra}");
        }
    }

    #[test]
    fn compact_requests_take_the_existing_codex_effort_cap() {
        let previous = std::env::var_os("DUOLANE_COMPACT_EFFORT");
        unsafe { std::env::remove_var("DUOLANE_COMPACT_EFFORT") };
        let neon = find_model("gemini-4-neon").unwrap();
        let mut compact = request(json!({"output_config": {"effort": "xhigh"}}));
        compact.messages.last_mut().unwrap().content = json!(
            "CRITICAL: Respond with TEXT ONLY. Do NOT call any tools.\n\nYour task is to create a detailed summary of the conversation so far"
        );
        let selection = resolve_effort(neon, &compact).unwrap();
        assert_eq!(selection.level, Level::Low);
        unsafe {
            match previous {
                Some(value) => std::env::set_var("DUOLANE_COMPACT_EFFORT", value),
                None => std::env::remove_var("DUOLANE_COMPACT_EFFORT"),
            }
        }
    }
}
