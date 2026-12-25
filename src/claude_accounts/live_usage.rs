use jiff::Timestamp;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LiveWindow {
    pub used_percent: u8,
    pub resets_at: Option<Timestamp>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LiveClaudeUsage {
    pub observed: Timestamp,
    pub five_hour: Option<LiveWindow>,
    pub seven_day: Option<LiveWindow>,
}

impl LiveClaudeUsage {
    pub fn no_limits(&self) -> bool {
        self.five_hour.is_none() && self.seven_day.is_none()
    }
}

const NO_LIMITS_BANNER: &str =
    "You are currently using your subscription to power your Claude Code usage";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LiveFailure {
    SignedOut,
    TimedOut,
    AccessDisabled,
    NotAvailable,
}

impl std::fmt::Display for LiveFailure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::SignedOut => "signed out",
            Self::TimedOut => "timed out",
            Self::AccessDisabled => "access disabled",
            Self::NotAvailable => "not available",
        })
    }
}

fn time(text: &str) -> Option<(i8, i8)> {
    let (number, pm) = if let Some(number) = text.strip_suffix("am") {
        (number, false)
    } else {
        (text.strip_suffix("pm")?, true)
    };
    let (hour, minute) = match number.split_once(':') {
        Some((hour, minute)) if minute.len() == 2 && minute.bytes().all(|b| b.is_ascii_digit()) => {
            (hour, minute.parse::<i8>().ok()?)
        }
        Some(_) => return None,
        None => (number, 0),
    };
    if hour.is_empty() || hour.len() > 2 || !hour.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let hour = hour.parse::<i8>().ok()?;
    if !(1..=12).contains(&hour) || !(0..=59).contains(&minute) {
        return None;
    }
    Some((hour % 12 + if pm { 12 } else { 0 }, minute))
}

fn window(text: &str, observed: Timestamp, weekly: bool) -> Option<LiveWindow> {
    let (percent, suffix) = text.split_once("% used")?;
    if percent.is_empty() || !percent.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let used_percent = percent.parse::<u8>().ok().filter(|n| *n <= 100)?;
    if suffix.is_empty() && (!weekly || used_percent == 100) {
        return Some(LiveWindow {
            used_percent,
            resets_at: None,
        });
    }
    let reset = suffix.strip_prefix(" · resets ")?.strip_suffix(" (UTC)")?;
    let (date, clock) = if let Some((date, clock)) = reset.split_once(" at ") {
        let (month, day) = date.split_once(' ')?;
        let month = [
            "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
        ]
        .iter()
        .position(|item| *item == month)? as i8
            + 1;
        if day.is_empty() || day.len() > 2 || !day.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        (Some((month, day.parse::<i8>().ok()?)), clock)
    } else if weekly {
        return None;
    } else {
        (None, reset)
    };
    let (hour, minute) = time(clock)?;
    let offset = jiff::tz::Offset::UTC;
    let mut day = offset.to_datetime(observed).date();
    let end = observed
        .checked_add(jiff::SignedDuration::from_secs(if weekly {
            604_800
        } else {
            18_000
        }))
        .ok()?;
    let observed_secs = u64::try_from(observed.as_second()).unwrap_or(0);
    for _ in 0..=7 {
        if date.is_none_or(|(month, number)| day.month() == month && day.day() == number) {
            let candidate = offset.to_timestamp(day.at(hour, minute, 0, 0)).ok()?;
            if !super::roster::timestamp_reset_passed(candidate, observed_secs) && candidate <= end
            {
                return Some(LiveWindow {
                    used_percent,
                    resets_at: Some(candidate),
                });
            }
        }
        day = day.tomorrow().ok()?;
    }
    None
}

