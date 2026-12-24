#[path = "roster_status.rs"]
mod status;

pub(super) use status::{Account, parse};

use super::limits::{Limits, Window};
use crossterm::style::Stylize;
use std::collections::BTreeMap;
use std::io::Read;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

const STATUS_LIMIT: u64 = 64 * 1024;
const STATUS_TIMEOUT: Duration = Duration::from_secs(10);
const FIELD_CHARS: usize = 64;
const PARALLEL_QUERIES: usize = 8;

static CANCELLED: AtomicBool = AtomicBool::new(false);
static SIGNALLED: AtomicBool = AtomicBool::new(false);
static SIGNAL_LOCK: Mutex<()> = Mutex::new(());

extern "C" fn cancel_signal(_: libc::c_int) {
    SIGNALLED.store(true, Ordering::Relaxed);
    CANCELLED.store(true, Ordering::Relaxed);
}

pub(super) struct Signals {
    _lock: MutexGuard<'static, ()>,
    interrupt: libc::sigaction,
    terminate: libc::sigaction,
    hangup: libc::sigaction,
    active: bool,
}

impl Signals {
    pub(super) fn install() -> anyhow::Result<Self> {
        let lock = SIGNAL_LOCK
            .lock()
            .map_err(|_| anyhow::anyhow!("signal lock poisoned"))?;
        SIGNALLED.store(false, Ordering::Relaxed);
        CANCELLED.store(false, Ordering::Relaxed);
        unsafe {
            let mut action: libc::sigaction = std::mem::zeroed();
            action.sa_sigaction = cancel_signal as *const () as usize;
            libc::sigemptyset(&mut action.sa_mask);
            let mut interrupt = std::mem::zeroed();
            let mut terminate = std::mem::zeroed();
            let mut hangup = std::mem::zeroed();
            if libc::sigaction(libc::SIGINT, &action, &mut interrupt) != 0 {
                return Err(std::io::Error::last_os_error().into());
            }
            if libc::sigaction(libc::SIGTERM, &action, &mut terminate) != 0 {
                let error = std::io::Error::last_os_error();
                libc::sigaction(libc::SIGINT, &interrupt, std::ptr::null_mut());
                return Err(error.into());
            }
            if libc::sigaction(libc::SIGHUP, &action, &mut hangup) != 0 {
                let error = std::io::Error::last_os_error();
                libc::sigaction(libc::SIGTERM, &terminate, std::ptr::null_mut());
                libc::sigaction(libc::SIGINT, &interrupt, std::ptr::null_mut());
                return Err(error.into());
            }
            Ok(Self {
                _lock: lock,
                interrupt,
                terminate,
                hangup,
                active: true,
            })
        }
    }

    pub(super) fn cancel_flag(&self) -> &'static AtomicBool {
        &CANCELLED
    }

    pub(super) fn signalled(&self) -> bool {
        SIGNALLED.load(Ordering::Relaxed)
    }

    pub(super) fn restore(&mut self) {
        if self.active {
            unsafe {
                libc::sigaction(libc::SIGINT, &self.interrupt, std::ptr::null_mut());
                libc::sigaction(libc::SIGTERM, &self.terminate, std::ptr::null_mut());
                libc::sigaction(libc::SIGHUP, &self.hangup, std::ptr::null_mut());
            }
            self.active = false;
        }
    }
}

impl Drop for Signals {
    fn drop(&mut self) {
        self.restore();
    }
}

#[derive(Clone)]
pub(super) struct Entry {
    pub(super) name: String,
    pub(super) account: Option<Account>,
    pub(super) same_as: Option<String>,
}

pub(super) struct Table {
    pub(super) header: String,
    pub(super) rows: Vec<String>,
}

pub(super) fn clean(text: &str) -> String {
    text.chars()
        .filter(|c| {
            !c.is_control()
                && !matches!(
                    c,
                    '\u{200b}'..='\u{200f}'
                        | '\u{202a}'..='\u{202e}'
                        | '\u{2066}'..='\u{2069}'
                        | '\u{feff}'
                )
        })
        .take(FIELD_CHARS)
        .collect()
}

fn query(config: Option<&Path>, cancelled: &AtomicBool) -> Option<Account> {
    query_timed(config, cancelled, &AtomicBool::new(false))
}

