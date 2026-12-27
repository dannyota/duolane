use serde_json::Value;
use std::collections::HashMap;
use std::io::Read;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, LazyLock, Mutex};
use std::time::{Duration, Instant, SystemTime};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

const MAX_OUTPUT_BYTES: usize = 64 * 1024;
const TIMEOUT: Duration = Duration::from_secs(10);
const MAX_GROUPS: usize = 8;
const MAX_BUCKETS: usize = 4;
const MAX_NAME_CELLS: usize = 32;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LiveAgyWindow {
    pub used_percent: f64,
    pub reset_at: Option<SystemTime>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LiveAgyGroup {
    pub name: String,
    pub five_hour: Option<LiveAgyWindow>,
    pub weekly: Option<LiveAgyWindow>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LiveAgyUsage {
    pub observed_at: SystemTime,
    pub groups: Vec<LiveAgyGroup>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LiveAgyFailure {
    TimedOut,
    Failed,
    OutputTooLarge,
    InvalidOutput,
    ProcessLimitReached,
}

impl LiveAgyFailure {
    pub fn reason(self) -> &'static str {
        match self {
            Self::TimedOut => "timed out",
            Self::Failed => "failed",
            Self::OutputTooLarge => "output too large",
            Self::InvalidOutput => "invalid output",
            Self::ProcessLimitReached => "process limit reached",
        }
    }
}

impl std::fmt::Display for LiveAgyFailure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.reason())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct QuotaBucket {
    pub window: String,
    pub remaining_fraction: Option<f64>,
    pub reset_at: Option<SystemTime>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct QuotaGroup {
    pub name: String,
    pub buckets: Vec<QuotaBucket>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct QuotaSnapshot {
    pub observed_at: SystemTime,
    pub groups: Vec<QuotaGroup>,
}

impl QuotaSnapshot {
    pub fn display_usage(&self) -> LiveAgyUsage {
        LiveAgyUsage {
            observed_at: self.observed_at,
            groups: self
                .groups
                .iter()
                .map(|group| {
                    let window = |name: &str| {
                        group
                            .buckets
                            .iter()
                            .find(|b| b.window == name)
                            .and_then(|b| {
                                b.remaining_fraction.map(|remaining| LiveAgyWindow {
                                    used_percent: 100.0 * (1.0 - remaining),
                                    reset_at: b.reset_at,
                                })
                            })
                    };
                    LiveAgyGroup {
                        name: crate::text::ellipsize_cells(
                            &crate::text::filter_terminal_text(&group.name),
                            MAX_NAME_CELLS,
                        ),
                        five_hour: window("5h"),
                        weekly: window("weekly"),
                    }
                })
                .collect(),
        }
    }
}

fn format_character(ch: char) -> bool {
    matches!(ch, '\u{ad}' | '\u{600}'..='\u{605}' | '\u{61c}' | '\u{6dd}' | '\u{70f}' | '\u{890}'..='\u{891}' | '\u{8e2}' | '\u{180e}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2064}' | '\u{2066}'..='\u{206f}' | '\u{feff}' | '\u{fff9}'..='\u{fffb}' | '\u{110bd}' | '\u{110cd}' | '\u{13430}'..='\u{1343f}' | '\u{1bca0}'..='\u{1bca3}' | '\u{1d173}'..='\u{1d17a}' | '\u{e0001}' | '\u{e0020}'..='\u{e007f}')
}

pub fn parse_usage(json: &[u8], observed_at: SystemTime) -> Result<QuotaSnapshot, LiveAgyFailure> {
    let value: Value = serde_json::from_slice(json).map_err(|_| LiveAgyFailure::InvalidOutput)?;
    if value.get("status").and_then(Value::as_str) != Some("SUCCESS")
        || value.get("num_turns").and_then(Value::as_u64) != Some(0)
        || value
            .get("command")
            .and_then(|command| command.get("name"))
            .is_some_and(|name| name.as_str() != Some("usage"))
    {
        return Err(LiveAgyFailure::InvalidOutput);
    }
    let raw_groups = value
        .get("command")
        .and_then(|v| v.get("data"))
        .and_then(|v| v.get("groups"))
        .and_then(Value::as_array)
        .ok_or(LiveAgyFailure::InvalidOutput)?;
    let mut groups: Vec<QuotaGroup> = Vec::new();
    for entry in raw_groups.iter().take(MAX_GROUPS) {
        let Some(name) = entry.get("name").and_then(Value::as_str) else {
            continue;
        };
        if name.is_empty()
            || name.len() > 64
            || name.chars().any(|c| c.is_control() || format_character(c))
            || groups.iter().any(|group| group.name == name)
        {
            continue;
        }
        let mut buckets: Vec<QuotaBucket> = Vec::new();
        if let Some(raw_buckets) = entry.get("buckets").and_then(Value::as_array) {
            for bucket in raw_buckets.iter().take(MAX_BUCKETS) {
                let Some(window) = bucket.get("window").and_then(Value::as_str) else {
                    continue;
                };
                if window.is_empty()
                    || window.len() > 32
                    || !window
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
                {
                    continue;
                }
                if let Some(existing) = buckets.iter_mut().find(|b| b.window == window) {
                    existing.reset_at = None;
                    continue;
                }
                let remaining_fraction = bucket
                    .get("remaining_fraction")
                    .and_then(Value::as_f64)
                    .filter(|n| n.is_finite() && (0.0..=1.0).contains(n));
                let reset_at = bucket
                    .get("reset_time")
                    .and_then(Value::as_str)
                    .and_then(|s| OffsetDateTime::parse(s, &Rfc3339).ok())
                    .and_then(|t| t.checked_to_offset(time::UtcOffset::UTC))
                    .filter(|t| (0..=9999).contains(&t.year()))
                    .filter(|t| t.unix_timestamp_nanos() != 0)
                    .and_then(|t| {
                        let delta = t - OffsetDateTime::UNIX_EPOCH;
                        if delta.is_negative() {
                            SystemTime::UNIX_EPOCH.checked_sub(delta.unsigned_abs())
                        } else {
                            SystemTime::UNIX_EPOCH.checked_add(delta.unsigned_abs())
                        }
                    });
                buckets.push(QuotaBucket {
                    window: window.to_owned(),
                    remaining_fraction,
                    reset_at,
                });
            }
        }
        groups.push(QuotaGroup {
            name: name.to_owned(),
            buckets,
        });
    }
    if groups.is_empty() {
        return Err(LiveAgyFailure::InvalidOutput);
    }
    Ok(QuotaSnapshot {
        observed_at,
        groups,
    })
}

pub(crate) fn run_usage(
    program: &Path,
    cancel: &AtomicBool,
    shutdown: &AtomicBool,
    children: &std::sync::Arc<super::children::Children>,
) -> Result<QuotaSnapshot, LiveAgyFailure> {
    run_usage_with(program, TIMEOUT, cancel, shutdown, children, Hooks::REAL)
}

struct SharedFlight {
    result: Mutex<Option<Result<QuotaSnapshot, LiveAgyFailure>>>,
    ready: Condvar,
}

static STANDALONE_FLIGHTS: LazyLock<Mutex<HashMap<PathBuf, Arc<SharedFlight>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

pub(crate) fn run_usage_standalone(program: &Path) -> Result<QuotaSnapshot, LiveAgyFailure> {
    let key = program.to_path_buf();
    let (flight, leader) = {
        let mut flights = STANDALONE_FLIGHTS.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(flight) = flights.get(&key) {
            (flight.clone(), false)
        } else {
            let flight = Arc::new(SharedFlight {
                result: Mutex::new(None),
                ready: Condvar::new(),
            });
            flights.insert(key.clone(), flight.clone());
            (flight, true)
        }
    };
    if leader {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let cancel = AtomicBool::new(false);
            let shutdown = AtomicBool::new(false);
            let children = Default::default();
            run_usage_with(program, TIMEOUT, &cancel, &shutdown, &children, Hooks::REAL)
        }))
        .unwrap_or(Err(LiveAgyFailure::Failed));
        {
            let mut slot = flight.result.lock().unwrap_or_else(|e| e.into_inner());
            *slot = Some(result);
        }
        STANDALONE_FLIGHTS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&key);
        flight.ready.notify_all();
        let slot = flight.result.lock().unwrap_or_else(|e| e.into_inner());
        return slot.clone().unwrap_or(Err(LiveAgyFailure::Failed));
    }
    let mut slot = flight.result.lock().unwrap_or_else(|e| e.into_inner());
    while slot.is_none() {
        slot = flight.ready.wait(slot).unwrap_or_else(|e| e.into_inner());
    }
    slot.clone().unwrap_or(Err(LiveAgyFailure::Failed))
}

