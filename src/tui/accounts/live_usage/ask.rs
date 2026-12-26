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
            .filter(|profile| profile.refreshing())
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

    pub(super) fn queue_check(&mut self, name: &str) {
        let (Some(identity), Some(profile)) =
            (self.identities.get(name), self.profiles.get_mut(name))
        else {
            return;
        };
        profile.kept = false;
        profile.identity = Some(identity.clone());
        profile.sequence = Arc::new(AtomicU64::new(0));
        self.check_queue.push_back(QueuedCheck {
            name: name.to_owned(),
            version: profile.version,
            sequence: profile.sequence.clone(),
        });
    }

    pub(in crate::tui::accounts) fn ask_signed_in(&mut self, name: &str) {
        self.discard(name);
        self.request = self.request.wrapping_add(1).max(1);
        let profile = self
            .profiles
            .entry(name.to_owned())
            .or_insert_with(Profile::new);
        profile.account = None;
        profile.failed = None;
        profile.signed_in = Some(Instant::now());
        profile.begin(self.request);
        profile.kept = true;
    }

    pub(super) fn run_kept(&mut self) {
        let mut ready = Vec::new();
        for (name, profile) in self.profiles.iter_mut().filter(|(_, p)| p.kept) {
            let shown = self.overview_profile.as_ref() == Some(name)
                || (self.usage_open && self.selected.contains(name));
            if !shown || !self.identities.contains_key(name) {
                profile.clear();
            } else if self.blocked_profile.as_ref() != Some(name) {
                ready.push(name.clone());
            }
        }
        if self.paused || !self.is_active() {
            return;
        }
        for name in ready {
            self.queue_check(&name);
        }
        self.start_queued_checks();
    }
}

pub(super) fn recently_asked(profile: &Profile, attempts: &[Attempt], by_user: bool) -> bool {
    let floor = if by_user { ASK_JOIN } else { COOLDOWN };
    if by_user && profile.state.is_none() {
        return false;
    }
    profile
        .failed
        .as_ref()
        .is_some_and(|failed| failed.at.elapsed() < floor)
        || profile.account.as_ref().is_some_and(|account| {
            attempts.iter().any(|attempt| {
                attempt.account == *account
                    && attempt.at.elapsed() < floor
                    && (!by_user || profile.answered.is_some_and(|at| at >= attempt.at))
            })
        })
}