pub fn parse_usage(json: &[u8], observed: Timestamp) -> Result<LiveClaudeUsage, LiveFailure> {
    let value: serde_json::Value =
        serde_json::from_slice(json).map_err(|_| LiveFailure::NotAvailable)?;
    if value.get("is_error").and_then(|v| v.as_bool()) != Some(false)
        || value.get("num_turns").and_then(|v| v.as_u64()) != Some(0)
    {
        return Err(LiveFailure::NotAvailable);
    }
    let text = value
        .get("result")
        .and_then(|v| v.as_str())
        .ok_or(LiveFailure::NotAvailable)?;
    let mut usage = LiveClaudeUsage {
        observed,
        five_hour: None,
        seven_day: None,
    };
    for line in text.lines() {
        if let Some(text) = line.strip_prefix("Current session: ") {
            if usage
                .five_hour
                .is_none_or(|current| current.resets_at.is_none())
                && let Some(parsed) = window(text, observed, false)
                && (parsed.resets_at.is_some() || usage.five_hour.is_none())
            {
                usage.five_hour = Some(parsed);
            }
        } else if let Some(text) = line.strip_prefix("Current week (all models): ") {
            usage.seven_day = usage.seven_day.or_else(|| window(text, observed, true));
        }
    }
    if !usage.no_limits() {
        return Ok(usage);
    }
    let first_non_empty = text.lines().find(|line| !line.trim().is_empty());
    let has_window_line = text
        .lines()
        .any(|line| line.contains("Current session") || line.contains("Current week"));
    if first_non_empty == Some(NO_LIMITS_BANNER) && !has_window_line {
        Ok(usage)
    } else {
        Err(LiveFailure::NotAvailable)
    }
}

pub fn run_usage(
    config: Option<&std::path::Path>,
    cancel: &std::sync::atomic::AtomicBool,
) -> Result<LiveClaudeUsage, LiveFailure> {
    run_usage_with_start(config, cancel, &|| {})
}

fn run_usage_with_start(
    config: Option<&std::path::Path>,
    cancel: &std::sync::atomic::AtomicBool,
    started: &dyn Fn(),
) -> Result<LiveClaudeUsage, LiveFailure> {
    run_usage_with_clock(config, cancel, started, std::time::Instant::now, |_, _| {
        std::thread::sleep(std::time::Duration::from_millis(10));
    })
}

fn run_usage_with_clock(
    config: Option<&std::path::Path>,
    cancel: &std::sync::atomic::AtomicBool,
    started: &dyn Fn(),
    mut now: impl FnMut() -> std::time::Instant,
    mut wait: impl FnMut(bool, u32),
) -> Result<LiveClaudeUsage, LiveFailure> {
    use std::io::Read;
    use std::os::unix::fs::DirBuilderExt;
    use std::os::unix::process::CommandExt;
    use std::process::Stdio;
    use std::sync::atomic::Ordering;
    use std::time::Duration;

    struct PrivateDir(std::path::PathBuf);
    impl Drop for PrivateDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    if cancel.load(Ordering::Relaxed) {
        return Err(LiveFailure::NotAvailable);
    }
    let path = std::env::temp_dir().join(format!("duolane-usage-{}", uuid::Uuid::new_v4()));
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&path)
        .map_err(|_| LiveFailure::NotAvailable)?;
    let mut dir = PrivateDir(path);
    dir.0 = std::fs::canonicalize(&dir.0).map_err(|_| LiveFailure::NotAvailable)?;
    let deadline = now() + Duration::from_secs(60);
    let mut child = super::claude_command(config)
        .args([
            "-p",
            "/usage",
            "--output-format",
            "json",
            "--no-session-persistence",
            "--strict-mcp-config",
            "--settings",
            "{\"disableAllHooks\":true}",
        ])
        .env_remove("CLAUDE_CODE_PROJECT_DIR_NAME")
        .env("TZ", "UTC")
        .env("LC_ALL", "en_US.UTF-8")
        .current_dir(&dir.0)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .map_err(|_| LiveFailure::NotAvailable)?;
    started();
    let pid = rustix::process::Pid::from_raw(child.id() as i32);
    let result = (|| {
        let mut stdout = child.stdout.take().ok_or(LiveFailure::NotAvailable)?;
        rustix::fs::fcntl_setfl(&stdout, rustix::fs::OFlags::NONBLOCK)
            .map_err(|_| LiveFailure::NotAvailable)?;
        let mut bytes = Vec::new();
        let mut buffer = [0; 4096];
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err(LiveFailure::NotAvailable);
            }
            if now() >= deadline {
                return Err(LiveFailure::TimedOut);
            }
            match stdout.read(&mut buffer) {
                Ok(0) => break,
                Ok(n) => {
                    if bytes.len() + n > 65536 {
                        return Err(LiveFailure::NotAvailable);
                    }
                    bytes.extend_from_slice(&buffer[..n]);
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    wait(false, child.id())
                }
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => return Err(LiveFailure::NotAvailable),
            }
        }
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err(LiveFailure::NotAvailable);
            }
            if now() >= deadline {
                return Err(LiveFailure::TimedOut);
            }
            let pid = pid.ok_or(LiveFailure::NotAvailable)?;
            match rustix::process::waitid(
                rustix::process::WaitId::Pid(pid),
                rustix::process::WaitIdOptions::EXITED
                    | rustix::process::WaitIdOptions::NOHANG
                    | rustix::process::WaitIdOptions::NOWAIT,
            ) {
                Ok(Some(status)) => {
                    if status.exit_status() != Some(0) {
                        return Err(LiveFailure::NotAvailable);
                    }
                    return parse_usage(&bytes, Timestamp::now());
                }
                Ok(None) => wait(true, child.id()),
                Err(_) => return Err(LiveFailure::NotAvailable),
            }
        }
    })();
    if let Some(pid) = pid {
        let _ = rustix::process::kill_process_group(pid, rustix::process::Signal::KILL);
    }
    let _ = child.wait();
    if let Some(home) = std::env::var_os("HOME") {
        cleanup::remove_probe_project(std::path::Path::new(&home), config, &dir.0);
    }
    result
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LiveAccount {
    pub email: String,
    pub organization: String,
}

