pub(crate) mod discovery;

use std::ffi::OsString;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use serde_json::value::RawValue;

use super::strict_json::{JsonSlot, StrictObjectDoc, parse_object_raw};
use super::wrapper::{LOOPBACK_NO_PROXY, bypasses_intercept};
use super::{INTERCEPTED_HOST, PROXY_USER, proxy_names_listener};
use discovery::{
    SettingsInput, collect_cli_settings, discover_managed_settings,
    discover_project_and_local_settings,
};

pub(crate) const MAX_SETTINGS_BYTES: u64 = 1_048_576;
pub(crate) const BASE_URL_KEY: &str = "ANTHROPIC_BASE_URL";
const PROXY_KEYS: [&str; 6] = [
    "HTTP_PROXY",
    "http_proxy",
    "HTTPS_PROXY",
    "https_proxy",
    "ALL_PROXY",
    "all_proxy",
];
const SETUP_PROXY_KEYS: [&str; 2] = ["HTTPS_PROXY", "https_proxy"];
const NO_PROXY_KEYS: [&str; 2] = ["NO_PROXY", "no_proxy"];
const CONTROL_KEYS: [&str; 2] = ["DUOLANE_LAUNCH", "CLAUDE_CONFIG_DIR"];
const ALL_ROUTING_KEYS: [&str; 11] = [
    "ANTHROPIC_BASE_URL",
    "HTTP_PROXY",
    "http_proxy",
    "HTTPS_PROXY",
    "https_proxy",
    "ALL_PROXY",
    "all_proxy",
    "NO_PROXY",
    "no_proxy",
    "DUOLANE_LAUNCH",
    "CLAUDE_CONFIG_DIR",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct EffectiveUserCheck {
    pub(crate) disables_switching: bool,
    pub(crate) cleanup_note: Option<String>,
}

fn parse_env_string(raw: &RawValue, var_name: &str, label: &str) -> Result<String> {
    serde_json::from_str::<String>(raw.get())
        .map_err(|_| anyhow::anyhow!("refusing to start: {var_name} in {label} must be a string"))
}

fn is_valid_setup_proxy_url(raw: &str, port: u16, password: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return false;
    }
    let Ok(url) = url::Url::parse(trimmed) else {
        return false;
    };
    if url.scheme() != "http" {
        return false;
    }
    if url.username() != PROXY_USER {
        return false;
    }
    let Some(url_password) = url.password() else {
        return false;
    };
    if !crate::auth::constant_time_eq(url_password, password) {
        return false;
    }
    let local = match url.host() {
        Some(url::Host::Domain(host)) => host.eq_ignore_ascii_case("localhost"),
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    };
    local
        && url.port_or_known_default() == Some(port)
        && (url.path().is_empty() || url.path() == "/")
        && url.query().is_none()
        && url.fragment().is_none()
}

fn is_loopback_no_proxy_entry(entry: &str) -> bool {
    entry.eq_ignore_ascii_case("localhost") || entry == "127.0.0.1" || entry == "::1"
}

fn push_unique_host(out: &mut Vec<String>, entry: &str) {
    if entry.is_empty() || is_loopback_no_proxy_entry(entry) {
        return;
    }
    if !out
        .iter()
        .any(|existing| existing.eq_ignore_ascii_case(entry))
    {
        out.push(entry.to_owned());
    }
}

pub(crate) fn extract_allowed_no_proxy_hosts(no_proxy: &str) -> Vec<String> {
    let mut hosts = Vec::new();
    for entry in no_proxy.split(|ch: char| ch == ',' || ch.is_whitespace()) {
        push_unique_host(&mut hosts, entry);
    }
    hosts
}

