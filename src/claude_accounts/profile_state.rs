use super::limits::Limits;
use std::collections::BTreeMap;

pub(crate) const STALE_SECONDS: u64 = 900;
pub(crate) const NEAR_LIMIT_PERCENT: u64 = 80;
pub(crate) const LOGIN_WARNING_SECONDS: i64 = 3 * 86_400;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Tone {
    Good,
    Warn,
    Bad,
    #[default]
    Dim,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct WindowView {
    pub(crate) percent: u64,
    pub(crate) reset: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct ProfileState {
    pub(crate) five_hour: Option<WindowView>,
    pub(crate) seven_day: Option<WindowView>,
    pub(crate) email: Option<String>,
    pub(crate) plan: Option<String>,
    pub(crate) status: String,
    pub(crate) status_tone: Tone,
    pub(crate) seen: Option<String>,
    pub(crate) stale: bool,
    pub(crate) limits: Option<Limits>,
    pub(crate) account: Option<String>,
    pub(crate) login: Option<(String, Tone)>,
    pub(crate) same_as: Option<String>,
    pub(crate) suggested: bool,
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

    pub(crate) fn totals(&self, _: &BTreeMap<String, Limits>, _: u64) -> Totals {
        Totals::default()
    }
}

#[cfg(unix)]
mod unix {
    use super::super::roster::{self, Entry, Status};
    use super::*;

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
        Some(WindowView {
            percent: roster::percent(window, limits.observed_at, length, now),
            reset: window
                .resets_at
                .filter(|reset| *reset > now)
                .map(|reset| roster::span(reset - now)),
        })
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

    #[cfg(test)]
    #[test]
    fn recreated_profile_does_not_reuse_cached_account() {
        let mut roster =
            Roster::from_status(&[("backup", r#"{"loggedIn":true,"email":"old@example.com"}"#)]);
        roster.identities.insert("backup".into(), "old".into());
        let names = vec!["backup".into()];
        let current = BTreeMap::from([("backup".into(), "new".into())]);
        let state = roster
            .aligned_identities(&names, &current)
            .states(&BTreeMap::new(), 0);
        assert!(state[0].account.is_none());
        let current = BTreeMap::from([("backup".into(), "old".into())]);
        let state = roster
            .aligned_identities(&names, &current)
            .states(&BTreeMap::new(), 0);
        assert!(state[0].account.is_some());
    }

    impl Roster {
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
                identities: BTreeMap::new(),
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
                    if let Ok(Some(dir)) = super::super::store::checked_dir(path, false)
                        && let Ok(Some(id)) = super::super::identity::identity(&dir)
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
                entries,
                identities,
            })
        }

        pub(crate) fn retain_failed(&mut self, previous: &Self) {
            for entry in &mut self.entries {
                if entry.account.as_ref().is_none_or(|account| {
                    account.signed_in
                        && roster::identity(account).is_none_or(|(_, org)| org.is_none())
                }) {
                    entry.account = self
                        .identities
                        .get(&entry.name)
                        .filter(|id| previous.identities.get(&entry.name) == Some(*id))
                        .and_then(|_| previous.entries.iter().find(|old| old.name == entry.name))
                        .and_then(|old| old.account.clone());
                }
            }
            roster::mark_duplicates(&mut self.entries);
        }

        pub(crate) fn aligned(&self, names: &[String]) -> Self {
            let mut entries: Vec<Entry> = names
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
            roster::mark_duplicates(&mut entries);
            Self {
                entries,
                identities: self.identities.clone(),
            }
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
            roster::mark_duplicates(&mut result.entries);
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
                entries,
                identities,
            }
        }

        fn suggested(&self, limits: &BTreeMap<String, Limits>, now: u64) -> Option<usize> {
            if self.entries.len() < 2 {
                return None;
            }
            let time = timestamp(now);
            self.entries
                .iter()
                .enumerate()
                .filter(|(_, entry)| entry.same_as.is_none() && login_usable(entry, time))
                .filter_map(|(index, entry)| {
                    let usage = roster::usage(&self.entries, entry, limits)?;
                    (roster::status(Some(usage), now) == Status::Available)
                        .then(|| fuller_window(usage, now))
                        .flatten()
                        .map(|used| (used, index))
                })
                .min()
                .map(|(_, index)| index)
        }

        pub(crate) fn states(
            &self,
            limits: &BTreeMap<String, Limits>,
            now: u64,
        ) -> Vec<ProfileState> {
            let time = timestamp(now);
            let suggested = self.suggested(limits, now);
            self.entries
                .iter()
                .enumerate()
                .map(|(index, entry)| {
                    let usage = roster::usage(&self.entries, entry, limits);
                    let status = roster::status(usage, now);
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
                                .map(roster::clean)
                                .filter(|email| !email.is_empty())
                                .unwrap_or_else(|| "signed in".into());
                            email = Some(address.clone());
                            plan = account
                                .plan
                                .as_deref()
                                .map(roster::clean)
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
                    let (status, status_tone) = status_view(status, usage, now);
                    ProfileState {
                        five_hour: window_view(usage, |l| l.five_hour.as_ref(), 18_000, now),
                        seven_day: window_view(usage, |l| l.seven_day.as_ref(), 604_800, now),
                        email,
                        plan,
                        status,
                        status_tone,
                        seen: usage.map(|limits| roster::seen_cell(limits, now)),
                        stale: usage.is_some_and(|limits| {
                            now.saturating_sub(limits.observed_at) >= STALE_SECONDS
                        }),
                        limits: usage.copied(),
                        account,
                        login,
                        same_as: entry.same_as.clone(),
                        suggested: suggested == Some(index),
                    }
                })
                .collect()
        }

        pub(crate) fn live_accounts(
            &self,
        ) -> BTreeMap<String, Option<super::super::live_usage::LiveAccount>> {
            self.entries
                .iter()
                .filter_map(|entry| {
                    let account = entry.account.as_ref()?;
                    let identity = if account.signed_in {
                        let (email, organization) = roster::identity(account)?;
                        Some(super::super::live_usage::LiveAccount {
                            email,
                            organization: organization?.to_owned(),
                        })
                    } else {
                        None
                    };
                    Some((entry.name.clone(), identity))
                })
                .collect()
        }

        pub(crate) fn verified_states(
            &self,
            values: &BTreeMap<String, (super::super::live_usage::LiveAccount, Limits)>,
            now: u64,
        ) -> Vec<ProfileState> {
            let mut states = self.states(&BTreeMap::new(), now);
            let mut suggestion = None;
            for (entry, state) in self.entries.iter().zip(&mut states) {
                state.suggested = false;
                let Some((_, limits)) = values.get(&entry.name) else {
                    continue;
                };
                let status = roster::live_status(Some(limits), now);
                state.five_hour = window_view(Some(limits), |l| l.five_hour.as_ref(), 18_000, now);
                state.seven_day = window_view(Some(limits), |l| l.seven_day.as_ref(), 604_800, now);
                (state.status, state.status_tone) = status_view(status, Some(limits), now);
                state.seen = Some(roster::seen_cell(limits, now));
                state.stale = now.saturating_sub(limits.observed_at) >= STALE_SECONDS;
                state.limits = Some(*limits);
                if state.same_as.is_none()
                    && status == Status::Available
                    && login_usable(entry, timestamp(now))
                    && let Some(used) = fuller_window(limits, now)
                    && suggestion.as_ref().is_none_or(|(best, _)| used < *best)
                {
                    suggestion = Some((used, entry.name.as_str()));
                }
            }
            if self.entries.len() >= 2
                && let Some((_, name)) = suggestion
                && let Some(index) = self.entries.iter().position(|entry| entry.name == name)
            {
                states[index].suggested = true;
            }
            states
        }

        pub(crate) fn verified_totals(
            &self,
            values: &BTreeMap<String, (super::super::live_usage::LiveAccount, Limits)>,
            now: u64,
        ) -> Totals {
            let mut distinct: Vec<(&super::super::live_usage::LiveAccount, &Limits)> = Vec::new();
            for entry in &self.entries {
                if let Some((account, limits)) = values.get(&entry.name) {
                    if let Some((_, existing)) =
                        distinct.iter_mut().find(|(other, _)| *other == account)
                    {
                        if limits.observed_at > existing.observed_at {
                            *existing = limits;
                        }
                    } else {
                        distinct.push((account, limits));
                    }
                }
            }
            let average = |pick: fn(&Limits) -> Option<&super::super::limits::Window>, length| {
                let used: Vec<u64> = distinct
                    .iter()
                    .filter_map(|(_, limits)| {
                        pick(limits)
                            .map(|window| roster::percent(window, limits.observed_at, length, now))
                    })
                    .collect();
                (!used.is_empty()).then(|| used.iter().sum::<u64>() / used.len() as u64)
            };
            Totals {
                five_hour: average(|l| l.five_hour.as_ref(), 18_000),
                seven_day: average(|l| l.seven_day.as_ref(), 604_800),
                seen: distinct.len(),
                count: self.entries.len() - values.len() + distinct.len(),
            }
        }

        #[cfg(test)]
        pub(crate) fn verified_total(
            &self,
            values: &BTreeMap<String, (super::super::live_usage::LiveAccount, Limits)>,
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

    #[cfg(test)]
    mod tests {
        use super::super::super::limits::Window;
        use super::*;

        fn limits(five: f64, week: f64, observed_at: u64) -> Limits {
            Limits {
                five_hour: Some(Window {
                    used: five,
                    resets_at: Some(observed_at + 10_000),
                }),
                seven_day: Some(Window {
                    used: week,
                    resets_at: Some(observed_at + 500_000),
                }),
                observed_at,
            }
        }

        fn names(names: &[&str]) -> Vec<String> {
            names.iter().map(|name| (*name).to_owned()).collect()
        }

        #[test]
        fn profile_state_reports_status_age_and_staleness() {
            let roster = Roster::unknown(&names(&["default", "full", "idle", "new"]));
            let now = 1_000_000;
            let usage = BTreeMap::from([
                ("default".to_owned(), limits(0.2, 0.3, now - 30)),
                ("full".to_owned(), limits(1.0, 0.3, now - 120)),
                ("idle".to_owned(), limits(0.1, 0.1, now - 900)),
            ]);
            let states = roster.states(&usage, now);
            assert_eq!(states[0].status, "available");
            assert_eq!(states[0].status_tone, Tone::Good);
            assert_eq!(states[0].seen.as_deref(), Some("now"));
            assert!(!states[0].stale);
            assert!(states[1].status.starts_with("limited "));
            assert_eq!(states[1].status_tone, Tone::Bad);
            assert_eq!(states[2].seen.as_deref(), Some("15m ago"));
            assert!(states[2].stale);
            assert_eq!(states[3].status, "unknown");
            assert_eq!(states[3].status_tone, Tone::Dim);
            assert_eq!(states[3].seen, None);
            assert!(!states[3].stale);
            assert!(roster.total(&usage, now).starts_with("all accounts: 5H "));
        }

        #[test]
        fn a_fresh_window_at_eighty_percent_reads_near_limit() {
            let roster = Roster::unknown(&names(&["below", "at", "full", "stale"]));
            let now = 1_000_000;
            let usage = BTreeMap::from([
                ("below".to_owned(), limits(0.79, 0.1, now)),
                ("at".to_owned(), limits(0.1, 0.8, now)),
                ("full".to_owned(), limits(1.0, 0.1, now)),
                ("stale".to_owned(), limits(0.9, 0.1, now - STALE_SECONDS)),
            ]);
            let states = roster.states(&usage, now);
            let views: Vec<(&str, Tone)> = states
                .iter()
                .map(|state| (state.status.as_str(), state.status_tone))
                .collect();
            assert_eq!(views[0], ("available", Tone::Good));
            assert_eq!(views[1], ("near limit", Tone::Warn));
            assert!(views[2].0.starts_with("limited") && views[2].1 == Tone::Bad);
            assert_eq!(views[3], ("available", Tone::Good));
            assert!(states[0].suggested);
        }

        #[test]
        fn suggestion_picks_the_available_profile_with_the_emptiest_fuller_window() {
            let roster = Roster::unknown(&names(&["default", "full", "roomy", "tie", "new"]));
            let now = 1_000_000;
            let usage = BTreeMap::from([
                ("default".to_owned(), limits(0.1, 0.6, now)),
                ("full".to_owned(), limits(1.0, 0.0, now)),
                ("roomy".to_owned(), limits(0.3, 0.2, now)),
                ("tie".to_owned(), limits(0.2, 0.3, now)),
            ]);
            let marks: Vec<bool> = roster
                .states(&usage, now)
                .iter()
                .map(|state| state.suggested)
                .collect();
            assert_eq!(marks, [false, false, true, false, false]);
        }

        #[test]
        fn account_details_show_email_plan_login_and_shared_accounts() {
            let now = 1_700_000_000;
            let at = |seconds: i64| {
                jiff::Timestamp::from_second(now as i64 + seconds)
                    .unwrap()
                    .to_string()
            };
            let signed = |email: &str, left: i64| {
                format!(
                    r#"{{"loggedIn":true,"email":"{email}","orgId":"org","subscriptionType":"team","loginExpiresAt":"{}"}}"#,
                    at(left)
                )
            };
            let checked = Roster::from_status(&[
                ("default", &signed("First@Example.com", 30 * 86_400)),
                ("twin", &signed("first@example.com", 2 * 86_400)),
                ("old", &signed("old@example.com\\u001b[31m", -5)),
                ("out", r#"{"loggedIn":false}"#),
                ("gone", &signed("gone@example.com", 86_400)),
            ]);
            let roster = checked.aligned(&names(&["default", "twin", "old", "out", "new"]));
            let usage = BTreeMap::from([
                ("twin".to_owned(), limits(0.5, 0.5, now)),
                ("old".to_owned(), limits(0.0, 0.0, now)),
                ("out".to_owned(), limits(0.0, 0.0, now)),
            ]);
            let states = roster.states(&usage, now);
            assert_eq!(
                states[0].account.as_deref(),
                Some("First@Example.com (team)")
            );
            assert_eq!(states[0].email.as_deref(), Some("First@Example.com"));
            assert_eq!(states[0].plan.as_deref(), Some("team"));
            assert_eq!(
                states[0].five_hour,
                Some(WindowView {
                    percent: 50,
                    reset: Some("2h46m".into())
                })
            );
            assert_eq!(states[4].five_hour, None);
            assert_eq!(states[0].login, Some(("30d left".into(), Tone::Dim)));
            assert_eq!(states[0].limits, usage.get("twin").copied());
            assert_eq!(states[1].same_as.as_deref(), Some("default"));
            assert_eq!(states[1].login, Some(("2d left".into(), Tone::Warn)));
            assert_eq!(
                states[2].account.as_deref(),
                Some("old@example.com[31m (team)")
            );
            assert_eq!(states[2].login, Some(("expired".into(), Tone::Bad)));
            assert_eq!(states[3].account, None);
            assert_eq!(states[3].login, Some(("not signed in".into(), Tone::Bad)));
            assert_eq!(
                states[4],
                ProfileState {
                    status: "unknown".into(),
                    ..Default::default()
                }
            );
            let marks: Vec<bool> = states.iter().map(|state| state.suggested).collect();
            assert_eq!(marks, [true, false, false, false, false]);
        }

        #[test]
        fn cancelled_check_returns_nothing_and_starts_no_status_process() {
            let cancelled = std::sync::atomic::AtomicBool::new(true);
            assert!(crate::claude_accounts::monitor_details(&cancelled).is_none());
        }

        #[test]
        fn suggestion_is_absent_without_a_choice_or_an_available_profile() {
            let now = 1_000_000;
            let alone = Roster::unknown(&names(&["default"]));
            let usage = BTreeMap::from([("default".to_owned(), limits(0.1, 0.1, now))]);
            assert!(!alone.states(&usage, now)[0].suggested);
            let exhausted = Roster::unknown(&names(&["default", "backup"]));
            let usage = BTreeMap::from([("default".to_owned(), limits(1.0, 0.1, now))]);
            assert!(
                exhausted
                    .states(&usage, now)
                    .iter()
                    .all(|state| !state.suggested)
            );
        }
    }
}
