use std::sync::{Mutex, MutexGuard, PoisonError};

#[derive(Clone, Copy)]
enum State {
    Open { granted: bool },
    Decided { had: bool, late: bool },
}

pub struct Permission(Mutex<State>);

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Carried {
    #[default]
    Nothing,
    Grant,
    Used,
}

impl Default for Permission {
    fn default() -> Self {
        Self(Mutex::new(State::Open { granted: false }))
    }
}

impl Permission {
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn grant(&self) {
        match &mut *self.state() {
            State::Open { granted } => *granted = true,
            State::Decided { had: false, late } => *late = true,
            State::Decided { had: true, .. } => {}
        }
    }

    pub fn cut_off(&self) -> Carried {
        let mut state = self.state();
        let (held, used) = match &mut *state {
            State::Open { granted } => (std::mem::take(granted), false),
            State::Decided { had, late } => (std::mem::take(late), *had),
        };
        match (held, used) {
            (true, _) => Carried::Grant,
            (false, true) => Carried::Used,
            (false, false) => Carried::Nothing,
        }
    }

    pub fn carry(&self, carried: Carried) {
        match carried {
            Carried::Nothing => {}
            Carried::Grant => self.grant(),
            Carried::Used => {
                let mut state = self.state();
                if matches!(
                    *state,
                    State::Open { granted: false }
                        | State::Decided {
                            had: false,
                            late: false
                        }
                ) {
                    *state = State::Decided {
                        had: true,
                        late: false,
                    };
                }
            }
        }
    }

    pub(crate) fn decide(&self) -> bool {
        let mut state = self.state();
        let State::Open { granted } = *state else {
            return false;
        };
        *state = State::Decided {
            had: granted,
            late: false,
        };
        granted
    }

    pub fn late(&self) -> bool {
        matches!(*self.state(), State::Decided { late: true, .. })
    }

    pub fn held_none(&self) -> bool {
        matches!(
            *self.state(),
            State::Open { granted: false } | State::Decided { had: false, .. }
        )
    }
}

#[cfg(test)]
mod tests {
    use super::Permission;

    #[test]
    fn a_grant_before_the_decision_is_used_up_by_it() {
        let permission = Permission::default();
        assert!(permission.held_none());
        permission.grant();
        assert!(!permission.held_none());
        assert!(permission.decide());
        assert!(!permission.decide());
        permission.grant();
        assert!(!permission.late());
        assert!(!permission.held_none());
        assert!(!permission.decide());
    }

    #[test]
    fn a_grant_after_a_decision_without_one_is_late() {
        let permission = Permission::default();
        assert!(!permission.decide());
        assert!(!permission.late());
        permission.grant();
        assert!(permission.late());
        assert!(permission.held_none());
        assert!(!permission.decide());
    }
}
