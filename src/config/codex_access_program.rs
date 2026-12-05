use std::{collections::HashMap, path::Path};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodexAccessProgram {
    Standard,
    DaybreakBlue,
    ServerDefault,
}

impl CodexAccessProgram {
    fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "standard" => Some(Self::Standard),
            "daybreak_blue" => Some(Self::DaybreakBlue),
            "server-default" => Some(Self::ServerDefault),
            _ => None,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Standard => "standard",
            Self::DaybreakBlue => "daybreak_blue",
            Self::ServerDefault => "server-default",
        }
    }
}

fn env_value(env: &HashMap<String, String>) -> Option<CodexAccessProgram> {
    env.get("DUOLANE_CODEX_ACCESS_PROGRAM")
        .and_then(|raw| CodexAccessProgram::parse(raw))
}

fn file_value(config_dir: &Path) -> Option<CodexAccessProgram> {
    let raw = std::fs::read_to_string(config_dir.join("config.json")).ok()?;
    serde_json::from_str::<super::FileConfig>(&raw).ok()?;
    let value: serde_json::Value = serde_json::from_str(&raw).ok()?;
    CodexAccessProgram::parse(value.get("codex")?.get("accessProgram")?.as_str()?)
}

pub fn codex_access_program() -> CodexAccessProgram {
    let env = crate::paths::environment_snapshot();
    env_value(&env)
        .or_else(|| file_value(&crate::paths::config_dir()))
        .unwrap_or(CodexAccessProgram::Standard)
}

pub(super) fn summary_line(env: &HashMap<String, String>, config_dir: &Path) -> Option<String> {
    if let Some(value) = env_value(env) {
        return Some(format!("codex.accessProgram (env): {}", value.as_str()));
    }
    file_value(config_dir).map(|value| format!("codex.accessProgram: {}", value.as_str()))
}