fn status_details(
    config: Option<&std::path::Path>,
    cancel: &std::sync::atomic::AtomicBool,
) -> Result<(LiveAccount, super::roster::Account), LiveFailure> {
    use std::sync::atomic::{AtomicBool, Ordering};
    let timed_out = AtomicBool::new(false);
    let account = super::roster::query_timed(config, cancel, &timed_out).ok_or_else(|| {
        if timed_out.load(Ordering::Relaxed) {
            LiveFailure::TimedOut
        } else {
            LiveFailure::NotAvailable
        }
    })?;
    if !account.signed_in {
        return Err(LiveFailure::SignedOut);
    }
    let (email, organization) =
        super::roster::identity(&account).ok_or(LiveFailure::NotAvailable)?;
    let live = LiveAccount {
        email,
        organization: organization.ok_or(LiveFailure::NotAvailable)?.to_owned(),
    };
    Ok((live, account))
}

fn account_details(
    config: Option<&std::path::Path>,
    cancel: &std::sync::atomic::AtomicBool,
) -> Result<LiveAccount, LiveFailure> {
    status_details(config, cancel).map(|(account, _)| account)
}

fn eligibility(
    account: &super::roster::Account,
    path: &std::path::Path,
) -> Result<bool, LiveFailure> {
    let fields = [
        account.auth_method.as_deref(),
        account.api_provider.as_deref(),
        account.config_directory.as_deref(),
    ];
    if fields[0].is_some_and(|v| v != "claude.ai")
        || fields[1].is_some_and(|v| v != "firstParty")
        || fields[2].is_some_and(|v| std::ffi::OsStr::new(v) != path.as_os_str())
    {
        return Err(LiveFailure::NotAvailable);
    }
    Ok(fields.iter().all(|field| field.is_some()))
}

pub fn check_profile(
    name: &str,
    cancel: &std::sync::atomic::AtomicBool,
) -> Result<LiveAccount, LiveFailure> {
    let profile = if name == "default" {
        None
    } else {
        Some(
            super::unix::profile_expected(name, false, None, false, true)
                .map_err(|_| LiveFailure::NotAvailable)?
                .ok_or(LiveFailure::NotAvailable)?,
        )
    };
    use std::os::unix::fs::MetadataExt;
    let default_path = (name == "default")
        .then(|| {
            std::env::var_os("HOME").map(|home| std::path::PathBuf::from(home).join(".claude"))
        })
        .flatten();
    let identity = default_path
        .as_ref()
        .and_then(|p| std::fs::metadata(p).ok())
        .map(|m| (m.dev(), m.ino()));
    let account = account_details(profile.as_ref().map(|p| p.path()), cancel)?;
    if let Some(profile) = profile.as_ref() {
        profile.recheck().map_err(|_| LiveFailure::NotAvailable)?;
    } else {
        let current = default_path
            .as_ref()
            .and_then(|p| std::fs::metadata(p).ok())
            .map(|m| (m.dev(), m.ino()));
        if identity.is_none() || current != identity {
            return Err(LiveFailure::NotAvailable);
        }
    }
    Ok(account)
}