pub(crate) fn merge_no_proxy_values(
    shell_upper: Option<&str>,
    shell_lower: Option<&str>,
    settings_hosts: &[String],
    merge_both_cases: bool,
) -> (String, String) {
    if !merge_both_cases && settings_hosts.is_empty() {
        let format_one = |existing: Option<&str>| match existing {
            Some(existing) => format!("{existing},{LOOPBACK_NO_PROXY}"),
            None => LOOPBACK_NO_PROXY.to_string(),
        };
        return (format_one(shell_upper), format_one(shell_lower));
    }
    let mut merged = Vec::new();
    for source in [shell_upper, shell_lower].into_iter().flatten() {
        for entry in source.split(|ch: char| ch == ',' || ch.is_whitespace()) {
            push_unique_host(&mut merged, entry);
        }
    }
    for host in settings_hosts {
        push_unique_host(&mut merged, host);
    }
    let value = if merged.is_empty() {
        LOOPBACK_NO_PROXY.to_string()
    } else {
        format!("{},{LOOPBACK_NO_PROXY}", merged.join(","))
    };
    (value.clone(), value)
}

pub(crate) fn validate_and_sanitize_named_settings(
    bytes: &[u8],
    path: &Path,
    intercept_port: u16,
) -> Result<(Vec<u8>, Vec<String>)> {
    let label = path.display().to_string();
    let mut doc = StrictObjectDoc::parse(bytes, &label)?;
    let Some(env_raw) = doc.get_raw("env") else {
        return Ok((bytes.to_vec(), Vec::new()));
    };
    let env = parse_object_raw(env_raw, &format!("env in {label}"))?;
    let mut kept = Vec::new();
    let mut extra_no_proxy = Vec::new();
    let mut removed_any = false;

    for (key, raw) in env.0 {
        if key == BASE_URL_KEY {
            bail!(
                "refusing to start: {BASE_URL_KEY} is set in {label}, which sends Claude Code past the intercept proxy"
            );
        }
        if PROXY_KEYS.contains(&key.as_str()) {
            let value = parse_env_string(&raw, &key, &label)?;
            if !value.trim().is_empty() && !proxy_names_listener(&value, intercept_port) {
                bail!(
                    "refusing to start: {key} in {label} names another proxy; unset it or point it at the intercept listener"
                );
            }
            removed_any = true;
            continue;
        }
        if NO_PROXY_KEYS.contains(&key.as_str()) {
            let value = parse_env_string(&raw, &key, &label)?;
            if bypasses_intercept(&value) {
                bail!(
                    "refusing to start: {key} in {label} would send {INTERCEPTED_HOST} around the intercept proxy"
                );
            }
            for host in extract_allowed_no_proxy_hosts(&value) {
                push_unique_host(&mut extra_no_proxy, &host);
            }
            removed_any = true;
            continue;
        }
        if CONTROL_KEYS.contains(&key.as_str()) {
            let _ = parse_env_string(&raw, &key, &label)?;
            removed_any = true;
            continue;
        }
        kept.push((key, raw));
    }

    if !removed_any {
        return Ok((bytes.to_vec(), Vec::new()));
    }
    if kept.is_empty() {
        doc.remove_key("env");
    } else {
        doc.set_slot("env", JsonSlot::Ordered(kept));
    }
    let sanitized = doc.to_bytes_bounded(MAX_SETTINGS_BYTES, &label)?;
    Ok((sanitized, extra_no_proxy))
}

