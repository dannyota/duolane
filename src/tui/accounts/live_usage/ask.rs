use super::*;
use crate::codex_accounts::view::LoginBinding;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::tui::accounts) enum Trigger {
    Auto,
    User,
    Key,
}

impl LiveUsage {
    pub(in crate::tui::accounts) fn refresh(
        &mut self,
        profiles: &[String],
        identities: &BTreeMap<String, String>,
        now: SystemTime,
    ) {
        self.refresh_as(Trigger::Auto, profiles, identities, now);
    }

    pub(in crate::tui::accounts) fn refresh_as(
        &mut self,
        trigger: Trigger,
        profiles: &[String],
        identities: &BTreeMap<String, String>,
        now: SystemTime,
    ) {
        self.refresh_from(trigger, None, profiles, identities, now);
    }

    pub(in crate::tui::accounts) fn refresh_from(
        &mut self,
        trigger: Trigger,
        focused: Option<&LoginBinding>,
        profiles: &[String],
        identities: &BTreeMap<String, String>,
        now: SystemTime,
    ) {
        self.set_profiles(profiles, identities);
        self.poll(now);
        if self.paused || !self.usage_open {
            return;
        }
        self.refresh_profiles(profiles, identities, trigger);
        self.ask_chat_from(trigger, focused);
    }

    pub(in crate::tui::accounts) fn refresh_profiles(
        &mut self,
        profiles: &[String],
        identities: &BTreeMap<String, String>,
        trigger: Trigger,
    ) {
        if self.paused || !self.is_active() {
            return;
        }
        self.set_identities(identities);
        let asked = if trigger == Trigger::Auto {
            0
        } else {
            self.request = self.request.wrapping_add(1).max(1);
            self.request
        };
        let permitted = trigger == Trigger::Key;
        let grant = permitted.then(|| Stamp::now(asked));
        for name in profiles {
            if !identities.contains_key(name) {
                continue;
            }
            let blocked = Some(name.as_str()) == self.blocked_profile.as_deref();
            if asked != 0 && self.join_refresh(name, asked, grant) {
                continue;
            }
            let profile = self
                .profiles
                .entry(name.clone())
                .or_insert_with(Profile::new);
            if asked == 0 && (blocked || profile.refreshing()) {
                continue;
            }
            let used = used_by(&self.used, profile.account.as_ref());
            let wanted = grant.map(|grant| (grant, used));
            if recently_asked(profile, &self.attempts, asked != 0, wanted) {
                restore_failure(profile, &self.attempts);
                continue;
            }
            profile.begin(asked, permitted);
            profile.kept = blocked;
            if !blocked {
                self.queue_check(name);
            }
        }
        self.start_queued_checks();
    }

    pub(super) fn join_refresh(&mut self, name: &str, asked: u64, grant: Option<Stamp>) -> bool {
        let Some(profile) = self
            .profiles
            .get_mut(name)
            .filter(|profile| profile.refreshing())
        else {
            return false;
        };
        profile.asked = asked;
        let outdated = profile.account.as_ref().is_some_and(|account| {
            let used = used_by(&self.used, Some(account));
            self.attempts.iter().any(|a| {
                a.account == *account
                    && (a.at.elapsed() >= ASK_JOIN
                        || grant.is_some_and(|grant| a.skips(grant, used)))
            })
        });
        if outdated && let Some(pos) = self.active_verifies.iter().position(|t| t.name == name) {
            let task = self.active_verifies.swap_remove(pos);
            task.cancel.store(true, Ordering::Release);
            self.finishing.push(task);
            return false;
        }
        let mut grouped = false;
        for group in &mut self.groups {
            if group.profiles.iter().any(|(member, _)| member == name) {
                grouped = true;
                group.request = asked;
                if let Some(grant) = grant {
                    group.permission.grant(grant);
                }
            }
        }
        if !grouped && let Some(profile) = self.profiles.get_mut(name) {
            profile.grant = grant.or(profile.grant);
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
        profile.begin(self.request, false);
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

fn restore_failure(profile: &mut Profile, attempts: &[Attempt]) {
    if profile.state.is_some() {
        return;
    }
    let failure = attempts
        .iter()
        .filter(|attempt| Some(&attempt.account) == profile.account.as_ref() && attempt.held())
        .find_map(|attempt| {
            let failure = attempt.result.as_ref()?.as_ref().err().copied()?;
            Some((failure, attempt.disabled_at))
        });
    if let Some((failure, disabled_at)) = failure {
        profile.disabled_at = disabled_at;
        profile.state = Some(ResultState::Failed(failure));
    }
}

fn recently_asked(
    profile: &Profile,
    attempts: &[Attempt],
    by_user: bool,
    wanted: Option<(Stamp, Option<Stamp>)>,
) -> bool {
    let floor = if by_user { ASK_JOIN } else { COOLDOWN };
    if by_user && profile.state.is_none() {
        return false;
    }
    let held = !by_user
        && !matches!(profile.state, Some(ResultState::Value(..)))
        && profile.account.as_ref().is_some_and(|account| {
            attempts
                .iter()
                .any(|attempt| attempt.account == *account && attempt.held())
        });
    if held {
        return true;
    }
    profile
        .failed
        .as_ref()
        .is_some_and(|failed| failed.at.elapsed() < floor)
        || profile.account.as_ref().is_some_and(|account| {
            attempts.iter().any(|attempt| {
                attempt.account == *account
                    && attempt.at.elapsed() < floor
                    && !wanted.is_some_and(|(grant, used)| attempt.skips(grant, used))
                    && (!by_user || profile.answered.is_some_and(|at| at >= attempt.at))
            })
        })
}

pub(super) fn used_by(
    used: &[(LiveAccount, Stamp)],
    account: Option<&LiveAccount>,
) -> Option<Stamp> {
    used.iter()
        .find(|(other, _)| Some(other) == account)
        .map(|(_, stamp)| *stamp)
}