pub(super) fn query_timed(
    config: Option<&Path>,
    cancelled: &AtomicBool,
    timed_out: &AtomicBool,
) -> Option<Account> {
    if cancelled.load(Ordering::Relaxed) {
        return None;
    }
    let mut child = super::claude_command(config)
        .args(["auth", "status", "--json"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .ok()?;
    let deadline = Instant::now() + STATUS_TIMEOUT;
    let pid = rustix::process::Pid::from_raw(child.id() as i32);
    let result = (|| {
        let mut stdout = child.stdout.take()?;
        rustix::fs::fcntl_setfl(&stdout, rustix::fs::OFlags::NONBLOCK).ok()?;
        let mut bytes = Vec::new();
        let mut buffer = [0; 4096];
        loop {
            if cancelled.load(Ordering::Relaxed) {
                return None;
            }
            if Instant::now() >= deadline {
                timed_out.store(true, Ordering::Relaxed);
                return None;
            }
            match stdout.read(&mut buffer) {
                Ok(0) => break,
                Ok(n) => {
                    bytes.extend_from_slice(&buffer[..n]);
                    if bytes.len() as u64 > STATUS_LIMIT {
                        return None;
                    }
                }
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(10))
                }
                Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => return None,
            }
        }
        loop {
            if cancelled.load(Ordering::Relaxed) {
                return None;
            }
            if Instant::now() >= deadline {
                timed_out.store(true, Ordering::Relaxed);
                return None;
            }
            match rustix::process::waitid(
                rustix::process::WaitId::Pid(pid?),
                rustix::process::WaitIdOptions::EXITED
                    | rustix::process::WaitIdOptions::NOHANG
                    | rustix::process::WaitIdOptions::NOWAIT,
            ) {
                Ok(Some(status)) => {
                    let account = parse(&bytes)?;
                    return (status.exit_status() == Some(if account.signed_in { 0 } else { 1 }))
                        .then_some(account);
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(10)),
                Err(_) => return None,
            }
        }
    })();
    if let Some(pid) = pid {
        let _ = rustix::process::kill_process_group(pid, rustix::process::Signal::KILL);
    }
    let _ = child.wait();
    result
}

pub(super) fn identity(account: &Account) -> Option<(String, Option<&str>)> {
    account
        .signed_in
        .then_some(account.email.as_ref())
        .flatten()
        .map(|email| (email.to_lowercase(), account.org.as_deref()))
}

pub(super) fn mark_duplicates(entries: &mut [Entry]) {
    for entry in entries.iter_mut() {
        entry.same_as = None;
    }
    for index in 1..entries.len() {
        let (earlier, rest) = entries.split_at_mut(index);
        let Some(key) = rest[0].account.as_ref().and_then(identity) else {
            continue;
        };
        rest[0].same_as = earlier
            .iter()
            .find(|entry| entry.account.as_ref().and_then(identity).as_ref() == Some(&key))
            .map(|entry| entry.name.clone());
    }
}

pub(super) fn entries(profiles: &[(String, PathBuf)]) -> anyhow::Result<Vec<Entry>> {
    let mut signals = Signals::install()?;
    let entries = collect(profiles, signals.cancel_flag());
    let signalled = signals.signalled();
    signals.restore();
    anyhow::ensure!(!signalled, "account status interrupted");
    Ok(entries)
}

pub(super) fn query_one(name: &str, config: Option<&Path>, cancelled: &AtomicBool) -> Entry {
    Entry {
        name: name.to_owned(),
        account: query(config, cancelled),
        same_as: None,
    }
}

pub(super) fn collect(profiles: &[(String, PathBuf)], cancelled: &AtomicBool) -> Vec<Entry> {
    let mut targets: Vec<(String, Option<&Path>)> = vec![("default".into(), None)];
    targets.extend(
        profiles
            .iter()
            .map(|(name, path)| (name.clone(), Some(path.as_path()))),
    );
    let mut entries = Vec::with_capacity(targets.len());
    for chunk in targets.chunks(PARALLEL_QUERIES) {
        if cancelled.load(Ordering::Relaxed) {
            break;
        }
        let accounts: Vec<Option<Account>> = std::thread::scope(|scope| {
            let handles: Vec<_> = chunk
                .iter()
                .map(|(_, config)| scope.spawn(|| query(*config, cancelled)))
                .collect();
            handles
                .into_iter()
                .map(|handle| handle.join().ok().flatten())
                .collect()
        });
        for ((name, _), account) in chunk.iter().zip(accounts) {
            entries.push(Entry {
                name: name.clone(),
                account,
                same_as: None,
            });
        }
    }
    mark_duplicates(&mut entries);
    entries
}

