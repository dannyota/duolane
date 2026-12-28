use http::HeaderMap;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

const MAX_PROFILES: usize = 64;
const MAX_FILE: u64 = 64 * 1024;
const MAX_USED: f64 = 100.0;
const FILE: &str = "claude-usage.json";
const REFRESH_SECONDS: u64 = 60;

#[cfg(unix)]
mod sign_in;
#[cfg(all(test, unix))]
pub(super) use sign_in::read_signed_in;
#[cfg(unix)]
pub(crate) use sign_in::record_sign_in;
#[cfg(unix)]
use sign_in::{decode_signed_in, merge_signed_in, since_sign_in};

#[derive(Clone, Debug)]
pub(crate) struct LaunchProfile(pub(crate) Arc<str>);

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Window {
    pub(crate) used: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) resets_at: Option<u64>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Limits {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) five_hour: Option<Window>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) seven_day: Option<Window>,
    pub(crate) observed_at: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct UseStamp {
    pub(crate) at: u64,
    pub(crate) seq: u64,
}

#[derive(Serialize)]
struct DocumentWrite<'a> {
    profiles: &'a BTreeMap<String, Limits>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    used: &'a BTreeMap<String, u64>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    signed_in: &'a BTreeMap<String, u64>,
}

#[derive(Default, Deserialize)]
struct DocumentRead {
    #[serde(default)]
    profiles: BTreeMap<String, Limits>,
    #[serde(default)]
    used: serde_json::Value,
    #[cfg(unix)]
    #[serde(default)]
    signed_in: serde_json::Value,
}

#[derive(Default)]
struct State {
    profiles: BTreeMap<String, Limits>,
    window_seen: BTreeMap<String, [u64; 2]>,
    used: BTreeMap<String, UseStamp>,
    next_seq: u64,
    last_saved_newest: Option<(String, u64)>,
    loaded_used: bool,
    saved: BTreeMap<String, u64>,
}

static STATE: Mutex<State> = Mutex::new(State {
    profiles: BTreeMap::new(),
    window_seen: BTreeMap::new(),
    used: BTreeMap::new(),
    next_seq: 0,
    last_saved_newest: None,
    loaded_used: false,
    saved: BTreeMap::new(),
});
static FLUSH_LOCK: Mutex<()> = Mutex::new(());
static FLUSHING: AtomicBool = AtomicBool::new(false);

fn number(headers: &HeaderMap, name: &str) -> Option<f64> {
    let mut values = headers.get_all(name).iter();
    let (Some(value), None) = (values.next(), values.next()) else {
        return None;
    };
    value
        .to_str()
        .ok()?
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|number| number.is_finite() && *number >= 0.0)
}

fn window(headers: &HeaderMap, period: &str) -> Option<Window> {
    let used = number(
        headers,
        &format!("anthropic-ratelimit-unified-{period}-utilization"),
    )
    .filter(|used| *used <= MAX_USED)?;
    let resets_at = number(
        headers,
        &format!("anthropic-ratelimit-unified-{period}-reset"),
    )
    .filter(|seconds| *seconds <= 1e11)
    .map(|seconds| seconds.round() as u64);
    Some(Window { used, resets_at })
}

fn valid_window(window: &Window) -> bool {
    window.used.is_finite() && (0.0..=MAX_USED).contains(&window.used)
}

fn valid(name: &str, limits: &Limits) -> bool {
    super::valid_profile_tag(name)
        && limits.five_hour.as_ref().is_none_or(valid_window)
        && limits.seven_day.as_ref().is_none_or(valid_window)
}

fn merge(into: &mut BTreeMap<String, Limits>, from: BTreeMap<String, Limits>) {
    for (name, limits) in from {
        if !valid(&name, &limits) {
            continue;
        }
        match into.get(&name) {
            Some(current) if current.observed_at > limits.observed_at => {}
            _ => {
                into.insert(name, limits);
            }
        }
    }
    while into.len() > MAX_PROFILES {
        let Some(oldest) = into
            .iter()
            .min_by_key(|(_, limits)| limits.observed_at)
            .map(|(name, _)| name.clone())
        else {
            break;
        };
        into.remove(&oldest);
    }
}

