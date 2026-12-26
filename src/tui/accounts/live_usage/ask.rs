use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::tui::accounts) enum Trigger {
    Auto,
    User,
    Key,
}

impl LiveUsage {
    pub(super) fn join_refresh(&mut self, name: &str, asked: u64) -> bool {
        let Some(profile) = self
            .profiles
            .get_mut(name)
            .filter(|profile| matches!(profile.state, Some(ResultState::Refreshing)))
        else {
            return false;
        };
        profile.asked = asked;
        let answered_long_ago = profile.account.as_ref().is_some_and(|account| {
            self.attempts
                .iter()
                .any(|a| a.account == *account && a.at.elapsed() >= ASK_JOIN)
        });
        if answered_long_ago
            && let Some(pos) = self.active_verifies.iter().position(|t| t.name == name)
        {
            let task = self.active_verifies.swap_remove(pos);
            task.cancel.store(true, Ordering::Release);
            self.finishing.push(task);
            return false;
        }
        for group in &mut self.groups {
            if group.profiles.iter().any(|(member, _)| member == name) {
                group.request = asked;
            }
        }
        true
    }

    pub(super) fn defer_if_asked(&mut self, name: &str) {
        if self.profiles.get(name).is_some_and(|profile| {
            profile.asked != 0 && matches!(profile.state, Some(ResultState::Refreshing))
        }) {
            self.deferred.insert(name.to_owned());
        }
    }

    pub(super) fn run_deferred(&mut self) {
        if self.paused || !self.is_active() {
            return;
        }
        let ready: Vec<String> = self
            .deferred
            .iter()
            .filter(|name| Some(name.as_str()) != self.blocked_profile.as_deref())
            .cloned()
            .collect();
        if ready.is_empty() {
            return;
        }
        for name in &ready {
            self.deferred.remove(name);
        }
        let shown: Vec<String> = ready
            .into_iter()
            .filter(|name| self.usage_open || self.overview_profile.as_ref() == Some(name))
            .collect();
        let identities = self.identities.clone();
        self.refresh_profiles(&shown, &identities, Trigger::User);
    }
}

pub(super) fn recently_asked(profile: &Profile, attempts: &[Attempt], by_user: bool) -> bool {
    let floor = if by_user { ASK_JOIN } else { COOLDOWN };
    if by_user && profile.state.is_none() {
        return false;
    }
    profile.signed_out_at.is_some_and(|at| at.elapsed() < floor)
        || profile.account.as_ref().is_some_and(|account| {
            attempts.iter().any(|attempt| {
                attempt.account == *account
                    && attempt.at.elapsed() < floor
                    && (!by_user || profile.answered.is_some_and(|at| at >= attempt.at))
            })
        })
}
