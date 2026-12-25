use serde::Deserialize;
use std::collections::HashMap;

pub const MONITOR_SESSION_SWITCH_REMINDER_ENV: &str = "DUOLANE_MONITOR_SESSION_SWITCH_REMINDER";

#[derive(Deserialize)]
pub(super) struct MonitorConfig {
    #[serde(rename = "sessionSwitchReminder")]
    pub(super) session_switch_reminder: Option<bool>,
}

fn env_value(env: &HashMap<String, String>) -> Option<bool> {
    env.get(MONITOR_SESSION_SWITCH_REMINDER_ENV)
        .and_then(|raw| super::codex_base_instructions::parse_bool(raw))
}

pub fn monitor_session_switch_reminder() -> bool {
    let env = crate::paths::environment_snapshot();
    if let Some(enabled) = env_value(&env) {
        return enabled;
    }
    super::read_file_config(&crate::paths::config_dir())
        .and_then(|file| file.monitor?.session_switch_reminder)
        .unwrap_or(true)
}

pub(super) fn summary_line(
    env: &HashMap<String, String>,
    file_value: Option<bool>,
) -> Option<String> {
    if let Some(enabled) = env_value(env) {
        return Some(format!("monitor.sessionSwitchReminder (env): {enabled}"));
    }
    file_value.map(|enabled| format!("monitor.sessionSwitchReminder: {enabled}"))
}
