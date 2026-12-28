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

    fn detach(&mut self, name: &str) -> Vec<RunningTask> {
        self.check_queue.retain(|queued| queued.name != name);
        let mut tasks = Vec::new();
        for running in [&mut self.active_checks, &mut self.active_verifies] {
            tasks.extend(running.extract_if(.., |task| task.name == name));
        }
        let mut returned = None;
        for mut group in std::mem::take(&mut self.groups) {
            let member = group.profiles.iter().any(|(p, _)| p == name);
            let leads = group.profiles.first().is_some_and(|(p, _)| p == name);
            if group.running && leads {
                let id = group.id;
                for task in self.active_reads.extract_if(.., |task| task.id == id) {
                    task.cancel.store(true, Ordering::Release);
                    tasks.push(task);
                }
                let grant = self.cut_off_permission(&group.account, &group.permission);
                group.permission = self.permission_for(&group.account, grant);
                group.id = 0;
                group.running = false;
                group.started_at = None;
            }
            group.profiles.retain(|(profile, _)| profile != name);
            if !group.profiles.is_empty() {
                self.groups.push_back(group);
            } else if member {
                returned = self.cut_off_permission(&group.account, &group.permission);
            }
        }
        if let Some(profile) = self.profiles.get_mut(name) {
            profile.grant = returned.or(profile.grant);
        }
        for task in &tasks {
            task.cancel.store(true, Ordering::Release);
        }
        tasks
    }

    pub(in crate::tui::accounts) fn stop_profile(&mut self, name: &str) {
        self.poll_events(SystemTime::now());
        let mut tasks = self.detach(name);
        for task in self.finishing.extract_if(.., |task| task.name == name) {
            task.cancel.store(true, Ordering::Release);
            tasks.push(task);
        }
        if let Some(profile) = self.profiles.get_mut(name) {
            profile.cut_off();
        }
        for task in tasks {
            let _ = task.handle.join();
            if task.is_read {
                self.active_read_ids.remove(&task.id);
            }
        }
        self.poll_events(SystemTime::now());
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
        for group in std::mem::take(&mut self.groups) {
            self.cut_off_permission(&group.account, &group.permission);
        }
        let chat_handles = self.chats.stop();
        for profile in self.profiles.values_mut() {
            profile.grant = None;
            profile.cut_off();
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
                if let Some(failed) = &mut profile.failed {
                    failed.due += paused_for;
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
            if profile.refreshing() {
                profile.version = profile.version.wrapping_add(1);
                profile.clear();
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
            if let Some(at) = &mut attempt.disabled_at {
                *at -= by;
            }
        }
        for (_, used) in &mut self.used {
            used.at -= by;
        }
        for group in &self.groups {
            group.permission.age(by);
        }
        for profile in self.profiles.values_mut() {
            if let Some(grant) = &mut profile.grant {
                grant.at -= by;
            }
            if let Some(at) = &mut profile.disabled_at {
                *at -= by;
            }
            if let Some(failed) = &mut profile.failed {
                failed.at -= by;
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
        match account {
            Some(account) => self.holders.insert(name.to_owned(), account.clone()),
            None => self.holders.remove(name),
        };
        let Some(profile) = self.profiles.get(name) else {
            return;
        };
        let checked = profile.sequence.load(Ordering::Relaxed);
        if checked == 0 || sequence <= checked || profile.refreshing() {
            return;
        }
        let signed_out = matches!(
            profile.state,
            Some(ResultState::Failed(LiveFailure::SignedOut))
        );
        let changed = profile.account.is_some() && profile.account.as_ref() != account;
        if !changed && !(signed_out && account.is_some()) {
            return;
        }
        self.discard(name);
        if let Some(profile) = self.profiles.get_mut(name) {
            profile.account = None;
            if account.is_none() {
                profile.fail(Instant::now());
                profile.state = Some(ResultState::Failed(LiveFailure::SignedOut));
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
    fn hand_over_attempts(&mut self, name: &str) {
        for attempt in self.attempts.iter_mut().filter(|a| a.source == name) {
            let disabled = matches!(attempt.result, Some(Err(LiveFailure::AccessDisabled)));
            let heir = self.profiles.iter().find(|(other, profile)| {
                disabled
                    && *other != name
                    && profile.account.as_ref() == Some(&attempt.account)
                    && matches!(
                        profile.state,
                        Some(ResultState::Failed(LiveFailure::AccessDisabled))
                    )
            });
            match heir {
                Some((other, profile)) => {
                    attempt.source.clone_from(other);
                    attempt.identity.clone_from(&profile.identity);
                }
                None => attempt.result = None,
            }
        }
    }

    pub(in crate::tui::accounts) fn discard(&mut self, name: &str) {
        self.hand_over_attempts(name);
        let led = self
            .groups
            .iter()
            .find(|group| group.profiles.first().is_some_and(|(lead, _)| lead == name))
            .map(|group| (group.account.clone(), group.permission.clone()));
        if let Some((account, permission)) = led {
            self.cut_off_permission(&account, &permission);
        }
        self.holders.remove(name);
        let tasks = self.detach(name);
        self.finishing.extend(tasks);
        if let Some(profile) = self.profiles.get_mut(name) {
            profile.grant = None;
        }
        for profile in self.profiles.values_mut() {
            if profile
                .source
                .as_ref()
                .is_some_and(|(source, _)| source == name)
            {
                profile.forget_value();
            }
        }
        if let Some(profile) = self.profiles.get_mut(name) {
            profile.forget_value();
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
    pub(in crate::tui::accounts) fn access_disabled(&self) -> Vec<(String, SystemTime)> {
        self.profiles
            .iter()
            .filter(|(_, profile)| {
                matches!(
                    profile.state,
                    Some(ResultState::Failed(LiveFailure::AccessDisabled))
                )
            })
            .filter_map(|(name, profile)| Some((name.clone(), profile.disabled_at?)))
            .collect()
    }

    pub(in crate::tui::accounts) fn lift_access_disabled(&mut self, name: &str) {
        let Some((account, since)) = self
            .profiles
            .get(name)
            .and_then(|p| Some((p.account.clone()?, p.disabled_at?)))
        else {
            return;
        };
        let lifted = LiveFailure::CheckThrottled(None);
        for profile in self.profiles.values_mut() {
            if profile.account.as_ref() == Some(&account)
                && profile.disabled_at.is_some_and(|at| at <= since)
                && matches!(
                    profile.state,
                    Some(ResultState::Failed(LiveFailure::AccessDisabled))
                )
            {
                profile.state = Some(ResultState::Failed(lifted));
            }
        }
        for attempt in self.attempts.iter_mut().filter(|a| a.account == account) {
            if attempt.disabled_at.is_some_and(|at| at <= since)
                && matches!(attempt.result, Some(Err(LiveFailure::AccessDisabled)))
            {
                attempt.result = Some(Err(lifted));
                attempt.disabled_at = None;
            }
        }
    }

    pub(in crate::tui::accounts) fn set_profiles(
        &mut self,
        profiles: &[String],
        identities: &BTreeMap<String, String>,
    ) {
        if self.usage_open {
            self.selected = profiles.to_vec();
        }
        self.set_identities(identities);
    }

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
            if let Some(failed) = &mut profile.failed {
                failed.due -= by;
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
