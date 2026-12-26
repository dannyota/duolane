use super::super::{LiveUsage, ResultState};
use super::{ChatReply, Chats, FloorKey, Held, Job, RunningChat, askable, user_key};
use crate::codex_accounts::view::LoginBinding;
use crate::providers::codex::live_usage::{LiveChatGptFailure, LoginRecord};
use std::collections::HashSet;
use std::time::Instant;

fn rejected(reply: &ChatReply) -> bool {
    matches!(&reply.result, Err(error) if error.failure == LiveChatGptFailure::LoginRejected)
}

impl Chats {
    fn mark(&mut self, reply: &ChatReply) {
        let Some(credential) = reply.login.as_ref().and_then(LoginRecord::credential) else {
            return;
        };
        if self.targets.is_none() {
            return;
        }
        if reply.result.is_ok() {
            self.rejected.retain(|marked| *marked != credential);
        } else if rejected(reply) && !self.is_rejected(Some(credential)) {
            self.rejected.push(credential);
        }
    }

    fn destination(&self, record: Option<&LoginRecord>) -> Option<LoginBinding> {
        let Some(targets) = &self.targets else {
            return Some(Default::default());
        };
        let record = record?;
        if let Some(login) = record.login() {
            return Some(login.clone());
        }
        let in_home = || {
            targets
                .iter()
                .filter(|target| target.binding.home == *record.home())
        };
        in_home()
            .find(|target| target.in_use)
            .or_else(|| in_home().next())
            .map(|target| target.binding.clone())
    }

    fn hold(&mut self, run: &RunningChat) {
        self.held.push(Held {
            binding: run.job.sender.binding.clone(),
            in_use: run.job.sender.in_use,
            since: run.started_at,
        });
    }

    fn file(&mut self, login: LoginBinding, started_at: Instant, reply: &ChatReply) {
        let marked = self.targets.is_some() && rejected(reply);
        let user = user_key(&login);
        let own = FloorKey::Slot(login.clone());
        let keys = [user.clone().unwrap_or_else(|| own.clone()), own];
        let flying: Vec<FloorKey> = self
            .running
            .iter()
            .flat_map(|run| run.job.floors())
            .collect();
        let shared_flying = flying.contains(&keys[0]);
        let own_flying = flying.contains(&keys[1]);
        for key in keys {
            let due = !marked && !flying.contains(&key);
            let clock = self.clocks.entry(key).or_default();
            clock.asked = clock.asked.max(Some(started_at));
            if due {
                clock.due = Some(started_at + super::super::PERIOD);
            }
        }
        if own_flying {
            return;
        }
        for target in self.targets.iter().flatten() {
            let shares = !marked && !shared_flying && user.is_some();
            if (target.binding == login || (shares && user_key(&target.binding) == user))
                && let Some(slot) = self.slots.get_mut(&target.binding)
            {
                slot.drop_request();
            }
        }
        let mut logins = vec![login];
        if user.is_some() && !marked && !shared_flying {
            logins.extend(
                self.targets
                    .iter()
                    .flatten()
                    .filter(|target| askable(target) && !self.is_rejected(target.credential))
                    .filter(|target| user_key(&target.binding) == user)
                    .map(|target| target.binding.clone()),
            );
        }
        let tag = reply.login.as_ref().and_then(LoginRecord::tag);
        for login in logins {
            let slot = self.slots.entry(login).or_default();
            slot.previous = None;
            match &reply.result {
                Ok(usage) => {
                    slot.tag = Some(usage.account_tag.clone());
                    slot.state = Some(ResultState::Value(
                        usage.clone(),
                        usage.account_tag.clone(),
                        usage.observed_at,
                    ));
                }
                Err(error) if !marked && error.failure != LiveChatGptFailure::LoginChanged => {
                    slot.tag = tag.map(str::to_owned);
                    slot.state = Some(ResultState::Failed(error.failure));
                }
                Err(_) => slot.state = None,
            }
        }
    }

    fn answer(&mut self, job: &Job, login: Option<&LoginBinding>, reply: &ChatReply) {
        let credential = reply.login.as_ref().and_then(LoginRecord::credential);
        let failure = match &reply.result {
            _ if login.is_some_and(|login| *login != job.sender.binding) => {
                LiveChatGptFailure::LoginChanged
            }
            Ok(_) => LiveChatGptFailure::LoginChanged,
            Err(_) if rejected(reply) && self.is_rejected(credential) => return,
            Err(error) => error.failure,
        };
        for member in &job.members {
            let rejected = self.targets.iter().flatten().any(|target| {
                target.binding == member.binding && self.is_rejected(target.credential)
            });
            if rejected {
                continue;
            }
            let slot = self.slots.entry(member.binding.clone()).or_default();
            if slot.state.is_none() {
                slot.tag = None;
                slot.state = Some(ResultState::Failed(failure));
            }
        }
    }

    pub(super) fn prune(&mut self) {
        let Some(targets) = &self.targets else {
            return;
        };
        let jobs = || self.running.iter().map(|run| &run.job);
        let slots: HashSet<_> = targets
            .iter()
            .map(|target| target.binding.clone())
            .chain(jobs().flat_map(|job| job.members.iter().map(|member| member.binding.clone())))
            .collect();
        let floors: HashSet<FloorKey> = slots
            .iter()
            .cloned()
            .map(FloorKey::Slot)
            .chain(
                targets
                    .iter()
                    .filter_map(|target| user_key(&target.binding)),
            )
            .chain(jobs().flat_map(Job::floors))
            .collect();
        if self.complete && targets.iter().all(|target| target.credential.is_some()) {
            self.rejected.retain(|marked| {
                targets
                    .iter()
                    .any(|target| target.credential == Some(*marked))
            });
        }
        self.slots.retain(|key, _| {
            slots.contains(key)
                || self
                    .clocks
                    .get(&FloorKey::Slot(key.clone()))
                    .and_then(|clock| clock.asked)
                    .is_some_and(|asked| asked.elapsed() < super::super::COOLDOWN)
        });
        self.clocks.retain(|key, clock| {
            if floors.contains(key) {
                return true;
            }
            clock.due = None;
            clock
                .asked
                .is_some_and(|asked| asked.elapsed() < super::super::COOLDOWN)
        });
    }
}

impl LiveUsage {
    pub(in crate::tui::accounts) fn chat_replied(
        &mut self,
        id: u64,
        cancelled: bool,
        reply: ChatReply,
    ) {
        let Some(index) = self.chats.running.iter().position(|run| run.id == id) else {
            return;
        };
        let run = self.chats.running.remove(index);
        self.chats.restore(&run, None);
        if !(cancelled || self.paused) {
            self.chats.mark(&reply);
            self.chats.drop_requests(self.usage_open);
            let login = self.chats.destination(reply.login.as_ref());
            if login.as_ref() != Some(&run.job.sender.binding) {
                self.chats.hold(&run);
                if let Some(clock) = self.chats.clocks.get_mut(&run.job.primary()) {
                    clock.due = None;
                }
            }
            if let Some(login) = login.clone() {
                self.chats.file(login, run.started_at, &reply);
            }
            self.chats.answer(&run.job, login.as_ref(), &reply);
        }
        self.chats.finishing.push(run.handle);
    }
}