pub(crate) fn check_effective_user_settings_bytes(
    bytes: &[u8],
    label: &str,
    port: u16,
    password: &str,
    explicit_config_dir: bool,
) -> Result<EffectiveUserCheck> {
    let doc = StrictObjectDoc::parse(bytes, label)?;
    let Some(env_raw) = doc.get_raw("env") else {
        return Ok(EffectiveUserCheck {
            disables_switching: false,
            cleanup_note: None,
        });
    };
    let env = parse_object_raw(env_raw, &format!("env in {label}"))?;
    let mut has_valid_setup_proxy = false;

    for (key, raw) in env.0 {
        if key == BASE_URL_KEY {
            bail!(
                "refusing to start: {BASE_URL_KEY} is set in {label}, which sends Claude Code past the intercept proxy"
            );
        }
        if CONTROL_KEYS.contains(&key.as_str()) {
            bail!("refusing to start: {key} is set in {label}, which conflicts with duolane");
        }
        if SETUP_PROXY_KEYS.contains(&key.as_str()) {
            let value = parse_env_string(&raw, &key, label)?;
            if is_valid_setup_proxy_url(&value, port, password) {
                has_valid_setup_proxy = true;
            } else {
                bail!("refusing to start: {key} in {label} conflicts with the intercept proxy");
            }
            continue;
        }
        if PROXY_KEYS.contains(&key.as_str()) {
            bail!("refusing to start: {key} in {label} conflicts with the intercept proxy");
        }
        if NO_PROXY_KEYS.contains(&key.as_str()) {
            let value = parse_env_string(&raw, &key, label)?;
            if bypasses_intercept(&value) {
                bail!(
                    "refusing to start: {key} in {label} would send {INTERCEPTED_HOST} around the intercept proxy"
                );
            }
        }
    }

    if has_valid_setup_proxy {
        let note = if explicit_config_dir {
            "note: switching in place disabled: saved intercept setup settings remain in user settings; run `duolane intercept cleanup` with the same CLAUDE_CONFIG_DIR to remove them".to_owned()
        } else {
            "note: switching in place disabled: saved intercept setup settings remain in user settings; run `duolane intercept cleanup` to remove them".to_owned()
        };
        Ok(EffectiveUserCheck {
            disables_switching: true,
            cleanup_note: Some(note),
        })
    } else {
        Ok(EffectiveUserCheck {
            disables_switching: false,
            cleanup_note: None,
        })
    }
}

pub(crate) fn check_strict_scope_bytes(bytes: &[u8], label: &str) -> Result<()> {
    let doc = StrictObjectDoc::parse(bytes, label)?;
    let Some(env_raw) = doc.get_raw("env") else {
        return Ok(());
    };
    let env = parse_object_raw(env_raw, &format!("env in {label}"))?;
    for (key, _) in env.0 {
        if ALL_ROUTING_KEYS.contains(&key.as_str()) {
            bail!(
                "refusing to start: {key} is set in {label}, which conflicts with duolane routing"
            );
        }
    }
    Ok(())
}

fn read_bounded_settings_file(path: &Path) -> Result<Option<Vec<u8>>> {
    let file = match open_settings_file(path) {
        Ok(Some(file)) => file,
        Ok(None) => return Ok(None),
        Err(err) => return Err(err),
    };
    let meta = file
        .metadata()
        .with_context(|| format!("cannot inspect {}", path.display()))?;
    ensure!(
        meta.is_file(),
        "refusing {}: it is not a regular file",
        path.display()
    );
    let mut bytes = Vec::new();
    file.take(MAX_SETTINGS_BYTES + 1)
        .read_to_end(&mut bytes)
        .with_context(|| format!("cannot read {}", path.display()))?;
    ensure!(
        bytes.len() as u64 <= MAX_SETTINGS_BYTES,
        "{} exceeds size limit",
        path.display()
    );
    Ok(Some(bytes))
}

#[cfg(unix)]
fn open_settings_file(path: &Path) -> Result<Option<File>> {
    use rustix::fs::{self, Mode, OFlags};
    use rustix::io::Errno;
    match fs::open(
        path,
        OFlags::RDONLY | OFlags::NONBLOCK | OFlags::CLOEXEC | OFlags::NOCTTY,
        Mode::empty(),
    ) {
        Ok(fd) => Ok(Some(File::from(fd))),
        Err(Errno::NOENT | Errno::NOTDIR) => Ok(None),
        Err(err) => bail!("cannot read {}: {err}", path.display()),
    }
}

#[cfg(not(unix))]
fn open_settings_file(path: &Path) -> Result<Option<File>> {
    match File::open(path) {
        Ok(file) => Ok(Some(file)),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => bail!("cannot read {}: {err}", path.display()),
    }
}

pub(crate) fn check_effective_user_settings_file(
    path: &Path,
    port: u16,
    password: &str,
    explicit_config_dir: bool,
) -> Result<EffectiveUserCheck> {
    let Some(bytes) = read_bounded_settings_file(path)? else {
        return Ok(EffectiveUserCheck {
            disables_switching: false,
            cleanup_note: None,
        });
    };
    check_effective_user_settings_bytes(
        &bytes,
        &path.display().to_string(),
        port,
        password,
        explicit_config_dir,
    )
}