pub(super) fn remaining(expires: jiff::Timestamp, now: jiff::Timestamp) -> String {
    let seconds = expires.as_second().saturating_sub(now.as_second());
    match seconds {
        ..=0 => "expired".into(),
        1..3600 => "<1h left".into(),
        3600..86400 => format!("{}h left", seconds / 3600),
        _ => format!("{}d left", seconds / 86400),
    }
}

pub(crate) fn span(seconds: u64) -> String {
    match seconds {
        0..60 => "<1m".into(),
        60..3600 => format!("{}m", seconds / 60),
        3600..86400 => format!("{}h{}m", seconds / 3600, seconds % 3600 / 60),
        _ => format!("{}d{}h", seconds / 86400, seconds % 86400 / 3600),
    }
}

pub(crate) fn reset_passed(reset: u64, now: u64) -> bool {
    reset <= now
}

pub(crate) fn timestamp_reset_passed(reset: jiff::Timestamp, now: u64) -> bool {
    u64::try_from(reset.as_second())
        .ok()
        .is_none_or(|seconds| reset_passed(seconds, now))
}

pub(crate) fn percent(window: &Window, observed_at: u64, length: u64, now: u64) -> u64 {
    if window
        .resets_at
        .is_some_and(|reset| reset_passed(reset, now))
        || (window.used >= 1.0
            && window.resets_at.is_none()
            && reset_passed(observed_at.saturating_add(length), now))
    {
        return 0;
    }
    let value = (window.used * 100.0 + 1e-9).floor() as u64;
    if window.used < 1.0 {
        value.min(99)
    } else {
        value
    }
}

fn window_cell(window: Option<&Window>, observed_at: u64, length: u64, now: u64) -> String {
    let Some(window) = window else {
        return "-".into();
    };
    let used = percent(window, observed_at, length, now);
    match window.resets_at.filter(|reset| !reset_passed(*reset, now)) {
        Some(reset) => format!("{used}% {}", span(reset - now)),
        None => format!("{used}%"),
    }
}

pub(super) fn seen_cell(limits: &Limits, now: u64) -> String {
    match now.saturating_sub(limits.observed_at) {
        0..60 => "now".into(),
        age => format!(
            "{} ago",
            span(age)
                .split_inclusive(['m', 'h', 'd'])
                .next()
                .unwrap_or("")
        ),
    }
}

pub(super) fn usage<'a>(
    entries: &[Entry],
    entry: &Entry,
    limits: &'a BTreeMap<String, Limits>,
) -> Option<&'a Limits> {
    let key = entry.account.as_ref().and_then(identity);
    entries
        .iter()
        .filter(|other| {
            other.name == entry.name
                || (key.is_some() && other.account.as_ref().and_then(identity) == key)
        })
        .filter_map(|other| limits.get(&other.name))
        .max_by_key(|limits| limits.observed_at)
}

pub(super) fn totals(
    entries: &[Entry],
    limits: &BTreeMap<String, Limits>,
    now: jiff::Timestamp,
) -> (Option<u64>, Option<u64>, usize, usize) {
    let now = u64::try_from(now.as_second()).unwrap_or(0);
    let accounts: Vec<&Entry> = entries
        .iter()
        .filter(|entry| entry.same_as.is_none())
        .collect();
    let seen: Vec<&Limits> = accounts
        .iter()
        .filter_map(|entry| usage(entries, entry, limits))
        .collect();
    let average = |pick: fn(&Limits) -> Option<&Window>, length| {
        let used: Vec<u64> = seen
            .iter()
            .filter_map(|limits| {
                pick(limits).map(|window| percent(window, limits.observed_at, length, now))
            })
            .collect();
        (!used.is_empty()).then(|| used.iter().sum::<u64>() / used.len() as u64)
    };
    (
        average(|limits| limits.five_hour.as_ref(), 18_000),
        average(|limits| limits.seven_day.as_ref(), 604_800),
        seen.len(),
        accounts.len(),
    )
}

