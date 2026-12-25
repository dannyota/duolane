use super::*;

impl LiveUsage {
    pub(super) fn poll(&mut self, now: SystemTime) {
        self.reap_finishing();
        while let Ok(event) = self.rx.try_recv() {
            match event {
                Event::Checked {
                    id,
                    mut open_epoch,
                    name,
                    version,
                    started_at,
                    cancelled,
                    mut force,
                    result,
                } => {
                    let active = self.take_active_check(id);
                    if active && !cancelled && !self.paused {
                        if self.usage_open && open_epoch != self.open_epoch {
                            open_epoch = self.open_epoch;
                            force = true;
                        }
                        self.checked_at(open_epoch, name, version, started_at, force, result, now);
                    }
                }
                Event::Started { id, at } => {
                    if let Some(group) = self
                        .groups
                        .iter_mut()
                        .find(|group| group.running && group.id == id)
                    {
                        group.started_at = Some(at);
                    }
                }
                Event::Read {
                    id,
                    name,
                    account,
                    started_at,
                    cancelled,
                    result,
                } => {
                    self.active_read_ids.remove(&id);
                    self.take_active_read(id);
                    let group = self
                        .groups
                        .iter()
                        .position(|group| group.running && group.id == id)
                        .map(|index| self.groups.remove(index).unwrap());
                    let Some(group) = group else {
                        continue;
                    };
                    if cancelled || self.paused || group.account != account {
                        continue;
                    }
                    let result = result.and_then(|(usage, identity)| {
                        if identity.as_deref().is_none_or(|id| {
                            self.profiles.get(&name).and_then(|p| p.identity.as_deref()) == Some(id)
                        }) {
                            Ok(usage)
                        } else {
                            Err(LiveFailure::NotAvailable)
                        }
                    });
                    let source = group.profiles.first().and_then(|(source, version)| {
                        self.profiles
                            .get(source)
                            .filter(|p| p.version == *version)
                            .and_then(|p| p.identity.clone().map(|id| (source.clone(), id)))
                    });
                    if let Some(at) = group.started_at {
                        let due = at + PERIOD;
                        self.attempts.retain(|a| a.account != group.account);
                        self.attempts.push(Attempt {
                            open_epoch: group.open_epoch,
                            source: name.clone(),
                            account: group.account.clone(),
                            at,
                            due,
                            result: None,
                            identity: self.profiles.get(&name).and_then(|p| p.identity.clone()),
                        });
                    } else {
                        let due = started_at + PERIOD;
                        for (profile_name, version) in &group.profiles {
                            if let Some(profile) = self
                                .profiles
                                .get_mut(profile_name)
                                .filter(|p| p.version == *version)
                            {
                                profile.due = Some(due);
                            }
                        }
                    }
                    let result = if source.is_some() {
                        result
                    } else {
                        Err(LiveFailure::NotAvailable)
                    };
                    self.completed(group, result, now, source);
                }
                Event::Verified {
                    id,
                    name,
                    version,
                    account,
                    started_at,
                    cancelled,
                    result,
                    usage,
                } => {
                    let active = self.take_active_verify(id);
                    if active
                        && !cancelled
                        && !self.paused
                        && let Some(profile) = self
                            .profiles
                            .get_mut(&name)
                            .filter(|p| p.version == version)
                    {
                        let due = started_at + PERIOD;
                        profile.previous = None;
                        profile.state = Some(match result {
                            Ok(found) if found == account => ResultState::Value(
                                usage.clone(),
                                account,
                                timestamp_time(usage.observed).unwrap_or(now),
                            ),
                            Ok(found) => {
                                profile.account = Some(found);
                                profile.due = Some(due);
                                ResultState::Failed(LiveFailure::NotAvailable)
                            }
                            Err(LiveFailure::SignedOut) => {
                                profile.account = None;
                                profile.signed_out_at = Some(started_at);
                                profile.due = Some(due);
                                ResultState::Failed(LiveFailure::SignedOut)
                            }
                            Err(error) => {
                                profile.due = Some(due);
                                ResultState::Failed(error)
                            }
                        });
                    }
                }
                Event::Chat {
                    id,
                    started_at,
                    cancelled,
                    reply,
                } => {
                    let active = self.take_active_chat(id);
                    if active && !cancelled && !self.paused {
                        self.chat_attempt = Some(
                            self.chat_attempt
                                .map_or(started_at, |prev| prev.max(started_at)),
                        );
                        self.chat_due = Some(started_at + PERIOD);
                        self.chat_previous = None;
                        if reply.sent.is_some() {
                            self.chat_bound = reply.sent;
                        }
                        match reply.result {
                            Ok(usage) => {
                                self.chat_tag = Some(usage.account_tag.clone());
                                self.chat_state = Some(ResultState::Value(
                                    usage.clone(),
                                    usage.account_tag,
                                    usage.observed_at,
                                ));
                            }
                            Err(error) => {
                                self.chat_tag = error.account_tag;
                                self.chat_state = Some(ResultState::Failed(error.failure));
                            }
                        }
                    }
                }
            }
        }
        self.start_queued_checks();
        self.start_queued_reads();
        self.reap_finishing();
    }