fn merge_used(
    into: &mut BTreeMap<String, UseStamp>,
    from: impl IntoIterator<Item = (String, UseStamp)>,
    now: u64,
) {
    for (name, stamp) in from {
        if !super::valid_profile_tag(&name) || stamp.at > now {
            continue;
        }
        match into.get(&name) {
            Some(current)
                if current.at > stamp.at || (current.at == stamp.at && current.seq > stamp.seq) => {
            }
            _ => {
                into.insert(name, stamp);
            }
        }
    }
    while into.len() > MAX_PROFILES {
        let Some(oldest) = into
            .iter()
            .min_by_key(|(_, stamp)| (stamp.at, stamp.seq))
            .map(|(name, _)| name.clone())
        else {
            break;
        };
        into.remove(&oldest);
    }
}

fn unique_newest(used: &BTreeMap<String, UseStamp>) -> Option<(String, u64)> {
    let mut best: Option<(&str, UseStamp)> = None;
    let mut tied = false;
    for (name, &stamp) in used {
        match best {
            None => {
                best = Some((name.as_str(), stamp));
                tied = false;
            }
            Some((_, current)) => match (stamp.at, stamp.seq).cmp(&(current.at, current.seq)) {
                std::cmp::Ordering::Greater => {
                    best = Some((name.as_str(), stamp));
                    tied = false;
                }
                std::cmp::Ordering::Equal => {
                    tied = true;
                }
                std::cmp::Ordering::Less => {}
            },
        }
    }
    (!tied).then(|| best.map(|(name, stamp)| (name.to_owned(), stamp.at)))?
}

fn observe(
    observed: &mut BTreeMap<String, Limits>,
    saved: &mut BTreeMap<String, u64>,
    profile: Option<&str>,
    headers: &HeaderMap,
    now: u64,
) -> bool {
    let name = profile.unwrap_or("default");
    let five_hour = window(headers, "5h");
    let seven_day = window(headers, "7d");
    if (five_hour.is_none() && seven_day.is_none()) || !super::valid_profile_tag(name) {
        return false;
    }
    let previous = observed.get(name).copied();
    let limits = Limits {
        five_hour: five_hour.or(previous
            .and_then(|limits| limits.five_hour.filter(|window| window.resets_at.is_some()))),
        seven_day: seven_day.or(previous
            .and_then(|limits| limits.seven_day.filter(|window| window.resets_at.is_some()))),
        observed_at: now,
    };
    let changed = previous.is_none_or(|previous| {
        previous.five_hour != limits.five_hour
            || previous.seven_day != limits.seven_day
            || saved
                .get(name)
                .is_none_or(|at| now.saturating_sub(*at) >= REFRESH_SECONDS)
    });
    merge(observed, BTreeMap::from([(name.to_owned(), limits)]));
    if changed {
        saved.insert(name.to_owned(), now);
        saved.retain(|name, _| observed.contains_key(name));
    }
    changed
}

impl State {
    fn observe_response(
        &mut self,
        profile: Option<&str>,
        status: http::StatusCode,
        headers: &HeaderMap,
        now: u64,
    ) -> bool {
        self.observe_reading(profile, status.is_success(), headers, now)
    }

    fn observe_reading(
        &mut self,
        profile: Option<&str>,
        is_use: bool,
        headers: &HeaderMap,
        now: u64,
    ) -> bool {
        self.observe_window_times(profile, headers, now);
        let limits_changed = observe(&mut self.profiles, &mut self.saved, profile, headers, now);
        let used_changed = if is_use {
            self.observe_used(profile, now)
        } else {
            false
        };
        if limits_changed
            && !used_changed
            && let Some(newest) = unique_newest(&self.used)
        {
            self.last_saved_newest = Some(newest);
        }
        limits_changed || used_changed
    }