pub fn refresh_profile_for(
    name: &str,
    expected: &LiveAccount,
    cancel: &std::sync::atomic::AtomicBool,
) -> Result<LiveClaudeUsage, LiveFailure> {
    refresh_profile_for_with_start(name, expected, cancel, &|| {}).map(|(usage, _)| usage)
}

trait UsageBackend {
    type Credential;
    fn lookup(
        &self,
        path: &std::path::Path,
        default: bool,
        cancel: &std::sync::atomic::AtomicBool,
    ) -> Result<Self::Credential, super::usage_credentials::LookupError>;
    fn fetch(
        &self,
        credential: &Self::Credential,
        cancel: &std::sync::atomic::AtomicBool,
    ) -> Result<super::usage_http::HttpUsage, LiveFailure>;
    fn unchanged(
        &self,
        credential: &Self::Credential,
        cancel: &std::sync::atomic::AtomicBool,
    ) -> bool;
}

struct NativeUsage;
impl UsageBackend for NativeUsage {
    type Credential = super::usage_credentials::Credential;
    fn lookup(
        &self,
        path: &std::path::Path,
        default: bool,
        cancel: &std::sync::atomic::AtomicBool,
    ) -> Result<Self::Credential, super::usage_credentials::LookupError> {
        super::usage_credentials::lookup(path, default, cancel)
    }
    fn fetch(
        &self,
        credential: &Self::Credential,
        cancel: &std::sync::atomic::AtomicBool,
    ) -> Result<super::usage_http::HttpUsage, LiveFailure> {
        super::usage_http::fetch_usage(credential.access_token(), cancel)
    }
    fn unchanged(
        &self,
        credential: &Self::Credential,
        cancel: &std::sync::atomic::AtomicBool,
    ) -> bool {
        credential.unchanged(cancel).unwrap_or(false)
    }
}

pub fn refresh_profile_for_with_start(
    name: &str,
    expected: &LiveAccount,
    cancel: &std::sync::atomic::AtomicBool,
    started: &dyn Fn(),
) -> Result<(LiveClaudeUsage, Option<String>), LiveFailure> {
    refresh_profile_with_backend(name, expected, cancel, started, &NativeUsage)
}

