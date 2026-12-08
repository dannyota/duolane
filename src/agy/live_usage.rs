use serde_json::Value;
use std::io::Read;
use std::os::unix::fs::DirBuilderExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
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
}

impl LiveAgyFailure {
    pub fn reason(self) -> &'static str {
        match self {
            Self::TimedOut => "timed out",
            Self::Failed => "failed",
            Self::OutputTooLarge => "output too large",
            Self::InvalidOutput => "invalid output",
        }
    }
}

impl std::fmt::Display for LiveAgyFailure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.reason())
    }
}

#[derive(Clone, Copy)]
enum WindowSlot {
    Empty,
    Seen(Option<LiveAgyWindow>),
    Duplicate,
}

impl WindowSlot {
    fn record(&mut self, value: Option<LiveAgyWindow>) {
        *self = match *self {
            Self::Empty => Self::Seen(value),
            Self::Seen(_) | Self::Duplicate => Self::Duplicate,
        };
    }

    fn finish(self) -> Option<LiveAgyWindow> {
        match self {
            Self::Seen(value) => value,
            Self::Empty | Self::Duplicate => None,
        }
    }
}

fn parse_bucket(bucket: &Value) -> Option<LiveAgyWindow> {
    let remaining = bucket.get("remaining_fraction")?.as_f64()?;
    if !remaining.is_finite() || !(0.0..=1.0).contains(&remaining) {
        return None;
    }
    let reset_text = bucket.get("reset_time")?.as_str()?;
    let reset_time = OffsetDateTime::parse(reset_text, &Rfc3339).ok()?;
    let reset_at = if reset_time.unix_timestamp() == 0 && reset_time.nanosecond() == 0 {
        None
    } else {
        Some(SystemTime::from(reset_time))
    };
    let used_percent = (100.0 * (1.0 - remaining)).clamp(0.0, 100.0);
    Some(LiveAgyWindow {
        used_percent,
        reset_at,
    })
}

pub fn parse_usage(json: &[u8], observed_at: SystemTime) -> Result<LiveAgyUsage, LiveAgyFailure> {
    let value: Value = serde_json::from_slice(json).map_err(|_| LiveAgyFailure::InvalidOutput)?;
    if value.get("status").and_then(Value::as_str) != Some("SUCCESS")
        || value.get("num_turns").and_then(Value::as_u64) != Some(0)
    {
        return Err(LiveAgyFailure::InvalidOutput);
    }
    let raw_groups = value
        .get("command")
        .and_then(|command| command.get("data"))
        .and_then(|data| data.get("groups"))
        .and_then(Value::as_array)
        .ok_or(LiveAgyFailure::InvalidOutput)?;
    let mut groups = Vec::new();
    for entry in raw_groups.iter().take(MAX_GROUPS) {
        let Some(raw_name) = entry.get("name").and_then(Value::as_str) else {
            continue;
        };
        let filtered = crate::text::filter_terminal_text(raw_name);
        if filtered.trim().is_empty() {
            continue;
        }
        let name = crate::text::ellipsize_cells(&filtered, MAX_NAME_CELLS);
        let mut five_hour = WindowSlot::Empty;
        let mut weekly = WindowSlot::Empty;
        if let Some(buckets) = entry.get("buckets").and_then(Value::as_array) {
            for bucket in buckets.iter().take(MAX_BUCKETS) {
                match bucket.get("window").and_then(Value::as_str) {
                    Some("5h") => five_hour.record(parse_bucket(bucket)),
                    Some("weekly") => weekly.record(parse_bucket(bucket)),
                    _ => {}
                }
            }
        }
        groups.push(LiveAgyGroup {
            name,
            five_hour: five_hour.finish(),
            weekly: weekly.finish(),
        });
    }
    if groups.is_empty() {
        return Err(LiveAgyFailure::InvalidOutput);
    }
    Ok(LiveAgyUsage {
        observed_at,
        groups,
    })
}

pub(crate) fn run_usage(
    program: &Path,
    cancel: &AtomicBool,
    shutdown: &AtomicBool,
    children: &super::children::Children,
) -> Result<LiveAgyUsage, LiveAgyFailure> {
    run_usage_with(program, TIMEOUT, cancel, shutdown, children, || {})
}

#[cfg(test)]
fn run_usage_with_timeout(
    program: &Path,
    timeout: Duration,
    cancel: &AtomicBool,
) -> Result<LiveAgyUsage, LiveAgyFailure> {
    let shutdown = AtomicBool::new(false);
    let children = super::children::Children::new();
    run_usage_with(program, timeout, cancel, &shutdown, &children, || {})
}

fn run_usage_with(
    program: &Path,
    timeout: Duration,
    cancel: &AtomicBool,
    shutdown: &AtomicBool,
    children: &super::children::Children,
    after_setup: impl FnOnce(),
) -> Result<LiveAgyUsage, LiveAgyFailure> {
    struct PrivateDir(PathBuf);
    impl Drop for PrivateDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let deadline = Instant::now() + timeout;
    let cancelled = || cancel.load(Ordering::Acquire) || shutdown.load(Ordering::Acquire);
    if cancelled() || !program.is_absolute() {
        return Err(LiveAgyFailure::Failed);
    }
    if Instant::now() >= deadline {
        return Err(LiveAgyFailure::TimedOut);
    }
    let path = std::env::temp_dir().join(format!("duolane-agy-usage-{}", uuid::Uuid::new_v4()));
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&path)
        .map_err(|_| LiveAgyFailure::Failed)?;
    let dir = PrivateDir(path);
    after_setup();
    if cancelled() {
        return Err(LiveAgyFailure::Failed);
    }
    if Instant::now() >= deadline {
        return Err(LiveAgyFailure::TimedOut);
    }
    let mut command = Command::new(program);
    super::apply_child_env(&mut command);
    let mut child = command
        .args(["usage", "--json"])
        .current_dir(&dir.0)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .map_err(|_| LiveAgyFailure::Failed)?;
    let child_id = child.id();
    let pid = rustix::process::Pid::from_raw(child_id as i32);
    let Some(slot) = children.insert(child_id) else {
        if let Some(pid) = pid {
            let _ = rustix::process::kill_process_group(pid, rustix::process::Signal::KILL);
        }
        let _ = child.kill();
        let _ = child.wait();
        return Err(LiveAgyFailure::Failed);
    };
    let result = (|| {
        let mut stdout = child.stdout.take().ok_or(LiveAgyFailure::Failed)?;
        rustix::fs::fcntl_setfl(&stdout, rustix::fs::OFlags::NONBLOCK)
            .map_err(|_| LiveAgyFailure::Failed)?;
        let mut bytes = Vec::new();
        let mut buffer = [0; 4096];
        loop {
            if cancelled() {
                return Err(LiveAgyFailure::Failed);
            }
            if Instant::now() >= deadline {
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
            if Instant::now() >= deadline {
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
    if let Some(pid) = pid {
        let _ = rustix::process::kill_process_group(pid, rustix::process::Signal::KILL);
    } else {
        let _ = child.kill();
    }
    loop {
        if children.poll(slot, child_id, || match child.try_wait() {
            Ok(Some(_)) => true,
            Err(error) if error.raw_os_error() == Some(libc::ECHILD) => true,
            _ => false,
        }) {
            break;
        }
        if let Some(pid) = pid {
            let _ = rustix::process::kill_process_group(pid, rustix::process::Signal::KILL);
        }
        let _ = child.kill();
        std::thread::sleep(Duration::from_millis(10));
    }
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