    fn observe_window_times(&mut self, profile: Option<&str>, headers: &HeaderMap, now: u64) {
        let name = profile.unwrap_or("default");
        if !super::valid_profile_tag(name) {
            return;
        }
        for (index, period) in ["5h", "7d"].into_iter().enumerate() {
            if window(headers, period).is_some() {
                self.window_seen.entry(name.to_owned()).or_default()[index] = now;
            }
        }
        while self.window_seen.len() > MAX_PROFILES {
            let Some(oldest) = self
                .window_seen
                .iter()
                .min_by_key(|(_, times)| times.iter().max())
                .map(|(name, _)| name.clone())
            else {
                break;
            };
            self.window_seen.remove(&oldest);
        }
    }

    fn observe_used(&mut self, profile: Option<&str>, now: u64) -> bool {
        let name = profile.unwrap_or("default");
        if !super::valid_profile_tag(name) {
            return false;
        }
        self.next_seq = self.next_seq.saturating_add(1);
        let stamp = UseStamp {
            at: now,
            seq: self.next_seq,
        };
        merge_used(&mut self.used, [(name.to_owned(), stamp)], now);
        let Some((newest_name, newest_at)) = unique_newest(&self.used) else {
            return false;
        };
        let should_save = match &self.last_saved_newest {
            None => true,
            Some((saved_name, saved_at)) => {
                saved_name != &newest_name || newest_at.saturating_sub(*saved_at) >= REFRESH_SECONDS
            }
        };
        if should_save {
            self.last_saved_newest = Some((newest_name, newest_at));
        }
        should_save
    }

    fn merge_loaded_used(&mut self, disk_used: BTreeMap<String, u64>, now: u64) {
        merge_used(
            &mut self.used,
            disk_used
                .into_iter()
                .map(|(name, at)| (name, UseStamp { at, seq: 0 })),
            now,
        );
        if self.last_saved_newest.is_none() {
            self.last_saved_newest = unique_newest(&self.used);
        }
    }

    #[cfg(test)]
    fn load_used_from_bytes(&mut self, bytes: &[u8], now: u64) {
        let (_, disk_used) = decode_document(bytes, now);
        self.merge_loaded_used(disk_used, now);
    }
}

pub(crate) fn select_profile(
    roster: &[String],
    saved: Option<&str>,
    used: &BTreeMap<String, UseStamp>,
) -> Option<String> {
    let has_default = roster.iter().any(|entry| entry == "default");
    let candidates = (!has_default)
        .then_some("default")
        .into_iter()
        .chain(roster.iter().map(String::as_str));
    if let Some(best) = candidates
        .clone()
        .enumerate()
        .filter_map(|(index, name)| {
            let stamp = used.get(name)?;
            Some(((stamp.at, stamp.seq, std::cmp::Reverse(index)), name))
        })
        .max_by_key(|(key, _)| *key)
        .map(|(_, name)| name.to_owned())
    {
        return Some(best);
    }
    saved
        .filter(|name| !name.is_empty() && candidates.clone().any(|entry| entry == *name))
        .map(str::to_owned)
}

pub(crate) fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

pub(crate) fn used_in_memory() -> BTreeMap<String, UseStamp> {
    STATE
        .lock()
        .map(|state| state.used.clone())
        .unwrap_or_default()
}

pub(crate) fn record(profile: Option<&str>, status: http::StatusCode, headers: &HeaderMap) {
    let changed = STATE
        .lock()
        .is_ok_and(|mut state| state.observe_response(profile, status, headers, now()));
    save(changed);
}

pub(crate) fn record_without_use(profile: Option<&str>, headers: &HeaderMap) -> bool {
    let changed = STATE
        .lock()
        .is_ok_and(|mut state| state.observe_reading(profile, false, headers, now()));
    save(changed);
    ["5h", "7d"]
        .iter()
        .any(|period| window(headers, period).is_some())
}

fn save(changed: bool) {
    if !changed || FLUSHING.swap(true, Ordering::SeqCst) {
        return;
    }
    match tokio::runtime::Handle::try_current() {
        Ok(runtime) => {
            runtime.spawn_blocking(flush);
        }
        Err(_) => flush(),
    }
}

