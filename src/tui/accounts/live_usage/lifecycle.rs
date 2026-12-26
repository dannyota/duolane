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
    pub(super) fn reap_finishing(&mut self) {
        let mut i = 0;
        while i < self.finishing.len() {
            if self.finishing[i].handle.is_finished() {
                let task = self.finishing.swap_remove(i);
                let _ = task.handle.join();
            } else {
                i += 1;
            }
        }
        self.chats.reap();
    }

    pub(in crate::tui::accounts) fn active_workers(&self) -> usize {
        let unpolled = self.check_queue.len()
            + self.active_checks.len()
            + self.active_reads.len()
            + self.active_verifies.len()
            + self.chats.busy();
        let finishing = self
            .finishing
            .iter()
            .filter(|task| !task.handle.is_finished())
            .count()
            + self.chats.finishing();
        unpolled + finishing
    }

    pub(in crate::tui::accounts) fn refresh_chat(&mut self, now: SystemTime) {
        self.poll(now);
        self.ask_chat(Trigger::User);
    }

    pub(in crate::tui::accounts) fn refresh_overview_chat(&mut self, now: SystemTime) {
        self.overview_started = true;
        if self.paused {
            return;
        }
        self.poll(now);
        self.ask_chat(Trigger::Key);
    }

    pub(in crate::tui::accounts) fn stop_profile(&mut self, name: &str) {
        self.poll(SystemTime::now());
        self.check_queue.retain(|queued| queued.name != name);
        let mut to_join = Vec::new();
        let mut i = 0;
        while i < self.active_checks.len() {
            if self.active_checks[i].name == name {
                let task = self.active_checks.swap_remove(i);
                task.cancel.store(true, Ordering::Release);
                to_join.push(task);
            } else {
                i += 1;
            }
        }
        let mut i = 0;
        while i < self.active_verifies.len() {
            if self.active_verifies[i].name == name {
                let task = self.active_verifies.swap_remove(i);
                task.cancel.store(true, Ordering::Release);
                to_join.push(task);
            } else {
                i += 1;
            }
        }
        let mut requeue = Vec::new();
        let mut remaining_groups = VecDeque::new();
        while let Some(mut group) = self.groups.pop_front() {
            let is_leader = group
                .profiles
                .first()
                .is_some_and(|(profile, _)| profile == name);
            if group.running && is_leader {
                let read_id = group.id;
                if let Some(pos) = self.active_reads.iter().position(|t| t.id == read_id) {
                    let task = self.active_reads.swap_remove(pos);
                    task.cancel.store(true, Ordering::Release);
                    to_join.push(task);
                }
                group.profiles.retain(|(profile, _)| profile != name);
                if !group.profiles.is_empty() {
                    requeue.push(Group {
                        id: 0,
                        request: group.request,
                        account: group.account,
                        profiles: group.profiles,
                        running: false,
                        started_at: None,
                    });
                }
            } else {
                group.profiles.retain(|(profile, _)| profile != name);
                if !group.profiles.is_empty() {
                    remaining_groups.push_back(group);
                }
            }
        }
        self.groups = remaining_groups;
        let mut i = 0;
        while i < self.finishing.len() {
            if self.finishing[i].name == name {
                let task = self.finishing.swap_remove(i);
                task.cancel.store(true, Ordering::Release);
                to_join.push(task);
            } else {
                i += 1;
            }
        }
        let asked = self.profiles.get(name).is_some_and(|profile| {
            profile.asked != 0 && matches!(profile.state, Some(ResultState::Refreshing))
        });
        if let Some(profile) = self.profiles.get_mut(name) {
            profile.version = profile.version.wrapping_add(1);
            if matches!(profile.state, Some(ResultState::Refreshing)) {
                profile.state = None;
                profile.previous = None;
            }
        }
        for task in to_join {
            let _ = task.handle.join();
            if task.is_read {
                self.active_read_ids.remove(&task.id);
            }
        }
        for group in requeue {
            self.groups.push_back(group);
        }
        self.poll(SystemTime::now());
        if asked {
            self.deferred.insert(name.to_owned());
        }
    }

    pub(in crate::tui::accounts) fn pause(&mut self) {
        if !self.paused {
            self.paused_at = Some(Instant::now());
        }
        self.paused = true;
        self.check_queue.clear();
        let mut to_join = Vec::new();
        for task in self
            .active_checks
            .drain(..)
            .chain(self.active_reads.drain(..))
            .chain(self.active_verifies.drain(..))
            .chain(self.finishing.drain(..))
        {
            task.cancel.store(true, Ordering::Release);
            to_join.push(task);
        }
        self.groups.clear();
        let chat_handles = self.chats.stop();
        for (name, profile) in &mut self.profiles {
            if matches!(profile.state, Some(ResultState::Refreshing)) {
                if profile.asked != 0 {
                    self.deferred.insert(name.clone());
                }
                profile.version = profile.version.wrapping_add(1);
                profile.state = None;
                profile.previous = None;
            }
        }
        for task in to_join {
            let _ = task.handle.join();
            if task.is_read {
                self.active_read_ids.remove(&task.id);
            }
        }
        self.active_read_ids.clear();
        for handle in chat_handles {
            let _ = handle.join();
        }
        while self.rx.try_recv().is_ok() {}
    }

    pub(in crate::tui::accounts) fn resume(
        &mut self,
        overview: Option<&str>,
        profiles: &[String],
        identities: &BTreeMap<String, String>,
        now: SystemTime,
    ) {
        if let Some(paused_at) = self.paused_at.take() {
            let paused_for = paused_at.elapsed();
            self.chats.resume(paused_for);
            for attempt in &mut self.attempts {
                attempt.due += paused_for;
            }
            for profile in self.profiles.values_mut() {
                if let Some(due) = &mut profile.due {
                    *due += paused_for;
                }
            }
        }
        self.paused = false;
        self.overview_profile = overview.map(str::to_owned);
        if self.usage_open {
            self.refresh(profiles, identities, now);
        } else if self.overview_started {
            self.refresh_overview(overview, identities, now);
        }
    }

    pub(in crate::tui::accounts) fn shutdown(&mut self) {
        self.paused = true;
        self.paused_at = None;
        self.usage_open = false;
        self.overview_started = false;
        self.check_queue.clear();
        self.groups.clear();
        let mut handles = Vec::new();
        for task in self
            .active_checks
            .drain(..)
            .chain(self.active_reads.drain(..))
            .chain(self.active_verifies.drain(..))
            .chain(self.finishing.drain(..))
        {
            task.cancel.store(true, Ordering::Release);
            handles.push(task.handle);
        }
        handles.extend(self.chats.stop());
        self.active_read_ids.clear();
        for profile in self.profiles.values_mut() {
            if matches!(profile.state, Some(ResultState::Refreshing)) {
                profile.version = profile.version.wrapping_add(1);
                profile.state = None;
            }
            profile.previous = None;
        }
        let deadline = Instant::now() + Duration::from_secs(3);
        for worker in handles {
            while !worker.is_finished() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(10));
            }
            if worker.is_finished() {
                let _ = worker.join();
            }
        }
        while self.rx.try_recv().is_ok() {}
    }

    #[cfg(test)]
    pub(in crate::tui::accounts) fn expire_cooldowns(&mut self) {
        self.age_asks(COOLDOWN);
    }

    #[cfg(test)]
    pub(in crate::tui::accounts) fn age_asks(&mut self, by: Duration) {
        for attempt in &mut self.attempts {
            attempt.at -= by;
        }
        for profile in self.profiles.values_mut() {
            if let Some(at) = &mut profile.signed_out_at {
                *at -= by;
            }
        }
        self.age_chat_asks(by);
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
                        .is_some_and(|verified| Some(verified) != account)
                    || (account.is_some()
                        && matches!(
                            profile.state,
                            Some(ResultState::Failed(LiveFailure::SignedOut))
                        )))
        });
        if discard {
            let existing_due = self.profile_due(name);
            self.discard(name);
            if let Some(profile) = self.profiles.get_mut(name) {
                if account.is_some() && profile.account.as_ref() != account {
                    profile.account = None;
                    profile.signed_out_at = None;
                }
                if profile.due.is_none() {
                    profile.due = existing_due;
                }
            }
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
                if claude_is_fresh(value, *observed, now) {
                    Row::Fresh(value.clone(), account.clone(), *observed)
                } else {
                    Row::Stale { age }
                }
            }
            None => Row::Unknown,
        }
    }

    pub(in crate::tui::accounts) fn card_claude(
        &self,
        name: &str,
        now: SystemTime,
    ) -> CardRow<LiveClaudeUsage, LiveAccount, LiveFailure> {
        if let Some(profile) = self.profiles.get(name)
            && matches!(profile.state, Some(ResultState::Refreshing))
        {
            if let Some((value, account, observed, identity)) = &profile.previous
                && profile
                    .account
                    .as_ref()
                    .is_none_or(|current| current == account)
                && claude_is_fresh(value, *observed, now)
            {
                return CardRow::Fresh {
                    value: value.clone(),
                    account: account.clone(),
                    observed: *observed,
                    identity: identity.clone(),
                    refreshing: true,
                };
            }
            return CardRow::Refreshing;
        }
        match self.fresh(name, now) {
            Row::Fresh(value, account, observed) => CardRow::Fresh {
                value,
                account,
                observed,
                identity: self
                    .profiles
                    .get(name)
                    .and_then(|profile| profile.identity.clone()),
                refreshing: false,
            },
            Row::Refreshing => CardRow::Refreshing,
            Row::Stale { age } => CardRow::Stale { age },
            Row::Failed(error) => CardRow::Failed(error),
            Row::Unknown => CardRow::Unknown,
        }
    }
}