pub(crate) fn check_non_user_settings_with(
    cwd: &Path,
    home: Option<&Path>,
    managed_file: Option<&Path>,
    arguments: &[OsString],
) -> Result<()> {
    for path in discover_project_and_local_settings(cwd, home) {
        if let Some(bytes) = read_bounded_settings_file(&path)? {
            check_strict_scope_bytes(&bytes, &path.display().to_string())?;
        }
    }
    for path in discover_managed_settings(managed_file)? {
        if let Some(bytes) = read_bounded_settings_file(&path)? {
            check_strict_scope_bytes(&bytes, &path.display().to_string())?;
        }
    }
    for input in collect_cli_settings(arguments, cwd) {
        match input {
            SettingsInput::InlineJson(raw) => {
                ensure!(
                    raw.len() as u64 <= MAX_SETTINGS_BYTES,
                    "inline --settings exceeds size limit"
                );
                check_strict_scope_bytes(raw.as_bytes(), "inline --settings")?;
            }
            SettingsInput::File(path) => {
                if let Some(bytes) = read_bounded_settings_file(&path)? {
                    check_strict_scope_bytes(&bytes, &path.display().to_string())?;
                }
            }
        }
    }
    Ok(())
}

pub(crate) fn check_non_user_settings(cwd: &Path, arguments: &[OsString]) -> Result<()> {
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .filter(|h| !h.is_empty())
        .map(PathBuf::from);
    check_non_user_settings_with(
        cwd,
        home.as_deref(),
        super::settings::MANAGED_SETTINGS.map(Path::new),
        arguments,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn named_settings_sanitization_validates_proxies_merges_no_proxy_and_ignores_nested_env() {
        let port = 18766;
        let path = Path::new("/tmp/home/.claude/settings.json");

        let valid = format!(
            r#"{{
  "model": "opus",
  "env": {{
    "FOO": "bar",
    "HTTPS_PROXY": "http://duolane:toy@127.0.0.1:{port}",
    "https_proxy": "http://duolane:toy@127.0.0.1:{port}",
    "HTTP_PROXY": "http://127.0.0.1:{port}",
    "ALL_PROXY": "",
    "NO_PROXY": "corp.example,localhost,127.0.0.1,::1",
    "no_proxy": "internal.local",
    "DUOLANE_LAUNCH": "stale",
    "CLAUDE_CONFIG_DIR": "/other"
  }},
  "mcpServers": {{
    "srv": {{
      "env": {{
        "ANTHROPIC_BASE_URL": "https://nested.example",
        "HTTPS_PROXY": "http://other.example:8080"
      }}
    }}
  }}
}}
"#
        );
        let (sanitized, hosts) =
            validate_and_sanitize_named_settings(valid.as_bytes(), path, port).unwrap();
        let parsed: serde_json::Value = serde_json::from_slice(&sanitized).unwrap();
        assert_eq!(parsed["model"], "opus");
        assert_eq!(parsed["env"]["FOO"], "bar");
        for key in ALL_ROUTING_KEYS {
            assert!(parsed["env"].get(key).is_none(), "{key}");
        }
        assert_eq!(
            parsed["mcpServers"]["srv"]["env"]["ANTHROPIC_BASE_URL"],
            "https://nested.example"
        );
        assert_eq!(hosts, vec!["corp.example", "internal.local"]);
        assert_eq!(
            merge_no_proxy_values(Some("shell.example"), None, &hosts, true),
            (
                "shell.example,corp.example,internal.local,localhost,127.0.0.1,::1".to_owned(),
                "shell.example,corp.example,internal.local,localhost,127.0.0.1,::1".to_owned()
            )
        );
        assert_eq!(
            merge_no_proxy_values(Some("corp.example"), None, &[], true),
            (
                "corp.example,localhost,127.0.0.1,::1".to_owned(),
                "corp.example,localhost,127.0.0.1,::1".to_owned()
            )
        );
        assert_eq!(
            merge_no_proxy_values(None, Some("internal.local"), &[], true),
            (
                "internal.local,localhost,127.0.0.1,::1".to_owned(),
                "internal.local,localhost,127.0.0.1,::1".to_owned()
            )
        );
        assert_eq!(
            merge_no_proxy_values(Some("corp.example"), None, &[], false),
            (
                "corp.example,localhost,127.0.0.1,::1".to_owned(),
                "localhost,127.0.0.1,::1".to_owned()
            )
        );

        let base_url_empty = br#"{"env":{"ANTHROPIC_BASE_URL":""}}"#;
        let err = validate_and_sanitize_named_settings(base_url_empty, path, port).unwrap_err();
        assert!(err.to_string().contains("ANTHROPIC_BASE_URL"));

        let bad_proxy = br#"{"env":{"HTTP_PROXY":"http://evil.example:3128"}}"#;
        let err = validate_and_sanitize_named_settings(bad_proxy, path, port).unwrap_err();
        assert!(err.to_string().contains("HTTP_PROXY"));
        assert!(!err.to_string().contains("evil.example"));

        let bypass_no_proxy = br#"{"env":{"no_proxy":"*.anthropic.com"}}"#;
        let err = validate_and_sanitize_named_settings(bypass_no_proxy, path, port).unwrap_err();
        assert!(err.to_string().contains("no_proxy"));
        assert!(!err.to_string().contains("*.anthropic.com"));
    }

    #[test]
    fn effective_user_settings_allows_valid_setup_with_cleanup_note_and_refuses_conflicts() {
        let port = 18766;
        let password = "toy-password";
        let label = "/tmp/home/.claude/settings.json";
        let setup_json = format!(
            r#"{{"env":{{"HTTPS_PROXY":"http://duolane:{password}@127.0.0.1:{port}","https_proxy":"http://duolane:{password}@127.0.0.1:{port}","NO_PROXY":"corp.example,localhost,127.0.0.1,::1","no_proxy":"localhost,127.0.0.1,::1"}}}}"#
        );

        let default_check = check_effective_user_settings_bytes(
            setup_json.as_bytes(),
            label,
            port,
            password,
            false,
        )
        .unwrap();
        assert!(default_check.disables_switching);
        let note = default_check.cleanup_note.unwrap();
        assert!(note.contains("duolane intercept cleanup"));
        assert!(!note.contains("CLAUDE_CONFIG_DIR"));
        assert!(!note.contains(password));

        let explicit_check =
            check_effective_user_settings_bytes(setup_json.as_bytes(), label, port, password, true)
                .unwrap();
        assert!(explicit_check.disables_switching);
        assert!(
            explicit_check
                .cleanup_note
                .unwrap()
                .contains("CLAUDE_CONFIG_DIR")
        );

        let wrong_pw =
            format!(r#"{{"env":{{"HTTPS_PROXY":"http://duolane:wrong@127.0.0.1:{port}"}}}}"#);
        let err =
            check_effective_user_settings_bytes(wrong_pw.as_bytes(), label, port, password, false)
                .unwrap_err();
        assert!(!err.to_string().contains("wrong"));

        let tagged_user = format!(
            r#"{{"env":{{"HTTPS_PROXY":"http://duolane.backup:{password}@127.0.0.1:{port}"}}}}"#
        );
        assert!(
            check_effective_user_settings_bytes(
                tagged_user.as_bytes(),
                label,
                port,
                password,
                false
            )
            .is_err()
        );

        for forbidden in [
            r#"{"env":{"HTTPS_PROXY":""}}"#,
            r#"{"env":{"ANTHROPIC_BASE_URL":""}}"#,
            r#"{"env":{"DUOLANE_LAUNCH":""}}"#,
            r#"{"env":{"CLAUDE_CONFIG_DIR":""}}"#,
            r#"{"env":{"NO_PROXY":"api.anthropic.com"}}"#,
        ] {
            assert!(
                check_effective_user_settings_bytes(
                    forbidden.as_bytes(),
                    label,
                    port,
                    password,
                    false
                )
                .is_err(),
                "{forbidden}"
            );
        }
    }

    #[test]
    fn non_user_scopes_discover_git_worktree_legacy_managed_and_label_inline_settings() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let home = root.join("home");
        let main_repo = root.join("repo");
        let worktree = root.join("wt");
        let wt_sub = worktree.join("sub");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(main_repo.join(".git/worktrees/wt")).unwrap();
        std::fs::create_dir_all(&wt_sub).unwrap();
        std::fs::write(
            worktree.join(".git"),
            format!(
                "gitdir: {}\n",
                main_repo.join(".git/worktrees/wt").display()
            ),
        )
        .unwrap();
        std::fs::write(main_repo.join(".git/worktrees/wt/commondir"), "../..\n").unwrap();

        let managed_dir = root.join("managed");
        let managed_file = managed_dir.join("managed-settings.json");
        let managed_drop_in = managed_dir.join("managed-settings.d");
        std::fs::create_dir_all(&managed_drop_in).unwrap();

        check_non_user_settings_with(&wt_sub, Some(&home), Some(&managed_file), &[]).unwrap();

        std::fs::create_dir_all(main_repo.join(".claude")).unwrap();
        std::fs::write(
            main_repo.join(".claude/settings.local.json"),
            r#"{"env":{"HTTPS_PROXY":""}}"#,
        )
        .unwrap();
        let err = check_non_user_settings_with(&wt_sub, Some(&home), Some(&managed_file), &[])
            .unwrap_err();
        assert!(err.to_string().contains("HTTPS_PROXY"));
        assert!(
            err.to_string().contains(
                &main_repo
                    .join(".claude/settings.local.json")
                    .display()
                    .to_string()
            )
        );
        std::fs::remove_file(main_repo.join(".claude/settings.local.json")).unwrap();

        std::fs::create_dir_all(wt_sub.join(".claude")).unwrap();
        std::fs::write(
            wt_sub.join(".claude/settings.local.json"),
            r#"{"env":{"NO_PROXY":""}}"#,
        )
        .unwrap();
        assert!(
            check_non_user_settings_with(&wt_sub, Some(&home), Some(&managed_file), &[]).is_err()
        );
        std::fs::remove_file(wt_sub.join(".claude/settings.local.json")).unwrap();

        std::fs::write(
            managed_drop_in.join("10-net.json"),
            r#"{"env":{"ALL_PROXY":"http://proxy.example:3128"}}"#,
        )
        .unwrap();
        let err = check_non_user_settings_with(&wt_sub, Some(&home), Some(&managed_file), &[])
            .unwrap_err();
        assert!(err.to_string().contains("ALL_PROXY"));
        assert!(err.to_string().contains("10-net.json"));
        assert!(!err.to_string().contains("proxy.example"));
        std::fs::remove_file(managed_drop_in.join("10-net.json")).unwrap();

        let inline_secret = r#"{"env":{"ANTHROPIC_BASE_URL":"https://secret.invalid"}}"#;
        let args = vec![OsString::from("--settings"), OsString::from(inline_secret)];
        let err = check_non_user_settings_with(&wt_sub, Some(&home), Some(&managed_file), &args)
            .unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("ANTHROPIC_BASE_URL"));
        assert!(msg.contains("inline --settings"));
        assert!(!msg.contains("secret.invalid"));

        let after_sep = vec![
            OsString::from("--"),
            OsString::from("--settings"),
            OsString::from(inline_secret),
        ];
        check_non_user_settings_with(&wt_sub, Some(&home), Some(&managed_file), &after_sep)
            .unwrap();

        let home_repo = root.join("home_dot");
        let home_sub = home_repo.join("proj");
        std::fs::create_dir_all(home_repo.join(".git")).unwrap();
        std::fs::create_dir_all(home_repo.join(".claude")).unwrap();
        std::fs::create_dir_all(&home_sub).unwrap();
        std::fs::write(
            home_repo.join(".claude/settings.local.json"),
            r#"{"env":{"HTTPS_PROXY":"http://bad:1"}}"#,
        )
        .unwrap();
        check_non_user_settings_with(&home_sub, Some(&home_repo), Some(&managed_file), &[])
            .unwrap();
    }
}