#[derive(Clone, Copy)]
struct Hooks<'a> {
    now: &'a dyn Fn() -> Instant,
    after_setup: &'a dyn Fn(),
    before_spawn: &'a dyn Fn(),
}

impl Hooks<'_> {
    const REAL: Hooks<'static> = Hooks {
        now: &Instant::now,
        after_setup: &|| {},
        before_spawn: &|| {},
    };
}

#[cfg(test)]
fn run_usage_with_timeout(
    program: &Path,
    timeout: Duration,
    cancel: &AtomicBool,
) -> Result<QuotaSnapshot, LiveAgyFailure> {
    let shutdown = AtomicBool::new(false);
    let children = Default::default();
    run_usage_with(program, timeout, cancel, &shutdown, &children, Hooks::REAL)
}

fn run_usage_with(
    program: &Path,
    timeout: Duration,
    cancel: &AtomicBool,
    shutdown: &AtomicBool,
    children: &std::sync::Arc<super::children::Children>,
    hooks: Hooks<'_>,
) -> Result<QuotaSnapshot, LiveAgyFailure> {
    struct PrivateDir(PathBuf);
    impl Drop for PrivateDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let deadline = (hooks.now)() + timeout;
    let cancelled = || cancel.load(Ordering::Acquire) || shutdown.load(Ordering::Acquire);
    if cancelled() || !program.is_absolute() {
        return Err(LiveAgyFailure::Failed);
    }
    if (hooks.now)() >= deadline {
        return Err(LiveAgyFailure::TimedOut);
    }
    let path = std::env::temp_dir().join(format!("duolane-agy-usage-{}", uuid::Uuid::new_v4()));
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&path)
        .map_err(|_| LiveAgyFailure::Failed)?;
    let dir = PrivateDir(path);
    (hooks.after_setup)();
    if cancelled() {
        return Err(LiveAgyFailure::Failed);
    }
    if (hooks.now)() >= deadline {
        return Err(LiveAgyFailure::TimedOut);
    }
    (hooks.before_spawn)();
    let mut command = Command::new(program);
    super::apply_child_env(&mut command);
    command
        .args(["usage", "--json"])
        .current_dir(&dir.0)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = children
        .spawn(&mut command)
        .map_err(|_| LiveAgyFailure::Failed)?;
    let pid = rustix::process::Pid::from_raw(child.id() as i32);
    let result = (|| {
        let mut stdout = child.stdout().ok_or(LiveAgyFailure::Failed)?;
        rustix::fs::fcntl_setfl(&stdout, rustix::fs::OFlags::NONBLOCK)
            .map_err(|_| LiveAgyFailure::Failed)?;
        let mut bytes = Vec::new();
        let mut buffer = [0; 4096];
        loop {
            if cancelled() {
                return Err(LiveAgyFailure::Failed);
            }
            if (hooks.now)() >= deadline {
                return Err(LiveAgyFailure::TimedOut);
            }
            match stdout.read(&mut buffer) {
                Ok(0) => break,
                Ok(n) => {
                    if bytes.len() + n > MAX_OUTPUT_BYTES {
                        bytes.clear();
                        return Err(LiveAgyFailure::OutputTooLarge);
                    }
                    bytes.extend_from_slice(&buffer[..n]);
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => return Err(LiveAgyFailure::Failed),
            }
        }
        loop {
            if cancelled() {
                return Err(LiveAgyFailure::Failed);
            }
            if (hooks.now)() >= deadline {
                return Err(LiveAgyFailure::TimedOut);
            }
            let pid = pid.ok_or(LiveAgyFailure::Failed)?;
            match rustix::process::waitid(
                rustix::process::WaitId::Pid(pid),
                rustix::process::WaitIdOptions::EXITED
                    | rustix::process::WaitIdOptions::NOHANG
                    | rustix::process::WaitIdOptions::NOWAIT,
            ) {
                Ok(Some(status)) => {
                    if status.exit_status() != Some(0) {
                        return Err(LiveAgyFailure::Failed);
                    }
                    return parse_usage(&bytes, SystemTime::now());
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(10)),
                Err(_) => return Err(LiveAgyFailure::Failed),
            }
        }
    })();
    drop(child);
    result
}

#[cfg(test)]
fn proc_stat_state(stat: &str) -> Option<char> {
    stat.rsplit_once(')')?.1.trim_start().chars().next()
}

#[cfg(all(test, target_os = "linux"))]
fn is_zombie(pid: libc::pid_t) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .ok()
        .as_deref()
        .and_then(proc_stat_state)
        == Some('Z')
}

#[cfg(all(test, not(target_os = "linux")))]
fn is_zombie(_: libc::pid_t) -> bool {
    false
}

#[cfg(test)]
fn process_gone(pid: libc::pid_t) -> bool {
    let gone = unsafe { libc::kill(pid, 0) } != 0;
    gone || is_zombie(pid)
}

#[cfg(test)]
pub(crate) fn wait_process_gone(pid: libc::pid_t) -> bool {
    if pid <= 0 {
        return false;
    }
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if process_gone(pid) {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[cfg(test)]
#[path = "live_usage_tests.rs"]
mod tests;
