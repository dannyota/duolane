use super::ask::used_by;
use super::*;
use crate::tui::ASK_JOIN;

impl LiveUsage {
    pub(super) fn poll(&mut self, now: SystemTime) {
        self.poll_events(now);
        self.run_kept();
    }

    pub(super) fn poll_events(&mut self, now: SystemTime) {
        self.reap_finishing();
        while let Ok(event) = self.rx.try_recv() {
            match event {
                Event::Checked {
                    id,
                    name,
                    version,
                    started_at,
                    cancelled,
                    result,
                } => {
                    let active = self.take_active_check(id);
                    if active && !cancelled && !self.paused {
                        self.checked(name, version, started_at, result, now);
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
                    let held_none = group.permission.held_none();
                    let late = group.permission.late();
                    let grant = self.cut_off_permission(&group.account, &group.permission);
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
                    let throttled = matches!(result, Err(LiveFailure::CheckThrottled(_)));
                    let unasked = throttled && held_none;
                    let wait = match &result {
                        Err(LiveFailure::CheckThrottled(wait)) => *wait,
                        _ => None,
                    };
                    let source = group.profiles.first().and_then(|(source, version)| {
                        self.profiles
                            .get(source)
                            .filter(|p| p.version == *version)
                            .and_then(|p| p.identity.clone().map(|id| (source.clone(), id)))
                    });
                    let result = if source.is_some() {
                        result
                    } else {
                        Err(LiveFailure::NotAvailable)
                    };
                    let disabled = self
                        .attempts
                        .iter()
                        .find(|a| {
                            throttled
                                && a.account == group.account
                                && matches!(a.result, Some(Err(LiveFailure::AccessDisabled)))
                        })
                        .map(|a| (a.source.clone(), a.identity.clone(), a.disabled_at));
                    let (origin, identity, result, disabled_at) = match disabled {
                        Some((origin, identity, disabled_at)) => (
                            origin,
                            identity,
                            Err(LiveFailure::AccessDisabled),
                            disabled_at,
                        ),
                        None => {
                            let identity =
                                self.profiles.get(&name).and_then(|p| p.identity.clone());
                            let disabled_at =
                                matches!(result, Err(LiveFailure::AccessDisabled)).then_some(now);
                            (name.clone(), identity, result, disabled_at)
                        }
                    };
                    if let Some(at) = group.started_at {
                        let earlier = self
                            .attempts
                            .iter()
                            .find(|a| a.account == group.account)
                            .and_then(|a| a.held_until)
                            .filter(|_| result.is_err());
                        let held_until = wait.and_then(|wait| at.checked_add(wait)).max(earlier);
                        self.attempts.retain(|a| a.account != group.account);
                        self.attempts.push(Attempt {
                            request: group.request,
                            source: origin,
                            account: group.account.clone(),
                            at,
                            due: at + PERIOD,
                            held_until,
                            result: Some(result.clone()),
                            identity,
                            unasked,
                            disabled_at,
                        });
                    } else {
                        for (profile_name, version) in &group.profiles {
                            if let Some(profile) = self
                                .profiles
                                .get_mut(profile_name)
                                .filter(|p| p.version == *version)
                            {
                                profile.fail(started_at);
                            }
                        }
                    }
                    if throttled && late {
                        self.ask_again(group, grant);
                        continue;
                    }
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
                        profile.previous = None;
                        profile.grant = None;
                        profile.state = Some(match result {
                            Ok(found) if found == account => ResultState::Value(
                                usage.clone(),
                                account,
                                timestamp_time(usage.observed).unwrap_or(now),
                            ),
                            Ok(found) => {
                                profile.disabled_at = None;
                                profile.account = Some(found);
                                profile.fail(started_at);
                                ResultState::Failed(LiveFailure::NotAvailable)
                            }
                            Err(LiveFailure::SignedOut) => {
                                profile.account = None;
                                profile.fail(started_at);
                                ResultState::Failed(LiveFailure::SignedOut)
                            }
                            Err(error) => {
                                profile.fail(started_at);
                                ResultState::Failed(error)
                            }
                        });
                    }
                }
                Event::Chat {
                    id,
                    cancelled,
                    reply,
                } => self.chat_replied(id, cancelled, reply),
            }
        }
        self.start_queued_checks();
        self.start_queued_reads();
        self.pump_chats();
        self.reap_finishing();
    }