    pub(super) fn checked(
        &mut self,
        name: String,
        version: u64,
        started_at: Instant,
        force: bool,
        result: Result<LiveAccount, LiveFailure>,
        now: SystemTime,
    ) {
        self.checked_at(
            self.open_epoch,
            name,
            version,
            started_at,
            force,
            result,
            now,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn checked_at(
        &mut self,
        open_epoch: u64,
        name: String,
        version: u64,
        started_at: Instant,
        force: bool,
        result: Result<LiveAccount, LiveFailure>,
        now: SystemTime,
    ) {
        let Some(profile) = self
            .profiles
            .get_mut(&name)
            .filter(|p| p.version == version)
        else {
            return;
        };
        let account = match result {
            Ok(account) => account,
            Err(error) => {
                if error == LiveFailure::SignedOut {
                    profile.account = None;
                }
                profile.signed_out_at = Some(started_at);
                profile.due = Some(started_at + PERIOD);
                profile.previous = None;
                profile.state = Some(ResultState::Failed(error));
                return;
            }
        };
        if profile.account.as_ref() != Some(&account) {
            profile.previous = None;
        }
        profile.account = Some(account.clone());
        profile.signed_out_at = None;
        profile.due = None;
        if let Some(group) = self.groups.iter_mut().find(|g| g.account == account) {
            if !group.profiles.iter().any(|(existing, _)| existing == &name) {
                group.profiles.push((name, version));
            }
        } else if let Some(attempt) = self.attempts.iter().find(|a| {
            a.account == account
                && a.at.elapsed() < COOLDOWN
                && (!force || a.open_epoch == open_epoch)
        }) {
            if let Some(result) = &attempt.result {
                self.completed(
                    Group {
                        id: 0,
                        open_epoch,
                        account,
                        profiles: vec![(name, version)],
                        running: false,
                        started_at: None,
                    },
                    result.clone(),
                    now,
                    attempt
                        .identity
                        .clone()
                        .map(|id| (attempt.source.clone(), id)),
                );
            } else {
                profile.previous = None;
                profile.state = None;
            }
        } else {
            self.groups.push_back(Group {
                id: 0,
                open_epoch,
                account,
                profiles: vec![(name, version)],
                running: false,
                started_at: None,
            });
        }
    }

    pub(super) fn start_queued_checks(&mut self) {
        if self.paused {
            return;
        }
        while self.active_checks.len() < self.max_checks {
            let Some(queued) = self.check_queue.pop_front() else {
                break;
            };
            if Some(queued.name.as_str()) == self.blocked_profile.as_deref() {
                if let Some(profile) = self.profiles.get_mut(&queued.name)
                    && matches!(profile.state, Some(ResultState::Refreshing))
                {
                    profile.state = None;
                    profile.previous = None;
                }
                continue;
            }
            if !self
                .profiles
                .get(&queued.name)
                .is_some_and(|p| p.version == queued.version)
            {
                continue;
            }
            let id = self.next_id();
            let cancel = Arc::new(AtomicBool::new(false));
            let worker_cancel = cancel.clone();
            let check = self.check.clone();
            let tx = self.tx.clone();
            let name = queued.name.clone();
            let task_name = queued.name;
            let handle = std::thread::spawn(move || {
                if worker_cancel.load(Ordering::Acquire) {
                    return;
                }
                let started_at = Instant::now();
                queued.sequence.store(
                    crate::tui::account_details::next_sequence(),
                    Ordering::Relaxed,
                );
                let result = check(&name, &worker_cancel);
                let cancelled = worker_cancel.load(Ordering::Acquire);
                let _ = tx.send(Event::Checked {
                    id,
                    open_epoch: queued.open_epoch,
                    name,
                    version: queued.version,
                    started_at,
                    cancelled,
                    force: queued.force,
                    result,
                });
            });
            self.active_checks.push(RunningTask {
                id,
                name: task_name,
                cancel,
                handle,
                is_read: false,
            });
        }
    }

    fn start_queued_reads(&mut self) {
        if self.paused || !self.is_active() {
            return;
        }
        let mut to_start = Vec::new();
        for (index, group) in self.groups.iter().enumerate() {
            if self.active_read_ids.len() + to_start.len() >= 2 {
                break;
            }
            if group.running {
                continue;
            }
            let Some((name, _)) = group.profiles.first() else {
                continue;
            };
            if Some(name.as_str()) == self.blocked_profile.as_deref() {
                continue;
            }
            to_start.push((index, name.clone(), group.account.clone()));
        }
        for (index, name, account) in to_start {
            let id = self.next_id();
            let group = &mut self.groups[index];
            group.id = id;
            group.running = true;
            group.started_at = None;
            self.active_read_ids.insert(id);
            let cancel = Arc::new(AtomicBool::new(false));
            let worker_cancel = cancel.clone();
            let read = self.read.clone();
            let tx = self.tx.clone();
            let task_name = name.clone();
            let started_at = Instant::now();
            let handle = std::thread::spawn(move || {
                let (result, cancelled) = if worker_cancel.load(Ordering::Acquire) {
                    (Err(LiveFailure::NotAvailable), true)
                } else {
                    let result = read(&name, &account, &worker_cancel, &|| {
                        let _ = tx.send(Event::Started {
                            id,
                            at: Instant::now(),
                        });
                    });
                    (result, worker_cancel.load(Ordering::Acquire))
                };
                let _ = tx.send(Event::Read {
                    id,
                    name,
                    account,
                    started_at,
                    cancelled,
                    result,
                });
            });
            self.active_reads.push(RunningTask {
                id,
                name: task_name,
                cancel,
                handle,
                is_read: true,
            });
        }
    }

    fn completed(
        &mut self,
        group: Group,
        result: Result<LiveClaudeUsage, LiveFailure>,
        now: SystemTime,
        source: Option<(String, String)>,
    ) {
        if let Some(attempt) = self
            .attempts
            .iter_mut()
            .find(|a| a.account == group.account)
        {
            attempt.result = Some(result.clone());
        }
        let mut verifies = Vec::new();
        for (index, (name, version)) in group.profiles.into_iter().enumerate() {
            let Some(profile) = self
                .profiles
                .get_mut(&name)
                .filter(|p| p.version == version)
            else {
                continue;
            };
            profile.source = if result.is_ok() && !(index == 0 && group.running) {
                source.clone()
            } else {
                None
            };
            match &result {
                Err(error) => {
                    profile.previous = None;
                    profile.state = Some(ResultState::Failed(*error));
                }
                Ok(usage) if index == 0 && group.running => {
                    profile.previous = None;
                    profile.state = Some(ResultState::Value(
                        usage.clone(),
                        group.account.clone(),
                        timestamp_time(usage.observed).unwrap_or(now),
                    ));
                }
                Ok(usage) => {
                    if self.paused || Some(name.as_str()) == self.blocked_profile.as_deref() {
                        profile.previous = None;
                        profile.state = None;
                    } else {
                        verifies.push((name, version, group.account.clone(), usage.clone()));
                    }
                }
            }
        }
        for (name, version, account, usage) in verifies {
            let id = self.next_id();
            let cancel = Arc::new(AtomicBool::new(false));
            let worker_cancel = cancel.clone();
            let check = self.check.clone();
            let tx = self.tx.clone();
            let task_name = name.clone();
            let handle = std::thread::spawn(move || {
                if worker_cancel.load(Ordering::Acquire) {
                    return;
                }
                let started_at = Instant::now();
                let result = check(&name, &worker_cancel);
                let cancelled = worker_cancel.load(Ordering::Acquire);
                let _ = tx.send(Event::Verified {
                    id,
                    name,
                    version,
                    account,
                    started_at,
                    cancelled,
                    result,
                    usage,
                });
            });
            self.active_verifies.push(RunningTask {
                id,
                name: task_name,
                cancel,
                handle,
                is_read: false,
            });
        }
    }

    pub(super) fn profile_due(&self, name: &str) -> Option<Instant> {
        let profile = self.profiles.get(name)?;
        let account_due = profile.account.as_ref().and_then(|account| {
            self.attempts
                .iter()
                .find(|attempt| attempt.account == *account)
                .map(|attempt| attempt.due)
        });
        match (profile.due, account_due) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (a, b) => a.or(b),
        }
    }

    pub(super) fn is_profile_due(&self, name: &str, now: Instant) -> bool {
        if Some(name) == self.blocked_profile.as_deref() {
            return false;
        }
        let Some(profile) = self.profiles.get(name) else {
            return false;
        };
        if matches!(profile.state, Some(ResultState::Refreshing)) || self.has_inflight_profile(name)
        {
            return false;
        }
        self.profile_due(name).is_some_and(|at| now >= at)
    }

    pub(super) fn is_chat_due(&self, now: Instant) -> bool {
        self.chat_enabled
            && self.chat_running.is_none()
            && self.chat_due.is_some_and(|due| now >= due)
    }

    fn has_inflight_profile(&self, name: &str) -> bool {
        self.check_queue.iter().any(|q| q.name == name)
            || self.active_checks.iter().any(|t| t.name == name)
            || self.active_verifies.iter().any(|t| t.name == name)
            || self
                .groups
                .iter()
                .any(|g| g.profiles.iter().any(|(p, _)| p == name))
    }

    fn take_active_check(&mut self, id: u64) -> bool {
        if let Some(pos) = self.active_checks.iter().position(|t| t.id == id) {
            let task = self.active_checks.swap_remove(pos);
            self.finishing.push(task);
            true
        } else {
            false
        }
    }

    fn take_active_read(&mut self, id: u64) {
        if let Some(pos) = self.active_reads.iter().position(|t| t.id == id) {
            let task = self.active_reads.swap_remove(pos);
            self.finishing.push(task);
        }
    }

    fn take_active_verify(&mut self, id: u64) -> bool {
        if let Some(pos) = self.active_verifies.iter().position(|t| t.id == id) {
            let task = self.active_verifies.swap_remove(pos);
            self.finishing.push(task);
            true
        } else {
            false
        }
    }

    fn take_active_chat(&mut self, id: u64) -> bool {
        if self.chat_running.as_ref().is_some_and(|chat| chat.id == id) {
            if let Some(chat) = self.chat_running.take() {
                self.finishing_chats.push(chat.handle);
            }
            true
        } else {
            false
        }
    }
}
