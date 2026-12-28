use super::live_usage::LiveFailure;
use super::plugins::PLUGINS_VARIABLE;
use super::probe::{Output, Probe, ProbeDir};
use crate::config::AliasProvider;
use crate::intercept::quota_message::RegisteredMessage;
use std::ffi::OsString;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

const RECENT_READING_SECONDS: u64 = 60;
const INHERITED: [&str; 5] = ["HOME", "USER", "LOGNAME", "PATH", "TMPDIR"];
const FIXED: [(&str, &str); 3] = [
    ("CLAUDE_CODE_MAX_RETRIES", "0"),
    ("MAX_THINKING_TOKENS", "0"),
    ("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1"),
];
const ARGUMENTS: [&str; 19] = [
    "-p",
    "Reply with: ok",
    "--model",
    "haiku",
    "--safe-mode",
    "--effort",
    "low",
    "--tools",
    "",
    "--system-prompt",
    "Reply with: ok",
    "--output-format",
    "json",
    "--no-session-persistence",
    "--strict-mcp-config",
    "--setting-sources",
    "",
    "--settings",
    "{\"disableAllHooks\":true}",
];

fn command(
    config: Option<&Path>,
    arguments: &[OsString],
    listener: Vec<(&'static str, String)>,
) -> Command {
    let mut command = Command::new("claude");
    command.args(arguments).env_clear();
    for name in INHERITED {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    if let Some(config) = config {
        command.env("CLAUDE_CONFIG_DIR", config);
    }
    if super::plugins::plugins_overridden() {
        if let Some(chosen) = std::env::var_os(PLUGINS_VARIABLE) {
            command.env(PLUGINS_VARIABLE, chosen);
        }
    } else if config.is_some() {
        let plugins =
            crate::paths::home_dir().and_then(|home| super::plugins::checked_plugins_dir(&home));
        if let Ok(plugins) = plugins {
            super::share_plugins(&mut command, &plugins);
        }
    }
    command.envs(listener).envs(FIXED);
    command
}

pub(super) fn send(
    profile: &str,
    config: Option<&Path>,
    holders: &[String],
    cancel: &AtomicBool,
    confirm: &dyn Fn() -> Result<(), LiveFailure>,
) -> Result<Option<http::StatusCode>, LiveFailure> {
    if !crate::intercept::listener_serves()
        || crate::config::alias_provider() != AliasProvider::Anthropic
    {
        return Ok(None);
    }
    let names: Vec<&str> = std::iter::once(profile)
        .chain(holders.iter().map(String::as_str))
        .collect();
    if super::limits::has_recent_reading(&names, RECENT_READING_SECONDS) {
        return Ok(None);
    }
    let Ok(dir) = ProbeDir::new() else {
        return Ok(None);
    };
    let arguments: Vec<OsString> = ARGUMENTS.iter().map(OsString::from).collect();
    if crate::intercept::settings_env::check_non_user_settings(dir.path(), &arguments).is_err() {
        return Ok(None);
    }
    confirm()?;
    let message = RegisteredMessage::new(profile);
    let Some(listener) = crate::intercept::message_environment(profile, message.id()) else {
        return Ok(None);
    };
    let probe = Probe {
        config,
        output: Output::Discarded,
        cancel,
        started: &|| {},
    };
    let _ = probe.run(
        &dir,
        command(config, &arguments, listener),
        std::time::Instant::now,
        |_, _| std::thread::sleep(Duration::from_millis(10)),
    );
    if cancel.load(Ordering::Relaxed) {
        return Err(LiveFailure::NotAvailable);
    }
    Ok(message.outcome().status)
}
