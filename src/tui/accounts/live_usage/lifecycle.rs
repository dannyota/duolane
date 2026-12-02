use super::*;

impl Drop for LiveUsage {
    fn drop(&mut self) {
        self.shutdown();
    }
}

pub(super) fn elapsed(now: SystemTime, then: SystemTime) -> Duration {
    now.duration_since(then).unwrap_or_default()
}
pub(super) fn timestamp_time(value: jiff::Timestamp) -> Option<SystemTime> {
    let seconds = u64::try_from(value.as_second()).ok()?;
    SystemTime::UNIX_EPOCH.checked_add(Duration::new(seconds, value.subsec_nanosecond() as u32))
}

impl LiveUsage {
    pub(in crate::tui::accounts) fn reconcile_account(
        &mut self,
        name: &str,
        account: Option<&LiveAccount>,
        sequence: u64,
    ) {
        let discard = self.profiles.get(name).is_some_and(|profile| {
            profile.sequence.load(Ordering::Relaxed) != 0
                && sequence > profile.sequence.load(Ordering::Relaxed)
                && (account.is_none()
                    || profile
                        .account
                        .as_ref()
                        .is_some_and(|verified| Some(verified) != account))
        });
        if discard {
            self.discard(name);
        }
    }
}

impl LiveUsage {
    pub(in crate::tui::accounts) fn fresh(
        &self,
        name: &str,
        now: SystemTime,
    ) -> Row<LiveClaudeUsage, LiveAccount, LiveFailure> {
        match self.profiles.get(name).and_then(|p| p.state.as_ref()) {
            Some(ResultState::Refreshing) => Row::Refreshing,
            Some(ResultState::Failed(error)) => Row::Failed(*error),
            Some(ResultState::Value(value, account, observed)) => {
                let age = elapsed(now, *observed);
                let reset = [value.five_hour, value.seven_day]
                    .into_iter()
                    .flatten()
                    .any(|w| {
                        w.resets_at
                            .is_some_and(|reset| timestamp_time(reset).is_none_or(|t| t <= now))
                    });
                if age < FRESH && !reset {
                    Row::Fresh(value.clone(), account.clone(), *observed)
                } else {
                    Row::Stale { age }
                }
            }
            None => Row::Unknown,
        }
    }

    pub(in crate::tui::accounts) fn chatgpt_fresh(
        &self,
        current_tag: Option<&str>,
        now: SystemTime,
    ) -> Row<LiveChatGptUsage, String, LiveChatGptFailure> {
        if !matches!(self.chat_state, Some(ResultState::Refreshing))
            && current_tag.is_some()
            && current_tag != self.chat_tag.as_deref()
        {
            return Row::Unknown;
        }
        match self.chat_state.as_ref() {
            Some(ResultState::Refreshing) => Row::Refreshing,
            Some(ResultState::Failed(error)) => Row::Failed(*error),
            Some(ResultState::Value(value, tag, observed)) => {
                let age = elapsed(now, *observed);
                let reset = [&value.primary, &value.secondary]
                    .into_iter()
                    .flatten()
                    .any(|window| {
                        SystemTime::UNIX_EPOCH
                            .checked_add(Duration::from_secs(window.reset_at))
                            .is_none_or(|time| time <= now)
                    });
                if age < FRESH && !reset {
                    Row::Fresh(value.clone(), tag.clone(), *observed)
                } else {
                    Row::Stale { age }
                }
            }
            None => Row::Unknown,
        }
    }
}

impl LiveUsage {
    pub(in crate::tui::accounts) fn discard(&mut self, name: &str) {
        for attempt in &mut self.attempts {
            if attempt.source == name {
                attempt.result = None;
            }
        }
        for profile in self.profiles.values_mut() {
            if profile
                .source
                .as_ref()
                .is_some_and(|(source, _)| source == name)
            {
                profile.version = profile.version.wrapping_add(1);
                profile.state = None;
                profile.source = None;
            }
        }
        if let Some(profile) = self.profiles.get_mut(name) {
            profile.version = profile.version.wrapping_add(1);
            profile.state = None;
            profile.identity = None;
        }
    }
}

impl LiveUsage {
    pub(in crate::tui::accounts) fn identity(&self, name: &str) -> Option<&str> {
        self.profiles.get(name)?.identity.as_deref()
    }

    pub(in crate::tui::accounts) fn profile_current(
        &self,
        name: &str,
    ) -> Option<&ResultState<LiveClaudeUsage, LiveAccount, LiveFailure>> {
        self.profiles
            .get(name)
            .and_then(|profile| profile.state.as_ref())
    }
}

impl LiveUsage {
    pub(in crate::tui::accounts) fn set_identities(
        &mut self,
        identities: &BTreeMap<String, String>,
    ) {
        let changed: Vec<_> = self
            .identities
            .iter()
            .filter(|(name, id)| identities.get(*name) != Some(*id))
            .map(|(name, _)| name.clone())
            .collect();
        for name in changed {
            self.discard(&name);
        }
        self.identities.clone_from(identities);
    }
}
