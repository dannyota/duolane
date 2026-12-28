use super::Accounts;
use super::cards::{CardContent, CardHeaderRight, CardWindow};
use super::live_usage::Row;
use crate::claude_accounts::limits::{Limits, Window};
use crate::claude_accounts::live_usage::{LiveAccount, LiveFailure};
use crate::claude_accounts::profile_state::STALE_SECONDS;
use crate::claude_accounts::roster;
use crate::tui::profile_table::RowLabel;
use crate::tui::usage_limits::pace::{FIVE_HOUR_SECONDS, SEVEN_DAY_SECONDS};
use crate::tui::usage_limits::relative_span;
use std::collections::BTreeMap;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const RELOAD: Duration = Duration::from_secs(1);

#[derive(Default)]
pub(super) struct Readings {
    loaded: Option<Instant>,
    values: BTreeMap<String, Limits>,
}

fn seconds(now: SystemTime) -> u64 {
    now.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}

fn age(limits: &Limits, now: SystemTime) -> u64 {
    seconds(now).saturating_sub(limits.observed_at)
}

pub(super) struct Shown {
    pub(super) account: LiveAccount,
    pub(super) limits: Limits,
    pub(super) proxy: bool,
}

impl Shown {
    pub(super) fn week(&self, now: SystemTime) -> Option<(u8, Option<String>)> {
        if self.proxy && age(&self.limits, now) >= STALE_SECONDS {
            return None;
        }
        let window = self.limits.seven_day.as_ref()?;
        let at = self.limits.observed_at;
        let used = roster::percent(window, at, SEVEN_DAY_SECONDS, seconds(now));
        let mark = self.proxy.then(|| label(&self.limits, now).text);
        Some((u8::try_from(used).unwrap_or(u8::MAX), mark))
    }
}

pub(super) fn label(limits: &Limits, now: SystemTime) -> RowLabel {
    let age = age(limits, now);
    RowLabel {
        text: format!("proxy {}", relative_span(age)),
        warning: age >= STALE_SECONDS,
        seen_only: true,
    }
}

fn current(limits: &Limits, now: u64) -> Option<Limits> {
    let keep = |window: Option<Window>, length: u64| {
        window.filter(|window| {
            let expiry = window
                .resets_at
                .unwrap_or_else(|| limits.observed_at.saturating_add(length));
            !roster::reset_passed(expiry, now)
        })
    };
    let five_hour = keep(limits.five_hour, FIVE_HOUR_SECONDS);
    let seven_day = keep(limits.seven_day, SEVEN_DAY_SECONDS);
    (five_hour.is_some() || seven_day.is_some()).then_some(Limits {
        five_hour,
        seven_day,
        observed_at: limits.observed_at,
    })
}

impl Accounts {
    fn verified_logins(&self, now: SystemTime) -> BTreeMap<String, LiveAccount> {
        let Some(live) = self.live.as_ref().filter(|_| self.local) else {
            return BTreeMap::new();
        };
        let Some(details) = self.details.live_accounts(&self.names, &self.identities) else {
            return BTreeMap::new();
        };
        details
            .into_iter()
            .filter_map(|(name, account)| Some((name, account?)))
            .filter(|(name, account)| {
                let identity = self.identities.get(name).map(String::as_str);
                live.account_for_identity(name, identity)
                    .is_none_or(|found| found == account)
                    && !matches!(live.fresh(name, now), Row::Failed(LiveFailure::SignedOut))
            })
            .collect()
    }

    fn reading_names(&self, now: SystemTime) -> Vec<&String> {
        let Some(live) = self.live.as_ref().filter(|_| self.local) else {
            return Vec::new();
        };
        self.names
            .iter()
            .filter(|name| {
                matches!(
                    live.fresh(name, now),
                    Row::Failed(
                        LiveFailure::TimedOut
                            | LiveFailure::CheckThrottled(_)
                            | LiveFailure::NotAvailable
                    )
                ) && self.identities.get(*name).map(String::as_str) == live.identity(name)
            })
            .collect()
    }

    fn any_refreshing(&self, now: SystemTime) -> bool {
        self.live.as_ref().is_some_and(|live| {
            let mut names = self.names.iter();
            self.local && names.any(|name| matches!(live.fresh(name, now), Row::Refreshing))
        })
    }