pub(super) fn total(
    entries: &[Entry],
    limits: &BTreeMap<String, Limits>,
    now: jiff::Timestamp,
) -> String {
    let (five, week, seen, count) = totals(entries, limits, now);
    let fmt = |v: Option<u64>| v.map_or_else(|| "-".to_owned(), |n| format!("{n}%"));
    format!(
        "all accounts: 5H {} used, 7D {} used ({} of {} seen by the proxy)",
        fmt(five),
        fmt(week),
        seen,
        count
    )
}

fn pad(text: &str, width: usize) -> String {
    let fill = width.saturating_sub(text.chars().count());
    format!("{text}{}", " ".repeat(fill))
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Status {
    Available,
    Limited(Option<u64>),
    Unknown,
}

pub(super) fn status_detail(limits: Option<&Limits>, now: u64) -> (Status, Option<u64>) {
    let Some(limits) = limits else {
        return (Status::Unknown, None);
    };
    let windows = [
        (limits.five_hour.as_ref(), 18_000),
        (limits.seven_day.as_ref(), 604_800),
    ];
    if windows.iter().all(|(window, _)| window.is_none()) {
        return (Status::Unknown, None);
    }
    let limited: Vec<(&Window, u64)> = windows
        .into_iter()
        .filter_map(|(window, length)| {
            window.and_then(|window| {
                let expiry = window
                    .resets_at
                    .unwrap_or_else(|| limits.observed_at.saturating_add(length));
                (window.used >= 1.0 && !reset_passed(expiry, now)).then_some((window, expiry))
            })
        })
        .collect();
    if limited.is_empty() {
        return (Status::Available, None);
    }
    let reset_at = limited
        .iter()
        .map(|(window, _)| window.resets_at)
        .collect::<Option<Vec<u64>>>()
        .and_then(|resets| resets.into_iter().max());
    let expiry = limited.iter().map(|(_, expiry)| *expiry).max();
    (Status::Limited(reset_at), expiry)
}

pub(super) fn status(limits: Option<&Limits>, now: u64) -> Status {
    status_detail(limits, now).0
}

pub(super) fn status_cell(status: Status, now: u64) -> String {
    match status {
        Status::Available => "available".into(),
        Status::Limited(Some(reset)) => format!("limited {}", span(reset.saturating_sub(now))),
        Status::Limited(None) => "limited".into(),
        Status::Unknown => "unknown".into(),
    }
}

fn paint(status: Status, cell: String) -> String {
    match status {
        Status::Available => cell.green().to_string(),
        Status::Limited(_) => cell.red().bold().to_string(),
        Status::Unknown => cell.dim().to_string(),
    }
}

fn heat(cell: String) -> String {
    let used = cell
        .split('%')
        .next()
        .and_then(|digits| digits.parse::<u64>().ok());
    match used {
        Some(90..) => cell.red().to_string(),
        Some(70..) => cell.yellow().to_string(),
        _ => cell,
    }
}

const COLUMNS: usize = 9;

pub(super) fn table(
    entries: &[Entry],
    selected: &str,
    limits: &BTreeMap<String, Limits>,
    now: jiff::Timestamp,
    color: bool,
) -> Table {
    let seconds = u64::try_from(now.as_second()).unwrap_or(0);
    let cells: Vec<[String; COLUMNS]> = entries
        .iter()
        .map(|entry| {
            let (account, plan, login) = match &entry.account {
                None => ("unknown".into(), String::new(), String::new()),
                Some(account) if !account.signed_in => {
                    ("not signed in".into(), String::new(), String::new())
                }
                Some(account) => (
                    account
                        .email
                        .as_deref()
                        .map(clean)
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| "signed in".into()),
                    account.plan.as_deref().map(clean).unwrap_or_default(),
                    account
                        .expires
                        .map(|expires| remaining(expires, now))
                        .unwrap_or_default(),
                ),
            };
            let usage = usage(entries, entry, limits);
            let state = status(usage, seconds);
            let note = entry
                .same_as
                .as_ref()
                .map(|other| format!("same account as {other}"))
                .unwrap_or_default();
            [
                entry.name.clone(),
                account,
                plan,
                login,
                status_cell(state, seconds),
                window_cell(
                    usage.and_then(|limits| limits.five_hour.as_ref()),
                    usage.map_or(0, |limits| limits.observed_at),
                    18_000,
                    seconds,
                ),
                window_cell(
                    usage.and_then(|limits| limits.seven_day.as_ref()),
                    usage.map_or(0, |limits| limits.observed_at),
                    604_800,
                    seconds,
                ),
                usage
                    .map(|limits| seen_cell(limits, seconds))
                    .unwrap_or_default(),
                note,
            ]
        })
        .collect();
    let titles = [
        "PROFILE", "ACCOUNT", "PLAN", "LOGIN", "STATUS", "5H", "7D", "SEEN", "",
    ];
    let widths: Vec<usize> = (0..COLUMNS)
        .map(|column| {
            cells
                .iter()
                .map(|row| row[column].chars().count())
                .chain([titles[column].chars().count()])
                .max()
                .unwrap_or(0)
        })
        .collect();
    let line = |marker: &str, row: [String; COLUMNS]| {
        let joined = row.join("   ");
        format!(" {marker} {}", joined.trim_end())
    };
    let header = line(
        " ",
        std::array::from_fn(|column| pad(titles[column], widths[column])),
    );
    let rows = cells
        .iter()
        .zip(entries)
        .map(|(row, entry)| {
            let chosen = entry.name == selected;
            let healthy = entry
                .account
                .as_ref()
                .is_some_and(|account| account.signed_in);
            let padded: [String; COLUMNS] =
                std::array::from_fn(|column| pad(&row[column], widths[column]));
            if !color {
                return line(if chosen { "●" } else { " " }, padded);
            }
            let state = status(usage(entries, entry, limits), seconds);
            let [
                name,
                account,
                plan,
                login,
                state_cell,
                five_hour,
                seven_day,
                seen,
                note,
            ] = padded;
            let marker = if chosen {
                "●".green().to_string()
            } else {
                " ".into()
            };
            line(
                &marker,
                [
                    if chosen {
                        name.bold().to_string()
                    } else {
                        name
                    },
                    if healthy {
                        account
                    } else {
                        account.yellow().to_string()
                    },
                    plan,
                    login.dim().to_string(),
                    paint(state, state_cell),
                    heat(five_hour),
                    heat(seven_day),
                    seen.dim().to_string(),
                    note.yellow().to_string(),
                ],
            )
        })
        .collect();
    Table {
        header: if color {
            header.dim().to_string()
        } else {
            header
        },
        rows,
    }
}

