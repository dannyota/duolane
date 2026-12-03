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
    pub(super) fn start_chat(&mut self) {
        if !self.open
            || self.chat_running
            || self.chat_attempt.is_some_and(|at| at.elapsed() < COOLDOWN)
        {
            return;
        }
        self.chat_workers.retain(|worker| !worker.is_finished());
        let (sender, receiver) = watch::channel(false);
        let cancel = receiver.clone();
        self.chat_cancel = Some(sender);
        self.chat_running = true;
        self.chat_tag = None;
        self.chat_state = Some(ResultState::Refreshing);
        let (chat, tx, epoch) = (self.chat.clone(), self.tx.clone(), self.epoch);
        let started_at = Instant::now();
        self.chat_workers.push(std::thread::spawn(move || {
            let result = chat(receiver);
            let cancelled = *cancel.borrow() || cancel.has_changed().is_err();
            let _ = tx.send(Event::Chat {
                epoch,
                started_at,
                cancelled,
                result,
            });
        }));
    }

    pub(super) fn start_agy(&mut self) {
        if !self.open
            || self.agy_running
            || self.agy_attempt.is_some_and(|at| at.elapsed() < COOLDOWN)
        {
            return;
        }
        let Some(program) = self.agy_program.clone() else {
            return;
        };
        let cancel = Arc::new(AtomicBool::new(false));
        self.agy_cancel = Some(cancel.clone());
        self.agy_running = true;
        self.agy_state = Some(ResultState::Refreshing);
        let (read, tx, epoch) = (self.agy_read.clone(), self.tx.clone(), self.epoch);
        if let Some(work) = &self.agy_work {
            let _ = work.send(Box::new(move || {
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                let started_at = Instant::now();
                let result = read(&program, &cancel);
                let cancelled = cancel.load(Ordering::Relaxed);
                let _ = tx.send(Event::Agy {
                    epoch,
                    started_at,
                    cancelled,
                    result,
                });
            }));
        }
    }

    pub(in crate::tui::accounts) fn refresh_chat(&mut self, now: SystemTime) {
        self.poll(now);
        self.start_chat();
    }

    pub(in crate::tui::accounts) fn refresh_agy(&mut self, now: SystemTime) {
        self.poll(now);
        self.start_agy();
    }

    pub(in crate::tui::accounts) fn agy_enabled(&self) -> bool {
        self.agy_program.is_some()
    }

    pub(in crate::tui::accounts) fn shutdown(&mut self) {
        self.close();
        self.work.take();
        self.agy_work.take();
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut handles = Vec::new();
        handles.append(&mut self.workers);
        handles.append(&mut self.chat_workers);
        if let Some(worker) = self.agy_worker.take() {
            handles.push(worker);
        }
        for worker in handles {
            while !worker.is_finished() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(10));
            }
            if worker.is_finished() {
                let _ = worker.join();
            }
        }
    }

    #[cfg(test)]
    pub(in crate::tui::accounts) fn expire_cooldowns(&mut self) {
        for attempt in &mut self.attempts {
            attempt.at -= COOLDOWN;
        }
        for profile in self.profiles.values_mut() {
            if let Some(at) = &mut profile.signed_out_at {
                *at -= COOLDOWN;
            }
        }
        if let Some(at) = &mut self.chat_attempt {
            *at -= COOLDOWN;
        }
        if let Some(at) = &mut self.agy_attempt {
            *at -= COOLDOWN;
        }
    }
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

    pub(in crate::tui::accounts) fn agy_fresh(
        &self,
        now: SystemTime,
    ) -> Row<LiveAgyUsage, (), LiveAgyFailure> {
        match self.agy_state.as_ref() {
            Some(ResultState::Refreshing) => Row::Refreshing,
            Some(ResultState::Failed(error)) => Row::Failed(*error),
            Some(ResultState::Value(value, (), observed)) => {
                let age = elapsed(now, *observed);
                let reset = value.groups.iter().any(|group| {
                    [group.five_hour, group.weekly]
                        .into_iter()
                        .flatten()
                        .any(|window| window.reset_at.is_some_and(|time| time <= now))
                });
                if age < FRESH && !reset {
                    Row::Fresh(value.clone(), (), *observed)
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

    #[cfg(test)]
    pub(in crate::tui::accounts) fn shift_next(&mut self, by: Duration) {
        self.next -= by;
    }
}