    fn recorded<'a>(
        &'a self,
        account: &'a LiveAccount,
        logins: &'a BTreeMap<String, LiveAccount>,
        now: SystemTime,
    ) -> impl Iterator<Item = Limits> + 'a {
        logins
            .iter()
            .filter(move |(_, other)| *other == account)
            .filter_map(move |(name, _)| {
                current(self.proxy_readings.values.get(name)?, seconds(now))
            })
    }

    pub(super) fn newer_reading(&self, name: &str, than: SystemTime, now: SystemTime) -> bool {
        let logins = self.verified_logins(now);
        logins.get(name).is_some_and(|account| {
            self.recorded(account, &logins, now)
                .any(|limits| limits.observed_at > seconds(than))
        })
    }

    pub(super) fn poll_proxy_readings(&mut self, now: SystemTime) {
        let disabled = self
            .live
            .as_ref()
            .filter(|_| self.local)
            .map(super::live_usage::LiveUsage::access_disabled)
            .unwrap_or_default();
        if self.reading_names(now).is_empty() && !self.any_refreshing(now) && disabled.is_empty() {
            self.proxy_readings = Readings::default();
        } else if self
            .proxy_readings
            .loaded
            .is_none_or(|at| at.elapsed() >= RELOAD)
        {
            self.proxy_readings = Readings {
                loaded: Some(Instant::now()),
                values: crate::claude_accounts::limits::load(),
            };
        }
        for (name, since) in disabled {
            if self.newer_reading(&name, since, now)
                && let Some(live) = &mut self.live
                && self.identities.get(&name).map(String::as_str) == live.identity(&name)
            {
                live.lift_access_disabled(&name);
            }
        }
    }

    pub(super) fn resolved(&self, now: SystemTime) -> BTreeMap<String, Shown> {
        let failing = self.reading_names(now);
        let Some(live) = self.live.as_ref().filter(|_| !failing.is_empty()) else {
            return BTreeMap::new();
        };
        let logins = self.verified_logins(now);
        let values = self.live_limits(now);
        self.names
            .iter()
            .filter_map(|name| {
                let account = logins.get(name)?;
                let keeps_own = matches!(
                    live.fresh(name, now),
                    Row::Refreshing
                        | Row::Failed(LiveFailure::SignedOut | LiveFailure::AccessDisabled)
                );
                let mut others = failing.iter();
                if keeps_own || !others.any(|other| logins.get(*other) == Some(account)) {
                    return None;
                }
                let checked = values
                    .values()
                    .filter(|(other, _)| other == account)
                    .map(|(_, limits)| (*limits, false));
                let recorded = self
                    .recorded(account, &logins, now)
                    .map(|limits| (limits, true));
                let (limits, proxy) = checked
                    .chain(recorded)
                    .max_by_key(|(limits, proxy)| (limits.observed_at, !proxy))?;
                if !proxy && values.get(name).is_some_and(|(_, own)| *own == limits) {
                    return None;
                }
                Some((
                    name.clone(),
                    Shown {
                        account: account.clone(),
                        limits,
                        proxy,
                    },
                ))
            })
            .collect()
    }

    pub(super) fn proxy_mark(&self, name: &str, now: SystemTime) -> Option<String> {
        let shown = self
            .resolved(now)
            .remove(name)
            .filter(|shown| shown.proxy)?;
        Some(label(&shown.limits, now).text)
    }

    pub(super) fn reading_card(
        &self,
        name: &str,
        now: SystemTime,
    ) -> Option<(CardHeaderRight, CardContent)> {
        let Shown { limits, proxy, .. } = self.resolved(now).remove(name)?;
        let card = |window: Option<Window>, label, short_label, length_secs| {
            window.map(|window| CardWindow {
                label,
                short_label,
                used_percent: Some(roster::percent(
                    &window,
                    limits.observed_at,
                    length_secs,
                    seconds(now),
                ) as f64),
                length_secs: Some(length_secs),
                reset_at: window.resets_at,
            })
        };
        let age = Duration::from_secs(age(&limits, now));
        let header_right = if proxy {
            CardHeaderRight::Proxy { age }
        } else {
            CardHeaderRight::Button {
                refreshing: false,
                age: Some((age, false)),
            }
        };
        let content = if limits.five_hour.is_none() && limits.seven_day.is_none() {
            CardContent::State {
                text: "no limits reported".into(),
                warning: false,
            }
        } else {
            CardContent::Windows {
                windows: [
                    card(limits.five_hour, "5h", "5h", FIVE_HOUR_SECONDS),
                    card(limits.seven_day, "week", "wk", SEVEN_DAY_SECONDS),
                ],
                reported_stale: None,
            }
        };
        Some((header_right, content))
    }
}