fn flush() {
    let Ok(_guard) = FLUSH_LOCK.lock() else {
        FLUSHING.store(false, Ordering::SeqCst);
        return;
    };
    FLUSHING.store(false, Ordering::SeqCst);
    let Ok((profiles, seen, used)) = STATE.lock().map(|state| {
        let used: BTreeMap<String, u64> = state
            .used
            .iter()
            .map(|(name, stamp)| (name.clone(), stamp.at))
            .collect();
        (state.profiles.clone(), state.window_seen.clone(), used)
    }) else {
        return;
    };
    if let Err(error) = persist(profiles, &seen, used) {
        warn_not_saved(&error);
    }
}

fn warn_not_saved(error: &anyhow::Error) {
    crate::logging::create_logger("claude-usage").warn(
        "claude_usage_not_saved",
        Some(serde_json::Map::from_iter([(
            "error".to_string(),
            serde_json::Value::String(format!("{error:#}")),
        )])),
    );
}

fn decode_document(bytes: &[u8], now: u64) -> (BTreeMap<String, Limits>, BTreeMap<String, u64>) {
    let mut profiles = BTreeMap::new();
    let mut used_stamps = BTreeMap::new();
    if let Ok(document) = serde_json::from_slice::<DocumentRead>(bytes) {
        merge(&mut profiles, document.profiles);
        if let Some(map) = document.used.as_object() {
            merge_used(
                &mut used_stamps,
                map.iter().filter_map(|(name, value)| {
                    Some((
                        name.clone(),
                        UseStamp {
                            at: value.as_u64()?,
                            seq: 0,
                        },
                    ))
                }),
                now,
            );
        }
    }
    let used = used_stamps
        .into_iter()
        .map(|(name, stamp)| (name, stamp.at))
        .collect();
    (profiles, used)
}

fn decode(bytes: &[u8]) -> BTreeMap<String, Limits> {
    decode_document(bytes, 0).0
}

#[cfg(unix)]
fn persist(
    observed_profiles: BTreeMap<String, Limits>,
    seen: &BTreeMap<String, [u64; 2]>,
    observed_used: BTreeMap<String, u64>,
) -> anyhow::Result<()> {
    write_in(
        &crate::paths::state_dir(),
        observed_profiles,
        seen,
        observed_used,
        BTreeMap::new(),
        now(),
    )
}

#[cfg(all(test, unix))]
fn persist_in(
    state_dir: &std::path::Path,
    observed_profiles: BTreeMap<String, Limits>,
    observed_used: BTreeMap<String, u64>,
    now: u64,
) -> anyhow::Result<()> {
    write_in(
        state_dir,
        observed_profiles,
        &BTreeMap::new(),
        observed_used,
        BTreeMap::new(),
        now,
    )
}

#[cfg(unix)]
fn write_in(
    state_dir: &std::path::Path,
    observed_profiles: BTreeMap<String, Limits>,
    seen: &BTreeMap<String, [u64; 2]>,
    observed_used: BTreeMap<String, u64>,
    observed_signed_in: BTreeMap<String, u64>,
    now: u64,
) -> anyhow::Result<()> {
    use anyhow::Context;
    let dir = crate::account_store::store::checked_dir(state_dir, true)?
        .context("state directory unavailable")?;
    let _lock = crate::account_store::store::lock(&dir, ".claude-usage-lock", true)?;
    let bytes = crate::account_store::store::private_read(&dir, FILE, MAX_FILE)
        .ok()
        .flatten()
        .unwrap_or_default();
    let (mut profiles, disk_used) = decode_document(&bytes, now);
    let mut signed_in = decode_signed_in(&bytes, now);
    merge_signed_in(&mut signed_in, observed_signed_in, now);
    merge(
        &mut profiles,
        since_sign_in(observed_profiles, seen, &signed_in),
    );
    let profiles = since_sign_in(profiles, &BTreeMap::new(), &signed_in);
    let mut used: BTreeMap<String, UseStamp> = disk_used
        .into_iter()
        .map(|(name, at)| (name, UseStamp { at, seq: 0 }))
        .collect();
    let max_at = observed_used.values().copied().max().unwrap_or(0).max(now);
    merge_used(
        &mut used,
        observed_used
            .into_iter()
            .map(|(name, at)| (name, UseStamp { at, seq: 1 })),
        max_at,
    );
    let used_map: BTreeMap<String, u64> = used
        .into_iter()
        .map(|(name, stamp)| (name, stamp.at))
        .collect();
    let bytes = serde_json::to_vec(&DocumentWrite {
        profiles: &profiles,
        used: &used_map,
        signed_in: &signed_in,
    })?;
    crate::account_store::store::private_replace(&dir, FILE, &bytes)
}