fn claude_is_fresh(value: &LiveClaudeUsage, observed: SystemTime, now: SystemTime) -> bool {
    let age = elapsed(now, observed);
    let now_secs = now
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let reset = [value.five_hour, value.seven_day]
        .into_iter()
        .flatten()
        .any(|w| {
            w.resets_at.is_some_and(|reset| {
                crate::claude_accounts::roster::timestamp_reset_passed(reset, now_secs)
            })
        });
    age < FRESH && !reset
}

impl LiveUsage {
    pub(in crate::tui::accounts) fn discard_after_login(&mut self, name: &str) {
        self.discard(name);
        if let Some(profile) = self.profiles.get_mut(name) {
            profile.account = None;
            profile.signed_out_at = None;
            profile.due = None;
        }
    }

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
                profile.previous = None;
                profile.source = None;
            }
        }
        if let Some(profile) = self.profiles.get_mut(name) {
            profile.version = profile.version.wrapping_add(1);
            profile.state = None;
            profile.previous = None;
            profile.identity = None;
        }
    }
}

impl LiveUsage {
    pub(in crate::tui::accounts) fn identity(&self, name: &str) -> Option<&str> {
        self.profiles.get(name)?.identity.as_deref()
    }

    pub(in crate::tui::accounts) fn account_for_identity(
        &self,
        name: &str,
        identity: Option<&str>,
    ) -> Option<&LiveAccount> {
        let identity = identity?;
        let profile = self.profiles.get(name)?;
        (profile.identity.as_deref() == Some(identity))
            .then_some(profile.account.as_ref())
            .flatten()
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
        self.shift_chat_due(by);
        for attempt in &mut self.attempts {
            attempt.due -= by;
        }
        for profile in self.profiles.values_mut() {
            if let Some(due) = &mut profile.due {
                *due -= by;
            }
        }
    }

    #[cfg(test)]
    pub(in crate::tui::accounts) fn shift_paused_at(&mut self, by: Duration) {
        if let Some(at) = &mut self.paused_at {
            *at -= by;
        }
    }
}
