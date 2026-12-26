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
    pub(crate) extra: Option<(u64, u64)>,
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
mod unix;

#[cfg(all(test, unix))]
#[path = "profile_state_tests.rs"]
mod tests;
