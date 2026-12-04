use super::*;

impl LiveUsage {
    pub(super) fn poll(&mut self, now: SystemTime) {
        while let Ok(event) = self.rx.try_recv() {
            match event {
                Event::Checked {
                    epoch,
                    name,
                    version,
                    started_at,
                    cancelled,
                    force,
                    result,
                } => {
                    if self.open && epoch == self.epoch {
                        self.checked(name, version, started_at, force, result, now);
                    } else if !cancelled
                        && result.is_err()
                        && let Some(profile) = self
                            .profiles
                            .get_mut(&name)
                            .filter(|p| p.version == version)
                    {
                        profile.signed_out_at = Some(
                            profile
                                .signed_out_at
                                .map_or(started_at, |prev| prev.max(started_at)),
                        );
                    }
                }
                Event::Started { epoch, account, at } => {
                    if let Some(group) = self
                        .groups
                        .iter_mut()
                        .find(|g| g.running && g.epoch == epoch && g.account == account)
                    {
                        group.started_at = Some(at);
                    }
                }
                Event::Read {
                    epoch,
                    name,
                    account,
                    cancelled,
                    result,
                } => {
                    let result = result.and_then(|(usage, identity)| {
                        if identity.as_deref().is_none_or(|id| {
                            self.profiles.get(&name).and_then(|p| p.identity.as_deref()) == Some(id)
                        }) {
                            Ok(usage)
                        } else {
                            Err(LiveFailure::NotAvailable)
                        }
                    });
                    self.running = self.running.saturating_sub(1);
                    if let Some(index) = self
                        .groups
                        .iter()
                        .position(|g| g.running && g.epoch == epoch && g.account == account)
                    {
                        let group = self.groups.remove(index).unwrap();
                        let source = group.profiles.first().and_then(|(source, version)| {
                            self.profiles
                                .get(source)
                                .filter(|p| p.version == *version)
                                .and_then(|p| p.identity.clone().map(|id| (source.clone(), id)))
                        });
                        if self.open && epoch == self.epoch {
                            if let Some(at) = group.started_at {
                                self.attempts.retain(|a| a.account != group.account);
                                self.attempts.push(Attempt {
                                    epoch: group.epoch,
                                    source: name.clone(),
                                    account: group.account.clone(),
                                    at,
                                    result: None,
                                    identity: self
                                        .profiles
                                        .get(&name)
                                        .and_then(|p| p.identity.clone()),
                                });
                            }
                            let result = if source.is_some() {
                                result
                            } else {
                                Err(LiveFailure::NotAvailable)
                            };
                            self.completed(group, result, now, source);
                        } else if !cancelled && let Some(at) = group.started_at {
                            if let Some(existing) = self
                                .attempts
                                .iter_mut()
                                .find(|a| a.account == group.account)
                            {
                                if at > existing.at {
                                    existing.epoch = group.epoch;
                                    existing.at = at;
                                    existing.result = None;
                                }
                            } else {
                                self.attempts.push(Attempt {
                                    epoch: group.epoch,
                                    source: name.clone(),
                                    account: group.account.clone(),
                                    at,
                                    result: None,
                                    identity: self
                                        .profiles
                                        .get(&name)
                                        .and_then(|p| p.identity.clone()),
                                });
                            }
                        }
                    }
                }
                Event::Verified {
                    epoch,
                    name,
                    version,
                    account,
                    started_at,
                    cancelled,
                    result,
                    usage,
                } => {
                    if self.open && epoch == self.epoch {
                        if let Some(profile) = self
                            .profiles
                            .get_mut(&name)
                            .filter(|p| p.version == version)
                        {
                            profile.state = Some(match result {
                                Ok(found) if found == account => ResultState::Value(
                                    usage.clone(),
                                    account,
                                    timestamp_time(usage.observed).unwrap_or(now),
                                ),
                                Ok(found) => {
                                    profile.account = Some(found);
                                    ResultState::Failed(LiveFailure::NotAvailable)
                                }
                                Err(LiveFailure::SignedOut) => {
                                    profile.account = None;
                                    profile.signed_out_at = Some(started_at);
                                    ResultState::Failed(LiveFailure::SignedOut)
                                }
                                Err(error) => ResultState::Failed(error),
                            });
                        }
                    } else if !cancelled
                        && matches!(result, Err(LiveFailure::SignedOut))
                        && let Some(profile) = self
                            .profiles
                            .get_mut(&name)
                            .filter(|p| p.version == version)
                    {
                        profile.signed_out_at = Some(
                            profile
                                .signed_out_at
                                .map_or(started_at, |prev| prev.max(started_at)),
                        );
                    }
                }
                Event::Chat {
                    epoch,
                    started_at,
                    cancelled,
                    result,
                } => {
                    if !cancelled {
                        self.chat_attempt = Some(
                            self.chat_attempt
                                .map_or(started_at, |prev| prev.max(started_at)),
                        );
                    }
                    if self.open && epoch == self.epoch {
                        self.chat_running = false;
                        self.chat_cancel.take();
                        match result {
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
                Event::Agy {
                    epoch,
                    started_at,
                    cancelled,
                    result,
                } => {
                    if !cancelled {
                        self.agy_attempt = Some(
                            self.agy_attempt
                                .map_or(started_at, |prev| prev.max(started_at)),
                        );
                    }
                    if self.open && epoch == self.epoch {
                        self.agy_running = false;
                        self.agy_cancel.take();
                        self.agy_state = Some(match result {
                            Ok(usage) => {
                                let observed = usage.observed_at;
                                ResultState::Value(usage, (), observed)
                            }
                            Err(error) => ResultState::Failed(error),
                        });
                    }
                }
            }
        }
        self.start_queued();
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
                profile.state = Some(ResultState::Failed(error));
                return;
            }
        };
        profile.account = Some(account.clone());
        profile.signed_out_at = None;
        if let Some(group) = self
            .groups
            .iter_mut()
            .find(|g| g.epoch == self.epoch && g.account == account)
        {
            group.profiles.push((name, version));
        } else if let Some(attempt) = self.attempts.iter().find(|a| {
            a.account == account && a.at.elapsed() < COOLDOWN && (!force || a.epoch == self.epoch)
        }) {
            if let Some(result) = &attempt.result {
                self.completed(
                    Group {
                        epoch: self.epoch,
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
                profile.state = None;
            }
        } else {
            self.groups.push_back(Group {
                epoch: self.epoch,
                account,
                profiles: vec![(name, version)],
                running: false,
                started_at: None,
            });
        }
    }

    fn start_queued(&mut self) {
        if !self.open {
            return;
        }
        for group in &mut self.groups {
            if self.running >= 2 {
                break;
            }
            if group.running {
                continue;
            }
            let Some((name, _)) = group.profiles.first() else {
                continue;
            };
            let (name, account, epoch) = (name.clone(), group.account.clone(), self.epoch);
            group.running = true;
            group.started_at = None;
            self.running += 1;
            let (read, cancel, tx) = (self.read.clone(), self.cancel.clone(), self.tx.clone());
            if let Some(work) = &self.work {
                let _ = work.send(Box::new(move || {
                    let (result, cancelled) = if cancel.load(Ordering::Relaxed) {
                        (Err(LiveFailure::NotAvailable), true)
                    } else {
                        let result = read(&name, &account, &cancel, &|| {
                            let _ = tx.send(Event::Started {
                                epoch,
                                account: account.clone(),
                                at: Instant::now(),
                            });
                        });
                        (result, cancel.load(Ordering::Relaxed))
                    };
                    let _ = tx.send(Event::Read {
                        epoch,
                        name,
                        account,
                        cancelled,
                        result,
                    });
                }));
            }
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
                Err(error) => profile.state = Some(ResultState::Failed(*error)),
                Ok(usage) if index == 0 && group.running => {
                    profile.state = Some(ResultState::Value(
                        usage.clone(),
                        group.account.clone(),
                        timestamp_time(usage.observed).unwrap_or(now),
                    ))
                }
                Ok(usage) => {
                    let (check, cancel, tx, account, usage, epoch) = (
                        self.check.clone(),
                        self.cancel.clone(),
                        self.tx.clone(),
                        group.account.clone(),
                        usage.clone(),
                        self.epoch,
                    );
                    if let Some(work) = &self.work {
                        let _ = work.send(Box::new(move || {
                            if cancel.load(Ordering::Relaxed) {
                                return;
                            }
                            let started_at = Instant::now();
                            let result = check(&name, &cancel);
                            let cancelled = cancel.load(Ordering::Relaxed);
                            let _ = tx.send(Event::Verified {
                                epoch,
                                name,
                                version,
                                account,
                                started_at,
                                cancelled,
                                result,
                                usage,
                            });
                        }));
                    }
                }
            }
        }
    }
}
