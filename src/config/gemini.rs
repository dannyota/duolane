use std::collections::HashMap;

use serde::Deserialize;

use super::read_file_config;
use crate::paths;

pub const DEFAULT_GEMINI_BASE_URL: &str = "https://cloudcode-pa.googleapis.com";

#[derive(Deserialize, Clone)]
pub struct GeminiConfig {
    pub enabled: Option<bool>,
    #[serde(rename = "baseUrl")]
    pub base_url: Option<String>,
}

pub fn gemini_enabled() -> bool {
    let env: HashMap<_, _> = paths::environment_snapshot();
    if let Some(raw) = env.get("DUOLANE_GEMINI")
        && let Some(value) = parse_bool(raw)
    {
        return value;
    }
    read_file_config(&paths::config_dir())
        .and_then(|file| file.gemini)
        .and_then(|gemini| gemini.enabled)
        .unwrap_or(false)
}

pub fn gemini_base_url() -> String {
    let env: HashMap<_, _> = paths::environment_snapshot();
    if let Some(raw) = env.get("DUOLANE_GEMINI_BASE_URL") {
        return raw.clone();
    }
    read_file_config(&paths::config_dir())
        .and_then(|file| file.gemini)
        .and_then(|gemini| gemini.base_url)
        .unwrap_or_else(|| DEFAULT_GEMINI_BASE_URL.to_string())
}

fn parse_bool(raw: &str) -> Option<bool> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Some(true),
        "0" | "false" | "no" | "off" => Some(false),
        _ => None,
    }
}

pub(super) fn env_source(env: &HashMap<String, String>) -> Option<String> {
    env.get("DUOLANE_GEMINI")
        .and_then(|raw| parse_bool(raw))
        .map(|_| "DUOLANE_GEMINI (env)".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::Mutex;

    static ENV_LOCK: Mutex<()> = Mutex::new(());

    struct EnvGuard(Vec<(String, Option<std::ffi::OsString>)>);

    impl EnvGuard {
        fn new(vars: &[(&str, Option<&str>)]) -> Self {
            let mut saved = Vec::new();
            for (key, value) in vars {
                saved.push(((*key).to_string(), std::env::var_os(key)));
                unsafe {
                    match value {
                        Some(value) => std::env::set_var(key, value),
                        None => std::env::remove_var(key),
                    }
                }
            }
            Self(saved)
        }
    }

    impl Drop for EnvGuard {
        fn drop(&mut self) {
            for (key, value) in self.0.drain(..) {
                unsafe {
                    match value {
                        Some(value) => std::env::set_var(&key, value),
                        None => std::env::remove_var(&key),
                    }
                }
            }
        }
    }

    fn config_with(body: &str) -> PathBuf {
        let dir = tempfile::TempDir::new().unwrap().keep();
        std::fs::write(dir.join("config.json"), body).unwrap();
        dir
    }

    #[test]
    fn gemini_enabled_reads_file_and_valid_env_values_win() {
        let _lock = ENV_LOCK.lock().unwrap();
        let dir = config_with(r#"{"gemini":{"enabled":true}}"#);
        let dir_str = dir.to_string_lossy().into_owned();
        let _guard = EnvGuard::new(&[
            ("DUOLANE_CONFIG_DIR", Some(&dir_str)),
            ("DUOLANE_GEMINI", None),
        ]);
        assert!(gemini_enabled());
        for value in ["1", "true", "YES", " on "] {
            let _env = EnvGuard::new(&[("DUOLANE_GEMINI", Some(value))]);
            assert!(gemini_enabled(), "{value}");
        }
        for value in ["0", "false", "No", "off"] {
            let _env = EnvGuard::new(&[("DUOLANE_GEMINI", Some(value))]);
            assert!(!gemini_enabled(), "{value}");
        }
        let _invalid = EnvGuard::new(&[("DUOLANE_GEMINI", Some("maybe"))]);
        assert!(gemini_enabled());
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn gemini_base_url_defaults_and_env_takes_precedence() {
        let _lock = ENV_LOCK.lock().unwrap();
        let dir = config_with(r#"{"gemini":{"baseUrl":"https://example.test"}}"#);
        let dir_str = dir.to_string_lossy().into_owned();
        let _guard = EnvGuard::new(&[
            ("DUOLANE_CONFIG_DIR", Some(&dir_str)),
            ("DUOLANE_GEMINI_BASE_URL", None),
        ]);
        assert_eq!(gemini_base_url(), "https://example.test");
        let _env = EnvGuard::new(&[("DUOLANE_GEMINI_BASE_URL", Some("https://override.test"))]);
        assert_eq!(gemini_base_url(), "https://override.test");
        std::fs::remove_dir_all(dir).ok();
    }
}