#[cfg(not(unix))]
fn persist(
    _: BTreeMap<String, Limits>,
    _: &BTreeMap<String, [u64; 2]>,
    _: BTreeMap<String, u64>,
) -> anyhow::Result<()> {
    Ok(())
}

#[cfg(unix)]
fn read_file(state_dir: &std::path::Path) -> Option<Vec<u8>> {
    let dir = crate::account_store::store::checked_dir(state_dir, false).ok()??;
    crate::account_store::store::private_read(&dir, FILE, MAX_FILE).ok()?
}

#[cfg(unix)]
fn read_document(
    state_dir: &std::path::Path,
    now: u64,
) -> (BTreeMap<String, Limits>, BTreeMap<String, u64>) {
    let bytes = read_file(state_dir).unwrap_or_default();
    let signed_in = decode_signed_in(&bytes, now);
    let profiles = since_sign_in(decode(&bytes), &BTreeMap::new(), &signed_in);
    (profiles, signed_in)
}

#[cfg(all(test, unix))]
fn load_from_disk(state_dir: &std::path::Path) -> BTreeMap<String, Limits> {
    read_document(state_dir, now()).0
}

#[cfg(unix)]
fn read_used_from(state_dir: &std::path::Path, now: u64) -> BTreeMap<String, u64> {
    crate::account_store::store::checked_dir(state_dir, false)
        .ok()
        .flatten()
        .and_then(|dir| {
            crate::account_store::store::private_read(&dir, FILE, MAX_FILE)
                .ok()
                .flatten()
        })
        .map(|bytes| decode_document(&bytes, now).1)
        .unwrap_or_default()
}

#[cfg(unix)]
pub(crate) fn load_used() {
    if STATE.lock().is_ok_and(|state| state.loaded_used) {
        return;
    }
    let current = now();
    let disk_used = read_used_from(&crate::paths::state_dir(), current);
    if let Ok(mut state) = STATE.lock()
        && !state.loaded_used
    {
        state.loaded_used = true;
        state.merge_loaded_used(disk_used, current);
    }
}

#[cfg(not(unix))]
pub(crate) fn load_used() {}

#[cfg(unix)]
pub(crate) fn load() -> BTreeMap<String, Limits> {
    let (mut profiles, signed_in) = read_document(&crate::paths::state_dir(), now());
    if let Ok((memory, seen)) = STATE
        .lock()
        .map(|state| (state.profiles.clone(), state.window_seen.clone()))
    {
        merge(&mut profiles, since_sign_in(memory, &seen, &signed_in));
    }
    profiles
}

#[cfg(unix)]
pub(crate) fn has_recent_reading(names: &[&str], seconds: u64) -> bool {
    let current = now();
    let signed_in = read_document(&crate::paths::state_dir(), current).1;
    let Ok((memory, seen)) = STATE
        .lock()
        .map(|state| (state.profiles.clone(), state.window_seen.clone()))
    else {
        return true;
    };
    let memory = since_sign_in(memory, &seen, &signed_in);
    names.iter().any(|name| {
        memory
            .get(*name)
            .is_some_and(|limits| current.saturating_sub(limits.observed_at) < seconds)
    })
}

#[cfg(not(unix))]
pub(crate) fn load() -> BTreeMap<String, Limits> {
    STATE
        .lock()
        .map(|state| state.profiles.clone())
        .unwrap_or_default()
}

#[cfg(test)]
#[path = "limits_tests.rs"]
mod tests;