pub(super) fn signed_out(entry: &Entry) -> bool {
    entry
        .account
        .as_ref()
        .is_some_and(|account| !account.signed_in)
}

pub(super) fn same_account(entries: &[Entry], a: &str, b: &str) -> bool {
    let key = |name: &str| {
        entries
            .iter()
            .find(|entry| entry.name == name)
            .and_then(|entry| entry.account.as_ref())
            .and_then(identity)
    };
    key(a).is_some_and(|left| key(b).as_ref() == Some(&left))
}

pub(super) fn describe(entries: &[Entry], name: &str) -> (Option<String>, Option<String>) {
    let Some(entry) = entries.iter().find(|entry| entry.name == name) else {
        return (None, None);
    };
    let Some(account) = entry.account.as_ref().filter(|account| account.signed_in) else {
        return (None, None);
    };
    let summary = account
        .email
        .as_deref()
        .map(clean)
        .filter(|email| !email.is_empty())
        .map(|email| match &account.plan {
            Some(plan) => format!("{email} ({})", clean(plan)),
            None => email,
        });
    let key = identity(account);
    let twin = key.as_ref().and_then(|key| {
        entries
            .iter()
            .find(|other| {
                other.name != name
                    && other.account.as_ref().and_then(identity).as_ref() == Some(key)
            })
            .map(|other| other.name.clone())
    });
    (summary, twin)
}

#[cfg(test)]
#[path = "roster_tests.rs"]
mod tests;
