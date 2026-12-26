use super::limits::Limits;
use std::borrow::Cow;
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

pub(crate) fn fullest(state: &ProfileState) -> Option<(Cow<'static, str>, u64)> {
    let extra = state
        .extra
        .map(|(minutes, percent)| (Cow::from(format!("{minutes}m")), percent));
    let named = [
        ("5h", state.five_hour.as_ref()),
        ("week", state.seven_day.as_ref()),
    ]
    .into_iter()
    .filter_map(|(label, view)| view.map(|view| (Cow::from(label), view.percent)));
    extra
        .into_iter()
        .chain(named)
        .max_by_key(|(_, percent)| *percent)
}

pub(crate) fn signed_out(state: &ProfileState) -> bool {
    state
        .login
        .as_ref()
        .is_some_and(|(_, tone)| *tone == Tone::Bad)
}

pub(crate) fn is_candidate(
    names: &[String],
    states: &[ProfileState],
    current: &str,
    candidate_name: &str,
) -> bool {
    if candidate_name == current {
        return false;
    }
    let position = |name: &str| names.iter().position(|candidate| candidate == name);
    let Some(index) = position(candidate_name) else {
        return false;
    };
    let current_index = position(current);
    let group = |idx: usize| {
        states
            .get(idx)
            .and_then(|state| state.same_as.as_deref())
            .and_then(position)
            .unwrap_or(idx)
    };
    Some(index) != current_index
        && current_index.is_none_or(|cur| group(cur) != group(index))
        && !states.get(index).is_some_and(signed_out)
}

pub(crate) fn has_room(candidate: &ProfileState, used: Option<&ProfileState>) -> bool {
    if candidate.status_tone == Tone::Bad {
        return false;
    }
    let Some((_, full)) = fullest(candidate) else {
        return true;
    };
    full < NEAR_LIMIT_PERCENT
        || used.is_none_or(|used| {
            used.status_tone == Tone::Bad
                || signed_out(used)
                || fullest(used).is_none_or(|(_, used)| full < used)
        })
}

pub(crate) fn is_target(
    names: &[String],
    states: &[ProfileState],
    used: &str,
    index: usize,
) -> bool {
    let current = names.iter().position(|name| name == used);
    let current = current.and_then(|index| states.get(index));
    is_candidate(names, states, used, &names[index])
        && states
            .get(index)
            .is_none_or(|state| has_room(state, current))
}

pub(crate) fn mark_suggestion(names: &[String], states: &mut [ProfileState], used: &str) {
    let in_use = names.iter().position(|name| name == used);
    let marked = states
        .iter()
        .enumerate()
        .filter(|(index, state)| {
            let serves = Some(*index) == in_use && !signed_out(state);
            !state.stale && (serves || is_target(names, states, used, *index))
        })
        .filter_map(|(index, state)| {
            let full = fullest(state).map(|(_, percent)| percent);
            let full = full.or((state.status == NO_LIMITS_STATUS).then_some(0))?;
            suggestion_key(&state.status, full, index)
        })
        .min()
        .map(|(_, _, index)| index)
        .filter(|_| names.len() > 1);
    for (index, state) in states.iter_mut().enumerate() {
        state.suggested = Some(index) == marked;
    }
}

fn suggestion_key(status: &str, fullest: u64, index: usize) -> Option<(u8, u64, usize)> {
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