fn refresh_profile_with_backend<B: UsageBackend>(
    name: &str,
    expected: &LiveAccount,
    cancel: &std::sync::atomic::AtomicBool,
    started: &dyn Fn(),
    backend: &B,
) -> Result<(LiveClaudeUsage, Option<String>), LiveFailure> {
    use super::usage_credentials::LookupError;
    use super::usage_http::HttpUsage;
    use std::sync::atomic::Ordering;
    let profile = if name == "default" {
        None
    } else {
        Some(
            super::unix::profile_expected(name, false, None, false, true)
                .map_err(|_| LiveFailure::NotAvailable)?
                .ok_or(LiveFailure::NotAvailable)?,
        )
    };
    let path = match &profile {
        Some(profile) => profile.path().to_path_buf(),
        None => {
            std::path::PathBuf::from(std::env::var_os("HOME").ok_or(LiveFailure::NotAvailable)?)
                .join(".claude")
        }
    };
    let dir = crate::account_store::store::checked_dir(&path, false)
        .map_err(|_| LiveFailure::NotAvailable)?
        .ok_or(LiveFailure::NotAvailable)?;
    let checked_identity = crate::account_store::identity::identity(&dir)
        .ok()
        .flatten()
        .ok_or(LiveFailure::NotAvailable)?;
    let config = profile.as_ref().map(|p| p.path());
    let recheck = || -> Result<(), LiveFailure> {
        if cancel.load(Ordering::Relaxed) {
            return Err(LiveFailure::NotAvailable);
        }
        if let Some(profile) = &profile {
            profile.recheck().map_err(|_| LiveFailure::NotAvailable)?;
        }
        let current = crate::account_store::store::checked_dir(&path, false)
            .map_err(|_| LiveFailure::NotAvailable)?
            .ok_or(LiveFailure::NotAvailable)?;
        if crate::account_store::identity::identity(&current)
            .ok()
            .flatten()
            .as_deref()
            != Some(checked_identity.as_str())
        {
            return Err(LiveFailure::NotAvailable);
        }
        Ok(())
    };
    let (account, status) = status_details(config, cancel).map_err(|error| match error {
        LiveFailure::SignedOut => LiveFailure::NotAvailable,
        other => other,
    })?;
    if account != *expected {
        return Err(LiveFailure::NotAvailable);
    }
    recheck()?;
    if [
        "CLAUDE_SECURESTORAGE_CONFIG_DIR",
        "CLAUDE_CODE_CUSTOM_OAUTH_URL",
        "CLAUDE_CODE_OAUTH_CLIENT_ID",
    ]
    .iter()
    .any(|key| std::env::var_os(key).is_some())
    {
        return Err(LiveFailure::NotAvailable);
    }
    let direct = eligibility(&status, &path)?;
    let confirm_account = || -> Result<(), LiveFailure> {
        let (current, status) = status_details(config, cancel).map_err(|error| match error {
            LiveFailure::SignedOut => LiveFailure::NotAvailable,
            other => other,
        })?;
        if current != *expected || eligibility(&status, &path)? != direct {
            return Err(LiveFailure::NotAvailable);
        }
        recheck()
    };
    started();
    let usage = if direct {
        match backend.lookup(&path, profile.is_none(), cancel) {
            Ok(credential) => match backend.fetch(&credential, cancel) {
                Ok(HttpUsage::Usage(usage)) => {
                    if !backend.unchanged(&credential, cancel) {
                        return Err(LiveFailure::NotAvailable);
                    }
                    Some(usage)
                }
                Ok(HttpUsage::Unauthorized | HttpUsage::Fallback) => None,
                Err(LiveFailure::AccessDisabled) => {
                    if !backend.unchanged(&credential, cancel) {
                        return Err(LiveFailure::NotAvailable);
                    }
                    confirm_account()?;
                    return Err(LiveFailure::AccessDisabled);
                }
                Err(error) => return Err(error),
            },
            Err(LookupError::Fallback) => None,
            Err(LookupError::Failure) => return Err(LiveFailure::NotAvailable),
        }
    } else {
        None
    };
    let mut usage = match usage {
        Some(usage) => usage,
        None => {
            recheck()?;
            let (current, status) = status_details(config, cancel)?;
            if current != *expected || eligibility(&status, &path)? != direct {
                return Err(LiveFailure::NotAvailable);
            }
            recheck()?;
            run_usage_with_start(config, cancel, &|| {})?
        }
    };
    confirm_account()?;
    let had_window = !usage.no_limits();
    let now_secs = u64::try_from(Timestamp::now().as_second()).unwrap_or(0);
    if usage.five_hour.is_some_and(|w| {
        w.resets_at
            .is_some_and(|reset| super::roster::timestamp_reset_passed(reset, now_secs))
    }) {
        usage.five_hour = None;
    }
    if usage.seven_day.is_some_and(|w| {
        w.resets_at
            .is_some_and(|reset| super::roster::timestamp_reset_passed(reset, now_secs))
    }) {
        usage.seven_day = None;
    }
    if (had_window && usage.no_limits()) || cancel.load(Ordering::Relaxed) {
        return Err(LiveFailure::NotAvailable);
    }
    Ok((usage, Some(checked_identity)))
}

pub fn refresh_profile(
    name: &str,
    cancel: &std::sync::atomic::AtomicBool,
) -> Result<(LiveAccount, LiveClaudeUsage), LiveFailure> {
    let account = check_profile(name, cancel)?;
    let usage = refresh_profile_for(name, &account, cancel)?;
    Ok((account, usage))
}

#[path = "live_usage_cleanup.rs"]
mod cleanup;
#[cfg(test)]
#[path = "live_usage_refresh_tests.rs"]
mod refresh_tests;
#[cfg(test)]
#[path = "live_usage_runner_tests.rs"]
mod runner_tests;
#[cfg(test)]
#[path = "live_usage_tests.rs"]
mod tests;
