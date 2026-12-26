use super::super::{ASK_JOIN, COOLDOWN, LiveUsage, Trigger};
use super::{Chats, Job, Member, askable, floor_passed, user_key};
use crate::codex_accounts::view::LoginBinding;

#[derive(Clone, Copy)]
pub(super) enum Sender<'a> {
    Kept,
    Pressed(Option<&'a LoginBinding>),
}

impl Chats {
    fn kept(&self, login: &LoginBinding) -> Option<Trigger> {
        self.slots.get(login).and_then(|slot| slot.kept)
    }

    pub(super) fn jobs(&self, sender: Sender<'_>, usage_open: bool) -> Vec<Job> {
        let Some(targets) = &self.targets else {
            let member = Member {
                binding: Default::default(),
                in_use: true,
                rejected: false,
            };
            return vec![Job {
                name: None,
                members: vec![member.clone()],
                sender: member,
                rank: Default::default(),
                shared: None,
            }];
        };
        let mut jobs: Vec<Job> = Vec::new();
        for target in targets.iter().filter(|target| askable(target)) {
            let member = Member {
                binding: target.binding.clone(),
                in_use: target.in_use,
                rejected: self.is_rejected(target.credential),
            };
            let chosen = match sender {
                Sender::Kept => self.kept(&member.binding) == Some(Trigger::Key),
                Sender::Pressed(focused) => focused == Some(&member.binding),
            };
            if member.rejected && !chosen && matches!(sender, Sender::Kept) {
                continue;
            }
            let name = (!target.in_use).then(|| target.name.clone());
            let shared = user_key(&target.binding);
            let rank = (!chosen, !target.in_use, member.rejected);
            let twin = jobs
                .iter_mut()
                .find(|job| shared.is_some() && job.shared == shared);
            let Some(job) = twin else {
                jobs.push(Job {
                    name,
                    members: vec![member.clone()],
                    sender: member,
                    rank,
                    shared,
                });
                continue;
            };
            if rank < job.rank {
                job.rank = rank;
                job.name = name;
                job.sender = member.clone();
            }
            match job
                .members
                .iter_mut()
                .find(|known| known.binding == member.binding)
            {
                Some(known) if member.in_use => *known = member,
                Some(_) => {}
                None => job.members.push(member),
            }
        }
        jobs.retain(|job| usage_open || job.in_use());
        jobs.sort_by_key(|job| !job.in_use());
        jobs
    }

    pub(super) fn asked(&self, job: &Job) -> Option<Trigger> {
        let kept = || {
            job.members
                .iter()
                .filter_map(|member| self.kept(&member.binding))
        };
        kept()
            .find(|trigger| *trigger == Trigger::Key)
            .or_else(|| kept().next())
    }

    pub(super) fn lacks_result(&self, job: &Job, usage_open: bool) -> bool {
        job.members
            .iter()
            .filter(|member| usage_open || member.in_use)
            .any(|member| {
                self.slots
                    .get(&member.binding)
                    .is_none_or(|slot| slot.state.is_none())
            })
    }

    fn keep(&mut self, job: &Job, trigger: Trigger) {
        for member in &job.members {
            let sends = job.sends(member);
            let slot = self.slots.entry(member.binding.clone()).or_default();
            if member.rejected && !sends {
                slot.drop_request();
                continue;
            }
            slot.begin();
            let by_key = trigger == Trigger::Key || slot.kept == Some(Trigger::Key);
            slot.kept = Some(if sends && by_key {
                Trigger::Key
            } else {
                Trigger::User
            });
        }
    }

    pub(super) fn drop_requests(&mut self, usage_open: bool) {
        let Some(targets) = &self.targets else {
            return;
        };
        for (login, slot) in &mut self.slots {
            let asked = targets.iter().any(|target| {
                let rejected = target
                    .credential
                    .is_some_and(|credential| self.rejected.contains(&credential));
                target.binding == *login
                    && askable(target)
                    && (usage_open || target.in_use)
                    && (!rejected || slot.kept == Some(Trigger::Key))
            });
            if !asked {
                slot.drop_request();
            }
        }
    }
}

impl LiveUsage {
    pub(in crate::tui::accounts) fn ask_signed_in_chat(&mut self, name: &str) {
        let targets = self.chats.targets.as_deref().unwrap_or_default();
        let Some(target) = targets.iter().find(|target| target.name == name) else {
            return;
        };
        let login = target.binding.clone();
        let jobs = self
            .chats
            .jobs(Sender::Pressed(Some(&login)), self.usage_open);
        let Some(job) = jobs.iter().find(|job| job.sender.binding == login) else {
            return;
        };
        self.chats.held.retain(|held| held.binding != login);
        for key in job.floors() {
            if let Some(clock) = self.chats.clocks.get_mut(&key) {
                clock.asked = None;
            }
        }
        self.chats.keep(job, Trigger::Key);
    }

    pub(in crate::tui::accounts) fn ask_chat(&mut self, trigger: Trigger) {
        self.ask_chat_from(trigger, None);
    }

    pub(in crate::tui::accounts) fn ask_chat_from(
        &mut self,
        trigger: Trigger,
        focused: Option<&LoginBinding>,
    ) {
        if !self.chats.enabled || self.paused || !self.is_active() {
            return;
        }
        let sender = match trigger {
            Trigger::Key => Sender::Pressed(focused),
            Trigger::User | Trigger::Auto => Sender::Kept,
        };
        for job in self.chats.jobs(sender, self.usage_open) {
            if trigger == Trigger::Auto {
                if floor_passed(&self.chats.clocks, &job, COOLDOWN)
                    && let Some(clock) = self.chats.clocks.get_mut(&job.primary())
                {
                    clock.due = None;
                }
            } else if floor_passed(&self.chats.clocks, &job, ASK_JOIN)
                && !self.chats.flying(&job)
                && !self.chats.waits(&job, ASK_JOIN)
            {
                self.chats.keep(&job, trigger);
            }
        }
        self.pump_chats();
    }
}
