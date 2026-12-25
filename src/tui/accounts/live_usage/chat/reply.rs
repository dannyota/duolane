use super::super::{LiveUsage, ResultState};
use super::{ChatReply, Chats, FloorKey, Held, Job, Member, RunningChat, slot_key, user_key};
use crate::codex_accounts::HomeIdentity;
use crate::providers::codex::live_usage::LiveChatGptFailure;
use std::collections::HashSet;
use std::time::Instant;

fn rejected(reply: &ChatReply) -> bool {
    matches!(&reply.result, Err(error) if error.failure == LiveChatGptFailure::LoginRejected)
}

impl Chats {
    fn mark(&mut self, reply: &ChatReply) {
        if self.targets.is_none() {
            return;
        }
        if reply.result.is_ok() {
            self.rejected
                .retain(|marked| Some(*marked) != reply.sent_with);
        } else if rejected(reply)
            && let Some(credential) = reply.rejected
            && !self.is_rejected(Some(credential))
        {
            self.rejected.push(credential);
        }
    }

    fn refile(
        &mut self,
        run: &RunningChat,
        home: &Option<HomeIdentity>,
        reply: &ChatReply,
    ) -> Option<Job> {
        self.restore(run);
        self.held = Some(Held {
            binding: run.job.sender.binding.clone(),
            in_use: run.job.sender.in_use,
            since: run.started_at,
        });
        let targets = || self.targets.iter().flatten();
        let row = reply
            .sent
            .as_ref()
            .and_then(|sent| targets().find(|target| slot_key(&target.binding) == slot_key(sent)))
            .or_else(|| targets().find(|target| target.binding.home == *home));
        let binding = reply
            .sent
            .clone()
            .or_else(|| row.map(|target| target.binding.clone()))?;
        let sender = Member {
            slot: slot_key(&binding),
            in_use: row.is_some_and(|target| target.in_use),
            binding,
        };
        let job = Job {
            name: None,
            shared: user_key(&sender.binding),
            members: vec![sender.clone()],
            sender,
        };
        let floors = job.floors();
        if self
            .running
            .iter()
            .any(|other| other.job.floors().iter().any(|key| floors.contains(key)))
        {
            return None;
        }
        for key in floors {
            let clock = self.clocks.entry(key).or_default();
            clock.asked = clock.asked.max(Some(run.started_at));
            clock.due = Some(run.started_at + super::super::PERIOD);
        }
        let slot = self.slots.entry(job.sender.slot.clone()).or_default();
        slot.bound = Some(job.sender.binding.clone());
        Some(job)
    }

    fn file(&mut self, job: &Job, started_at: Instant, reply: &ChatReply) {
        let marked = self.targets.is_some() && rejected(reply);
        let due = Some(started_at + super::super::PERIOD);
        if let Some(clock) = self.clocks.get_mut(&job.primary()) {
            clock.due = if marked { None } else { due };
        }
        if reply.result.is_ok()
            && let Some(key) = user_key(reply.sent.as_ref().unwrap_or(&job.sender.binding))
        {
            self.clocks.entry(key).or_default().due = due;
        }
        let other_login = reply
            .sent
            .as_ref()
            .is_some_and(|sent| *sent != job.sender.binding);
        for member in &job.members {
            let is_sender = member.slot == job.sender.slot;
            let Some(slot) = self.slots.get_mut(&member.slot) else {
                continue;
            };
            slot.previous = None;
            if is_sender && let Some(sent) = &reply.sent {
                slot.bound = Some(sent.clone());
            }
            let withheld = !is_sender && other_login;
            match &reply.result {
                Ok(usage) if !withheld => {
                    slot.tag = Some(usage.account_tag.clone());
                    slot.state = Some(ResultState::Value(
                        usage.clone(),
                        usage.account_tag.clone(),
                        usage.observed_at,
                    ));
                }
                Err(error)
                    if !withheld
                        && !marked
                        && error.failure != LiveChatGptFailure::LoginChanged =>
                {
                    slot.tag = error.account_tag.clone();
                    slot.state = Some(ResultState::Failed(error.failure));
                }
                _ => slot.state = None,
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
            .map(|target| slot_key(&target.binding))
            .chain(jobs().flat_map(|job| job.members.iter().map(|member| member.slot.clone())))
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
        if targets.iter().all(|target| target.credential.is_some()) {
            self.rejected.retain(|marked| {
                targets
                    .iter()
                    .any(|target| target.credential == Some(*marked))
            });
        }
        self.slots.retain(|key, _| slots.contains(key));
        self.by_key.retain(|key| slots.contains(key));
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
        if cancelled || self.paused {
            self.chats.restore(&run);
        } else {
            let home = reply
                .home
                .clone()
                .unwrap_or_else(|| run.job.sender.slot.0.clone());
            self.chats.mark(&reply);
            let elsewhere = match &reply.sent {
                Some(sent) => slot_key(sent) != run.job.sender.slot,
                None => home != run.job.sender.slot.0,
            };
            if self.chats.targets.is_some() && elsewhere {
                if let Some(job) = self.chats.refile(&run, &home, &reply) {
                    self.chats.file(&job, run.started_at, &reply);
                }
            } else {
                self.chats.file(&run.job, run.started_at, &reply);
            }
        }
        self.chats.finishing.push(run.handle);
    }
}
