use crate::tui::ASK_JOIN;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Instant;

#[derive(Clone, Copy)]
pub struct Stamp {
    pub request: u64,
    pub at: Instant,
}

impl Stamp {
    pub fn now(request: u64) -> Self {
        Self {
            request,
            at: Instant::now(),
        }
    }

    pub fn absorbs(&self, grant: Stamp) -> bool {
        grant.request <= self.request || grant.at < self.at + ASK_JOIN
    }
}

#[derive(Clone, Copy, Default)]
struct State {
    grant: Option<Stamp>,
    used: Option<Stamp>,
    decided: Option<bool>,
}

#[derive(Default)]
pub struct Permission(Mutex<State>);

impl Permission {
    pub fn carrying(grant: Option<Stamp>, used: Option<Stamp>) -> Self {
        let permission = Self(Mutex::new(State {
            used,
            ..State::default()
        }));
        if let Some(grant) = grant {
            permission.grant(grant);
        }
        permission
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn grant(&self, grant: Stamp) {
        let mut state = self.state();
        let absorbed =
            state.decided == Some(true) || state.used.is_some_and(|used| used.absorbs(grant));
        if !absorbed && state.grant.is_none_or(|held| held.request <= grant.request) {
            state.grant = Some(grant);
        }
    }

    pub fn cut_off(&self) -> (Option<Stamp>, Option<Stamp>) {
        let mut state = self.state();
        (state.grant.take(), state.used)
    }

    pub(crate) fn decide(&self) -> bool {
        let mut state = self.state();
        if state.decided.is_some() {
            return false;
        }
        let grant = state.grant.take();
        state.decided = Some(grant.is_some());
        if let Some(grant) = grant {
            state.used = Some(Stamp::now(grant.request));
        }
        grant.is_some()
    }

    pub fn late(&self) -> bool {
        let state = self.state();
        state.decided == Some(false) && state.grant.is_some()
    }

    pub fn held_none(&self) -> bool {
        let state = self.state();
        !state.decided.unwrap_or(state.grant.is_some())
    }

    #[cfg(test)]
    pub(crate) fn age(&self, by: std::time::Duration) {
        if let Some(used) = &mut self.state().used {
            used.at -= by;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Permission, Stamp};

    #[test]
    fn a_grant_before_the_decision_is_used_up_by_it() {
        let permission = Permission::default();
        assert!(permission.held_none());
        permission.grant(Stamp::now(1));
        assert!(!permission.held_none());
        assert!(permission.decide());
        assert!(!permission.decide());
        permission.grant(Stamp::now(1));
        assert!(!permission.late());
        assert!(!permission.held_none());
        assert!(!permission.decide());
    }

    #[test]
    fn a_grant_after_a_decision_without_one_is_late() {
        let permission = Permission::default();
        assert!(!permission.decide());
        assert!(!permission.late());
        permission.grant(Stamp::now(1));
        assert!(permission.late());
        assert!(permission.held_none());
        assert!(!permission.decide());
    }
}
