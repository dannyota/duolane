use super::limits::Limits;
use std::collections::BTreeMap;

pub(crate) const STALE_SECONDS: u64 = 900;
pub(crate) const NEAR_LIMIT_PERCENT: u64 = 80;
pub(crate) const LOGIN_WARNING_SECONDS: i64 = 3 * 86_400;
pub(crate) const NO_LIMITS_STATUS: &str = "no limits reported";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Tone {
    Good,
    Warn,
    Bad,
    #[default]
    Dim,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct WindowView {
    pub(crate) percent: u64,
    pub(crate) reset: Option<String>,
    pub(crate) reset_in: Option<u64>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct ProfileState {
    pub(crate) five_hour: Option<WindowView>,
    pub(crate) seven_day: Option<WindowView>,
    pub(crate) email: Option<String>,
    pub(crate) plan: Option<String>,
    pub(crate) status: String,
    pub(crate) status_tone: Tone,
    pub(crate) limited_reset_at: Option<u64>,
    pub(crate) limited_expiry: Option<u64>,
    pub(crate) seen: Option<String>,
    pub(crate) stale: bool,
    pub(crate) limits: Option<Limits>,
    pub(crate) account: Option<String>,
    pub(crate) login: Option<(String, Tone)>,
    pub(crate) same_as: Option<String>,
    pub(crate) suggested: bool,
}

impl ProfileState {
    #[cfg(unix)]
    pub(crate) fn is_limited(&self) -> bool {
        self.status == "limited" || self.status.starts_with("limited ")
    }
}

pub(crate) fn suggestion_key(status: &str, fullest: u64, index: usize) -> Option<(u8, u64, usize)> {
    match status {
        "available" => Some((0, fullest, index)),
        NO_LIMITS_STATUS => Some((1, 0, index)),
        "near limit" => Some((2, fullest, index)),
        _ => None,
    }
}

#[cfg(unix)]
pub(crate) fn state_for_limits(limits: Option<&Limits>, now: u64) -> ProfileState {
    unix::state_for_limits(limits, now)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Totals {
    pub(crate) five_hour: Option<u64>,
    pub(crate) seven_day: Option<u64>,
    pub(crate) seen: usize,
    pub(crate) count: usize,
}

#[derive(Clone, Default)]
pub(crate) struct Roster {
    #[cfg(unix)]
    entries: Vec<super::roster::Entry>,
    #[cfg(unix)]
    identities: BTreeMap<String, String>,
    #[cfg(unix)]
    recorded: BTreeMap<String, String>,
    #[cfg(unix)]
    verified: BTreeMap<String, super::live_usage::LiveAccount>,
}

#[cfg(not(unix))]
impl Roster {
    pub(crate) fn unknown(_: &[String]) -> Self {
        Self {}
    }

    pub(crate) fn aligned(&self, _: &[String]) -> Self {
        Self {}
    }

    pub(crate) fn aligned_identities(&self, _: &[String], _: &BTreeMap<String, String>) -> Self {
        Self {}
    }

    pub(crate) fn states(&self, _: &BTreeMap<String, Limits>, _: u64) -> Vec<ProfileState> {
        Vec::new()
    }

    pub(crate) fn recorded_login(&self, _: &str, _: Option<&String>) -> Option<(String, bool)> {
        None
    }

    pub(crate) fn totals(&self, _: &BTreeMap<String, Limits>, _: u64) -> Totals {
        Totals::default()
    }
}

#[cfg(unix)]
mod unix {
    use super::super::live_usage::LiveAccount;
    use super::super::roster::{self, Entry, Status};
    use super::*;

    fn record(entries: &[Entry]) -> BTreeMap<String, String> {
        let digest = |entry: &Entry| roster::recorded_login(entry.account.as_ref());
        let pairs = entries.iter().map(|e| (e.name.clone(), digest(e)));
        pairs.collect()
    }

    fn timestamp(now: u64) -> jiff::Timestamp {
        i64::try_from(now)
            .ok()
            .and_then(|seconds| jiff::Timestamp::from_second(seconds).ok())
            .unwrap_or(jiff::Timestamp::UNIX_EPOCH)
    }

    fn login_usable(entry: &Entry, now: jiff::Timestamp) -> bool {
        entry.account.as_ref().is_none_or(|account| {
            account.signed_in && account.expires.is_none_or(|expires| expires > now)
        })
    }

    fn window_view(
        limits: Option<&Limits>,
        pick: fn(&Limits) -> Option<&super::super::limits::Window>,
        length: u64,
        now: u64,
    ) -> Option<WindowView> {
        let limits = limits?;
        let window = pick(limits)?;
        let reset_in = window
            .resets_at
            .filter(|reset| !roster::reset_passed(*reset, now))
            .map(|reset| reset - now);
        Some(WindowView {
            percent: roster::percent(window, limits.observed_at, length, now),
            reset: reset_in.map(roster::span),
            reset_in,
        })
    }

    fn no_limits(limits: &Limits) -> bool {
        limits.five_hour.is_none() && limits.seven_day.is_none()
    }

    fn status_view(status: Status, limits: Option<&Limits>, now: u64) -> (String, Tone) {
        let fresh = limits.filter(|limits| now.saturating_sub(limits.observed_at) < STALE_SECONDS);
        match status {
            Status::Available
                if fresh
                    .and_then(|limits| fuller_window(limits, now))
                    .is_some_and(|used| used >= NEAR_LIMIT_PERCENT) =>
            {
                ("near limit".into(), Tone::Warn)
            }
            Status::Available => (roster::status_cell(status, now), Tone::Good),
            Status::Limited(_) => (roster::status_cell(status, now), Tone::Bad),
            Status::Unknown => (roster::status_cell(status, now), Tone::Dim),
        }
    }

    fn verified_status_view(status: Status, limits: &Limits, now: u64) -> (String, Tone) {
        if status == Status::Unknown
            && now.saturating_sub(limits.observed_at) < STALE_SECONDS
            && no_limits(limits)
        {
            (NO_LIMITS_STATUS.into(), Tone::Dim)
        } else {
            status_view(status, Some(limits), now)
        }
    }

    fn mark_suggested(entries: &[Entry], states: &mut [ProfileState], now: u64) {
        for state in states.iter_mut() {
            state.suggested = false;
        }
        if entries.len() < 2 {
            return;
        }
        let time = timestamp(now);
        let chosen = entries
            .iter()
            .zip(states.iter())
            .enumerate()
            .filter(|(_, (entry, state))| {
                entry.same_as.is_none() && login_usable(entry, time) && !state.stale
            })
            .filter_map(|(index, (_, state))| {
                let limits = state.limits.as_ref()?;
                let fullest = fuller_window(limits, now);
                let fullest = if state.status == NO_LIMITS_STATUS {
                    fullest.unwrap_or_default()
                } else {
                    fullest?
                };
                suggestion_key(&state.status, fullest, index)
            })
            .min()
            .map(|(_, _, index)| index);
        if let Some(index) = chosen {
            states[index].suggested = true;
        }
    }

    fn fuller_window(limits: &Limits, now: u64) -> Option<u64> {
        [
            (limits.five_hour.as_ref(), 18_000),
            (limits.seven_day.as_ref(), 604_800),
        ]
        .into_iter()
        .filter_map(|(window, length)| {
            window.map(|window| roster::percent(window, limits.observed_at, length, now))
        })
        .max()
    }

    pub(super) fn state_for_limits(limits: Option<&Limits>, now: u64) -> ProfileState {
        let (status, limited_expiry) = roster::status_detail(limits, now);
        let limited_reset_at = match status {
            Status::Limited(reset) => reset,
            _ => None,
        };
        let (status, status_tone) = status_view(status, limits, now);
        ProfileState {
            five_hour: window_view(limits, |l| l.five_hour.as_ref(), 18_000, now),
            seven_day: window_view(limits, |l| l.seven_day.as_ref(), 604_800, now),
            status,
            status_tone,
            limited_reset_at,
            limited_expiry,
            seen: limits.map(|limits| roster::seen_cell(limits, now)),
            stale: limits
                .is_some_and(|limits| now.saturating_sub(limits.observed_at) >= STALE_SECONDS),
            limits: limits.copied(),
            ..Default::default()
        }
    }

    impl Roster {
        pub(crate) fn name(&self, index: usize) -> Option<&str> {
            self.entries.get(index).map(|entry| entry.name.as_str())
        }

        pub(crate) fn same_account(&self, a: &str, b: &str) -> bool {
            roster::same_account(&self.entries, a, b)
        }

        pub(crate) fn has_identity(&self, name: &str) -> bool {
            self.entries
                .iter()
                .find(|entry| entry.name == name)
                .and_then(|entry| entry.account.as_ref())
                .and_then(roster::identity)
                .is_some()
        }

        pub(crate) fn recorded_login(
            &self,
            name: &str,
            identity: Option<&String>,
        ) -> Option<(String, bool)> {
            let checked = identity.is_some() && self.identities.get(name) == identity;
            let recorded = self.recorded.get(name).filter(|_| checked)?;
            let entry = self.entries.iter().find(|entry| entry.name == name)?;
            let shown = roster::recorded_login(entry.account.as_ref());
            Some((recorded.clone(), shown == *recorded))
        }

        fn link_accounts(&mut self) {
            let accounts = self.live_accounts();
            let known = |name: &str| accounts.get(name).and_then(Option::as_ref);
            for index in 0..self.entries.len() {
                let (earlier, rest) = self.entries.split_at_mut(index);
                rest[0].same_as = known(&rest[0].name).and_then(|account| {
                    let twin = earlier.iter().find(|e| known(&e.name) == Some(account))?;
                    Some(twin.name.clone())
                });
            }
        }

        pub(crate) fn unknown(names: &[String]) -> Self {
            Self {
                entries: names
                    .iter()
                    .map(|name| Entry {
                        name: name.clone(),
                        account: None,
                        same_as: None,
                    })
                    .collect(),
                ..Default::default()
            }
        }

        pub(crate) fn check(
            profiles: &[(String, std::path::PathBuf)],
            cancelled: &std::sync::atomic::AtomicBool,
        ) -> Option<Self> {
            let read_ids = || {
                let mut ids = BTreeMap::new();
                if let Some(id) = super::super::identity::default_identity() {
                    ids.insert("default".to_owned(), id);
                }
                for (name, path) in profiles {
                    if let Ok(Some(dir)) = crate::account_store::store::checked_dir(path, false)
                        && let Ok(Some(id)) = crate::account_store::identity::identity(&dir)
                    {
                        ids.insert(name.clone(), id);
                    }
                }
                ids
            };
            let mut identities = read_ids();
            let entries = roster::collect(profiles, cancelled);
            let after = read_ids();
            identities.retain(|name, id| after.get(name) == Some(id));
            (!cancelled.load(std::sync::atomic::Ordering::Relaxed)).then_some(Self {
                recorded: record(&entries),
                entries,
                identities,
                ..Default::default()
            })
        }

        pub(crate) fn check_profile(
            name: &str,
            path: Option<&std::path::Path>,
            cancelled: &std::sync::atomic::AtomicBool,
        ) -> Option<Self> {
            let read_id = || match path {
                None => super::super::identity::default_identity(),
                Some(path) => crate::account_store::store::checked_dir(path, false)
                    .ok()
                    .flatten()
                    .and_then(|dir| {
                        crate::account_store::identity::identity(&dir)
                            .ok()
                            .flatten()
                    }),
            };
            let before = read_id();
            let entry = roster::query_one(name, path, cancelled);
            let after = read_id();
            let mut identities = BTreeMap::new();
            if let Some(id) = before.filter(|id| after.as_ref() == Some(id)) {
                identities.insert(name.to_owned(), id);
            }
            (!cancelled.load(std::sync::atomic::Ordering::Relaxed)).then_some(Self {
                recorded: record(std::slice::from_ref(&entry)),
                entries: vec![entry],
                identities,
                ..Default::default()
            })
        }

        pub(crate) fn merge_profile(&mut self, name: &str, update: Self) {
            let entry = update
                .entries
                .into_iter()
                .find(|entry| entry.name == name)
                .unwrap_or(Entry {
                    name: name.to_owned(),
                    account: None,
                    same_as: None,
                });
            if let Some(existing) = self.entries.iter_mut().find(|entry| entry.name == name) {
                *existing = entry;
            } else {
                self.entries.push(entry);
            }
            if let Some(id) = update.identities.get(name) {
                self.identities.insert(name.to_owned(), id.clone());
            } else {
                self.identities.remove(name);
            }
            if let Some(recorded) = update.recorded.get(name) {
                self.recorded.insert(name.to_owned(), recorded.clone());
            } else {
                self.recorded.remove(name);
            }
            self.verified.remove(name);
            self.verified.extend(update.verified);
            self.link_accounts();
        }

        pub(crate) fn retain_failed(&mut self, previous: &Self) {
            let mut accounts = previous.live_accounts();
            for entry in &mut self.entries {
                let identity = self.identities.get(&entry.name);
                if identity.is_none() || previous.identities.get(&entry.name) != identity {
                    continue;
                }
                let unnamed =
                    |account: &roster::Account| account.signed_in && account.email.is_none();
                let old = previous.entries.iter().find(|old| old.name == entry.name);
                if let Some(old) = old.filter(|old| old.account.is_some())
                    && entry.account.as_ref().is_none_or(unnamed)
                {
                    entry.account = old.account.clone();
                }
                if let Some(account) = accounts.remove(&entry.name).flatten() {
                    self.verified.insert(entry.name.clone(), account);
                }
            }
            self.link_accounts();
        }

        pub(crate) fn aligned(&self, names: &[String]) -> Self {
            let entries = names
                .iter()
                .map(|name| Entry {
                    name: name.clone(),
                    account: self
                        .entries
                        .iter()
                        .find(|entry| entry.name == *name)
                        .and_then(|entry| entry.account.clone()),
                    same_as: None,
                })
                .collect();
            let mut result = Self {
                entries,
                identities: self.identities.clone(),
                recorded: self.recorded.clone(),
                verified: self.verified.clone(),
            };
            result.link_accounts();
            result
        }

        pub(crate) fn aligned_identities(
            &self,
            names: &[String],
            identities: &BTreeMap<String, String>,
        ) -> Self {
            let mut result = self.aligned(names);
            for entry in &mut result.entries {
                if self
                    .identities
                    .get(&entry.name)
                    .is_none_or(|id| identities.get(&entry.name) != Some(id))
                {
                    entry.account = None;
                }
            }
            result.link_accounts();
            result
        }

        #[cfg(test)]
        pub(crate) fn from_status(profiles: &[(&str, &str)]) -> Self {
            let mut entries: Vec<Entry> = profiles
                .iter()
                .map(|(name, json)| Entry {
                    name: (*name).to_owned(),
                    account: roster::parse(json.as_bytes()),
                    same_as: None,
                })
                .collect();
            roster::mark_duplicates(&mut entries);
            let identities = profiles
                .iter()
                .map(|(name, _)| {
                    (
                        (*name).to_owned(),
                        if *name == "default" {
                            "default".to_owned()
                        } else {
                            "test".to_owned()
                        },
                    )
                })
                .collect();
            Self {
                recorded: record(&entries),
                entries,
                identities,
                ..Default::default()
            }
        }

        pub(crate) fn states(
            &self,
            limits: &BTreeMap<String, Limits>,
            now: u64,
        ) -> Vec<ProfileState> {
            let time = timestamp(now);
            let mut states: Vec<ProfileState> = self
                .entries
                .iter()
                .map(|entry| {
                    let usage = roster::usage(&self.entries, entry, limits);
                    let mut email = None;
                    let mut plan = None;
                    let (account, login) = match &entry.account {
                        None => (None, None),
                        Some(account) if !account.signed_in => {
                            (None, Some(("not signed in".to_owned(), Tone::Bad)))
                        }
                        Some(account) => {
                            let address = account
                                .email
                                .as_deref()
                                .map(crate::account_store::clean)
                                .filter(|email| !email.is_empty())
                                .unwrap_or_else(|| "signed in".into());
                            email = Some(address.clone());
                            plan = account
                                .plan
                                .as_deref()
                                .map(crate::account_store::clean)
                                .filter(|plan| !plan.is_empty());
                            let login = account.expires.map(|expires| {
                                let left = expires.as_second().saturating_sub(time.as_second());
                                let tone = if left <= 0 {
                                    Tone::Bad
                                } else if left < LOGIN_WARNING_SECONDS {
                                    Tone::Warn
                                } else {
                                    Tone::Dim
                                };
                                (roster::remaining(expires, time), tone)
                            });
                            (
                                Some(match &plan {
                                    Some(plan) => format!("{address} ({plan})"),
                                    None => address,
                                }),
                                login,
                            )
                        }
                    };
                    let mut state = state_for_limits(usage, now);
                    state.email = email;
                    state.plan = plan;
                    state.account = account;
                    state.login = login;
                    state.same_as = entry.same_as.clone();
                    state
                })
                .collect();
            mark_suggested(&self.entries, &mut states, now);
            states
        }

        pub(crate) fn live_accounts(&self) -> BTreeMap<String, Option<LiveAccount>> {
            self.entries
                .iter()
                .filter_map(|entry| {
                    let account = entry.account.as_ref()?;
                    let identity = if account.signed_in {
                        let (email, organization) = roster::identity(account)?;
                        let known = self.verified.get(&entry.name);
                        let known = known.filter(|account| account.email == email);
                        let known = known.map(|account| account.organization.as_str());
                        let organization = organization.or(known)?.to_owned();
                        Some(LiveAccount {
                            email,
                            organization,
                        })
                    } else {
                        None
                    };
                    Some((entry.name.clone(), identity))
                })
                .collect()
        }

        pub(crate) fn collapsed_verified<'a>(
            &self,
            values: &'a BTreeMap<String, (LiveAccount, Limits)>,
        ) -> (Vec<(&'a LiveAccount, usize, &'a Limits)>, usize) {
            let mut distinct: Vec<(&LiveAccount, usize, &Limits)> = Vec::new();
            let mut matched = 0usize;
            for (index, entry) in self.entries.iter().enumerate() {
                if let Some((account, limits)) = values.get(&entry.name) {
                    matched += 1;
                    if let Some((_, existing_index, existing)) =
                        distinct.iter_mut().find(|(other, _, _)| *other == account)
                    {
                        if limits.observed_at > existing.observed_at {
                            *existing_index = index;
                            *existing = limits;
                        }
                    } else {
                        distinct.push((account, index, limits));
                    }
                }
            }
            (distinct, matched)
        }

        pub(crate) fn verified_states(
            &self,
            values: &BTreeMap<String, (LiveAccount, Limits)>,
            now: u64,
        ) -> Vec<ProfileState> {
            let mut states = self.states(&BTreeMap::new(), now);
            for (entry, state) in self.entries.iter().zip(&mut states) {
                let Some((_, limits)) = values.get(&entry.name) else {
                    continue;
                };
                let (status, limited_expiry) = roster::status_detail(Some(limits), now);
                state.five_hour = window_view(Some(limits), |l| l.five_hour.as_ref(), 18_000, now);
                state.seven_day = window_view(Some(limits), |l| l.seven_day.as_ref(), 604_800, now);
                (state.status, state.status_tone) = verified_status_view(status, limits, now);
                state.limited_reset_at = match status {
                    Status::Limited(reset) => reset,
                    _ => None,
                };
                state.limited_expiry = limited_expiry;
                state.seen = Some(roster::seen_cell(limits, now));
                state.stale = now.saturating_sub(limits.observed_at) >= STALE_SECONDS;
                state.limits = Some(*limits);
            }
            mark_suggested(&self.entries, &mut states, now);
            states
        }

        pub(crate) fn verified_totals(
            &self,
            values: &BTreeMap<String, (LiveAccount, Limits)>,
            now: u64,
        ) -> Totals {
            let (distinct, matched) = self.collapsed_verified(values);
            let with_windows: Vec<&Limits> = distinct
                .iter()
                .map(|(_, _, limits)| *limits)
                .filter(|limits| !no_limits(limits))
                .collect();
            let average = |pick: fn(&Limits) -> Option<&super::super::limits::Window>, length| {
                let used: Vec<u64> = with_windows
                    .iter()
                    .filter_map(|limits| {
                        pick(limits)
                            .map(|window| roster::percent(window, limits.observed_at, length, now))
                    })
                    .collect();
                (!used.is_empty()).then(|| used.iter().sum::<u64>() / used.len() as u64)
            };
            Totals {
                five_hour: average(|l| l.five_hour.as_ref(), 18_000),
                seven_day: average(|l| l.seven_day.as_ref(), 604_800),
                seen: with_windows.len(),
                count: self.entries.len() - matched + distinct.len(),
            }
        }

        #[cfg(test)]
        pub(crate) fn verified_total(
            &self,
            values: &BTreeMap<String, (LiveAccount, Limits)>,
            now: u64,
        ) -> String {
            let t = self.verified_totals(values, now);
            let fmt = |v: Option<u64>| v.map_or_else(|| "-".to_owned(), |n| format!("{n}%"));
            format!(
                "all accounts: 5H {} used, 7D {} used ({} of {} with fresh usage)",
                fmt(t.five_hour),
                fmt(t.seven_day),
                t.seen,
                t.count
            )
        }

        pub(crate) fn totals(&self, limits: &BTreeMap<String, Limits>, now: u64) -> Totals {
            let (five_hour, seven_day, seen, count) =
                roster::totals(&self.entries, limits, timestamp(now));
            Totals {
                five_hour,
                seven_day,
                seen,
                count,
            }
        }

        #[cfg(test)]
        pub(crate) fn total(&self, limits: &BTreeMap<String, Limits>, now: u64) -> String {
            roster::total(&self.entries, limits, timestamp(now))
        }
    }
}

#[cfg(all(test, unix))]
#[path = "profile_state_tests.rs"]
mod tests;