    pub(super) fn checked(
        &mut self,
        name: String,
        version: u64,
        started_at: Instant,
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
        let grant = profile.grant.take();
        let account = match result {
            Ok(account) => account,
            Err(error) => {
                if error == LiveFailure::SignedOut {
                    profile.account = None;
                }
                profile.fail(started_at);
                profile.previous = None;
                profile.state = Some(ResultState::Failed(error));
                return;
            }
        };
        let grant = grant.filter(|_| {
            profile
                .account
                .as_ref()
                .is_none_or(|known| *known == account)
        });
        if profile.account.as_ref() != Some(&account) {
            profile.disabled_at = None;
            profile.previous = None;
        }
        profile.account = Some(account.clone());
        profile.failed = None;
        let asked = profile.asked;
        let signed_in = profile.signed_in;
        if let Some(group) = self.groups.iter_mut().find(|g| g.account == account) {
            group.request = group.request.max(asked);
            if let Some(grant) = grant {
                group.permission.grant(grant);
            }
            if !group.profiles.iter().any(|(existing, _)| existing == &name) {
                group.profiles.push((name, version));
            }
        } else if let Some(attempt) = self.attempts.iter().find(|a| {
            a.account == account
                && !grant.is_some_and(|grant| a.skips(grant, used_by(&self.used, Some(&account))))
                && if asked == 0 {
                    a.at.elapsed() < COOLDOWN || a.held()
                } else {
                    a.result.is_some()
                        && signed_in.is_none_or(|signed_in| a.at >= signed_in)
                        && (a.request >= asked || a.at.elapsed() < ASK_JOIN)
                }
        }) {
            let origin = attempt
                .identity
                .clone()
                .map(|id| (attempt.source.clone(), id));
            let held = attempt.held();
            if let Some(result) = attempt.result.clone() {
                self.completed(
                    Group {
                        id: 0,
                        request: asked,
                        account,
                        profiles: vec![(name, version)],
                        running: false,
                        started_at: None,
                        permission: Default::default(),
                    },
                    result,
                    now,
                    origin,
                );
            } else if asked == 0 && held {
                profile.previous = None;
                profile.state = Some(ResultState::Failed(LiveFailure::CheckThrottled(None)));
            } else {
                profile.clear();
            }
        } else {
            let permission = self.permission_for(&account, grant);
            self.groups.push_back(Group {
                id: 0,
                request: asked,
                account,
                profiles: vec![(name, version)],
                running: false,
                started_at: None,
                permission,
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
                if let Some(profile) = self.profiles.get_mut(&queued.name) {
                    profile.cut_off();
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
                    name,
                    version: queued.version,
                    started_at,
                    cancelled,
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
            let holders = self.holders_of(&account, &name);
            let group = &mut self.groups[index];
            group.id = id;
            group.running = true;
            group.started_at = None;
            let permission = group.permission.clone();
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
                    let started = || {
                        let _ = tx.send(Event::Started {
                            id,
                            at: Instant::now(),
                        });
                    };
                    let result = read(
                        &name,
                        &account,
                        &worker_cancel,
                        &started,
                        &permission,
                        &holders,
                    );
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

    fn ask_again(&mut self, mut group: Group, grant: Option<Stamp>) {
        group.id = 0;
        group.running = false;
        group.started_at = None;
        group.permission = self.permission_for(&group.account, grant);
        self.groups.push_front(group);
    }

    pub(super) fn permission_for(
        &self,
        account: &LiveAccount,
        grant: Option<Stamp>,
    ) -> Arc<Permission> {
        let used = used_by(&self.used, Some(account));
        Arc::new(Permission::carrying(grant, used))
    }

    pub(super) fn cut_off_permission(
        &mut self,
        account: &LiveAccount,
        permission: &Permission,
    ) -> Option<Stamp> {
        let (grant, used) = permission.cut_off();
        if let Some(used) = used {
            self.used.retain(|(other, _)| other != account);
            self.used.push((account.clone(), used));
        }
        grant
    }

    fn holders_of(&self, account: &LiveAccount, except: &str) -> Vec<String> {
        let checked = self
            .profiles
            .iter()
            .filter(|(_, profile)| profile.account.as_ref() == Some(account))
            .map(|(name, _)| name);
        let listed = self
            .holders
            .iter()
            .filter(|(_, other)| *other == account)
            .map(|(name, _)| name);
        let names: std::collections::BTreeSet<&String> = checked.chain(listed).collect();
        names
            .into_iter()
            .filter(|name| *name != except)
            .cloned()
            .collect()
    }

    fn completed(
        &mut self,
        group: Group,
        result: Result<LiveClaudeUsage, LiveFailure>,
        now: SystemTime,
        source: Option<(String, String)>,
    ) {
        let mut verifies = Vec::new();
        let disabled_at = self
            .attempts
            .iter()
            .find(|a| a.account == group.account)
            .and_then(|a| a.disabled_at)
            .unwrap_or(now);
        for (index, (name, version)) in group.profiles.into_iter().enumerate() {
            let held = self.paused || Some(name.as_str()) == self.blocked_profile.as_deref();
            let read_here = index == 0 && group.running;
            let Some(profile) = self
                .profiles
                .get_mut(&name)
                .filter(|p| p.version == version)
            else {
                continue;
            };
            if held && !read_here && result.is_ok() {
                profile.cut_off();
                continue;
            }
            profile.source = if result.is_ok() && !read_here {
                source.clone()
            } else {
                None
            };
            profile.answered = Some(Instant::now());
            profile.disabled_at =
                matches!(result, Err(LiveFailure::AccessDisabled)).then_some(disabled_at);
            match &result {
                Err(error) => {
                    profile.previous = None;
                    profile.state = Some(ResultState::Failed(*error));
                }
                Ok(usage) if read_here => {
                    profile.previous = None;
                    profile.state = Some(ResultState::Value(
                        usage.clone(),
                        group.account.clone(),
                        timestamp_time(usage.observed).unwrap_or(now),
                    ));
                }
                Ok(usage) => {
                    verifies.push((name, version, group.account.clone(), usage.clone()));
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

    fn profile_due(&self, profile: &Profile) -> Option<Instant> {
        let attempt = profile.account.as_ref().and_then(|account| {
            self.attempts
                .iter()
                .find(|attempt| attempt.account == *account)
        });
        let failed = profile.failed.as_ref();
        if profile.state.is_none() {
            let last = failed.map(|f| f.at).max(attempt.map(|a| a.at));
            let held = attempt.and_then(|a| a.held_until);
            return last.map(|at| at + COOLDOWN).max(held);
        }
        let held = attempt
            .filter(|_| !matches!(profile.state, Some(ResultState::Value(..))))
            .and_then(|a| a.held_until);
        failed.map(|f| f.due).max(attempt.map(|a| a.due)).max(held)
    }

    pub(super) fn is_profile_due(&self, name: &str, now: Instant) -> bool {
        if Some(name) == self.blocked_profile.as_deref() || self.has_inflight_profile(name) {
            return false;
        }
        let Some(profile) = self.profiles.get(name) else {
            return true;
        };
        !profile.refreshing() && self.profile_due(profile).is_none_or(|due| now >= due)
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
}
