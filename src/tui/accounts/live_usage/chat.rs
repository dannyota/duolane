use super::{Event, LiveUsage, ResultState, Trigger};
use crate::codex_accounts::view::{LoginBinding, State};
use crate::providers::codex::live_usage::{LiveChatGptFailure, LiveChatGptUsage};
use crate::providers::codex::sources::CredentialId;
use crate::tui::ASK_JOIN;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};
use tokio::sync::watch;

pub(in crate::tui::accounts) use crate::providers::codex::live_usage::LiveReply as ChatReply;

const CALLS: usize = 2;

pub(super) type ReadChat = dyn Fn(ChatAsk, watch::Receiver<bool>) -> ChatReply + Send + Sync;

pub(in crate::tui::accounts) enum ChatAsk {
    InUse,
    Saved(String),
}

pub(in crate::tui::accounts) struct ChatTarget {
    pub(in crate::tui::accounts) name: String,
    pub(in crate::tui::accounts) binding: LoginBinding,
    pub(in crate::tui::accounts) credential: Option<CredentialId>,
    pub(in crate::tui::accounts) in_use: bool,
    pub(in crate::tui::accounts) state: State,
}

#[derive(Clone, PartialEq, Eq, Hash)]
enum FloorKey {
    User(String, String),
    Slot(LoginBinding),
}

#[derive(Clone, Copy, Default)]
struct Clock {
    asked: Option<Instant>,
    due: Option<Instant>,
}

struct Held {
    binding: LoginBinding,
    in_use: bool,
    since: Instant,
}

#[derive(Default)]
struct Slot {
    tag: Option<String>,
    state: Option<ResultState<LiveChatGptUsage, String, LiveChatGptFailure>>,
    previous: Option<(LiveChatGptUsage, String, SystemTime)>,
}

#[derive(Clone)]
struct Member {
    binding: LoginBinding,
    in_use: bool,
}

struct Job {
    name: Option<String>,
    sender: Member,
    shared: Option<FloorKey>,
    members: Vec<Member>,
}

impl Job {
    fn primary(&self) -> FloorKey {
        self.shared
            .clone()
            .unwrap_or_else(|| FloorKey::Slot(self.sender.binding.clone()))
    }

    fn floors(&self) -> [FloorKey; 2] {
        [self.primary(), FloorKey::Slot(self.sender.binding.clone())]
    }

    fn in_use(&self) -> bool {
        self.members.iter().any(|member| member.in_use)
    }
}

struct RunningChat {
    id: u64,
    cancel: watch::Sender<bool>,
    handle: std::thread::JoinHandle<()>,
    job: Job,
    started_at: Instant,
    asked: Option<Trigger>,
    restore: Vec<(FloorKey, Option<Clock>)>,
}

pub(super) struct Chats {
    pub(super) enabled: bool,
    pub(super) read: Arc<ReadChat>,
    targets: Option<Vec<ChatTarget>>,
    slots: HashMap<LoginBinding, Slot>,
    clocks: HashMap<FloorKey, Clock>,
    by_key: HashSet<LoginBinding>,
    by_user: HashSet<LoginBinding>,
    rejected: Vec<CredentialId>,
    held: Vec<Held>,
    complete: bool,
    running: Vec<RunningChat>,
    finishing: Vec<std::thread::JoinHandle<()>>,
}

fn askable(target: &ChatTarget) -> bool {
    if target.in_use {
        target.state.usable()
    } else {
        target.state == State::SignedIn
    }
}

fn user_key(binding: &LoginBinding) -> Option<FloorKey> {
    binding
        .account
        .clone()
        .zip(binding.email.as_deref().map(str::to_lowercase))
        .map(|(account, email)| FloorKey::User(account, email))
}

fn floor_passed(clocks: &HashMap<FloorKey, Clock>, job: &Job, floor: Duration) -> bool {
    job.floors().iter().all(|key| {
        clocks
            .get(key)
            .and_then(|clock| clock.asked)
            .is_none_or(|asked| asked.elapsed() >= floor)
    })
}

impl Chats {
    pub(super) fn new(read: Arc<ReadChat>) -> Self {
        Self {
            enabled: true,
            read,
            targets: None,
            slots: HashMap::new(),
            clocks: HashMap::new(),
            by_key: HashSet::new(),
            by_user: HashSet::new(),
            rejected: Vec::new(),
            held: Vec::new(),
            complete: true,
            running: Vec::new(),
            finishing: Vec::new(),
        }
    }

    fn is_rejected(&self, credential: Option<CredentialId>) -> bool {
        credential.is_some_and(|credential| self.rejected.contains(&credential))
    }

    fn jobs(&self, rejected_too: bool) -> Vec<Job> {
        let Some(targets) = &self.targets else {
            let sender = Member {
                binding: Default::default(),
                in_use: true,
            };
            return vec![Job {
                name: None,
                members: vec![sender.clone()],
                sender,
                shared: None,
            }];
        };
        let mut jobs: Vec<Job> = Vec::new();
        for target in targets {
            if !askable(target) {
                continue;
            }
            let member = Member {
                binding: target.binding.clone(),
                in_use: target.in_use,
            };
            let name = (!target.in_use).then(|| target.name.clone());
            let rejected = self.is_rejected(target.credential);
            if rejected && !rejected_too && !self.by_key.contains(&member.binding) {
                continue;
            }
            let shared = user_key(&target.binding).filter(|_| !rejected);
            let twin = jobs
                .iter_mut()
                .find(|job| shared.is_some() && job.shared == shared);
            match twin {
                Some(job) => {
                    if target.in_use {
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
                None => jobs.push(Job {
                    name,
                    members: vec![member.clone()],
                    sender: member,
                    shared,
                }),
            }
        }
        jobs.sort_by_key(|job| !job.in_use());
        jobs
    }

    fn forget(&mut self, login: &LoginBinding) {
        self.slots.remove(login);
        for target in self.targets.iter().flatten() {
            if target.binding == *login {
                self.rejected
                    .retain(|marked| Some(*marked) != target.credential);
            }
        }
        for key in [Some(FloorKey::Slot(login.clone())), user_key(login)] {
            if let Some(clock) = key.and_then(|key| self.clocks.get_mut(&key)) {
                clock.due = None;
            }
        }
    }

    fn in_use(&self) -> Option<LoginBinding> {
        match &self.targets {
            None => Some(Default::default()),
            Some(targets) => targets
                .iter()
                .find(|target| target.in_use)
                .map(|target| target.binding.clone()),
        }
    }

    fn flying(&self, job: &Job) -> bool {
        let floors = job.floors();
        self.running
            .iter()
            .any(|run| run.job.floors().iter().any(|key| floors.contains(key)))
    }

    fn asked(&self, job: &Job) -> Option<Trigger> {
        let holds = |set: &HashSet<LoginBinding>| {
            job.members
                .iter()
                .any(|member| set.contains(&member.binding))
        };
        if holds(&self.by_key) {
            Some(Trigger::Key)
        } else {
            holds(&self.by_user).then_some(Trigger::User)
        }
    }

    fn waits(&self, job: &Job, floor: Duration) -> bool {
        self.held.iter().any(|held| {
            held.in_use == job.sender.in_use
                && held.binding == job.sender.binding
                && held.since.elapsed() < floor
        })
    }

    fn release(&mut self) {
        let targets = self.targets.as_deref().unwrap_or_default();
        self.held.retain(|held| {
            held.since.elapsed() < super::COOLDOWN
                && targets
                    .iter()
                    .any(|target| target.in_use == held.in_use && target.binding == held.binding)
        });
    }

    pub(super) fn busy(&self) -> usize {
        self.running.len()
    }

    pub(super) fn finishing(&self) -> usize {
        self.finishing
            .iter()
            .filter(|handle| !handle.is_finished())
            .count()
    }

    pub(super) fn reap(&mut self) {
        let mut i = 0;
        while i < self.finishing.len() {
            if self.finishing[i].is_finished() {
                let _ = self.finishing.swap_remove(i).join();
            } else {
                i += 1;
            }
        }
    }

    fn restore(&mut self, run: &RunningChat) {
        for (key, clock) in &run.restore {
            match clock {
                Some(clock) => self.clocks.insert(key.clone(), *clock),
                None => self.clocks.remove(key),
            };
        }
        for member in &run.job.members {
            if let Some(slot) = self.slots.get_mut(&member.binding)
                && matches!(slot.state, Some(ResultState::Refreshing))
            {
                slot.state = None;
                slot.previous = None;
            }
        }
    }

    fn cancel(&mut self, keep_in_use: bool) {
        let kept = self.in_use().filter(|_| keep_in_use);
        let mut i = 0;
        while i < self.running.len() {
            let keep = self.running[i]
                .job
                .members
                .iter()
                .any(|member| Some(&member.binding) == kept.as_ref());
            if keep {
                i += 1;
                continue;
            }
            let run = self.running.remove(i);
            self.restore(&run);
            let _ = run.cancel.send(true);
            self.finishing.push(run.handle);
        }
    }

    pub(super) fn stop(&mut self) -> Vec<std::thread::JoinHandle<()>> {
        for run in &self.running {
            let binding = run.job.sender.binding.clone();
            match run.asked {
                Some(Trigger::Key) => self.by_key.insert(binding),
                Some(_) => self.by_user.insert(binding),
                None => false,
            };
        }
        self.cancel(false);
        for slot in self.slots.values_mut() {
            slot.previous = None;
        }
        std::mem::take(&mut self.finishing)
    }

    pub(super) fn resume(&mut self, paused_for: Duration) {
        for clock in self.clocks.values_mut() {
            if let Some(due) = &mut clock.due {
                *due += paused_for;
            }
        }
    }
}

impl LiveUsage {
    pub(in crate::tui::accounts) fn with_chat_reader(
        mut self,
        read: impl Fn(ChatAsk, watch::Receiver<bool>) -> ChatReply + Send + Sync + 'static,
    ) -> Self {
        self.chats.read = Arc::new(read);
        self
    }

    pub(in crate::tui::accounts) fn set_chat_targets(
        &mut self,
        targets: Vec<ChatTarget>,
        complete: bool,
    ) {
        let before = self.chats.targets.is_some().then(|| self.chats.in_use());
        self.chats.targets = Some(targets);
        self.chats.complete = complete;
        self.chats.release();
        self.chats.prune();
        if before.is_some_and(|before| before != self.chats.in_use()) {
            for job in self.chats.jobs(false).iter().filter(|job| job.in_use()) {
                if floor_passed(&self.chats.clocks, job, super::COOLDOWN)
                    && let Some(clock) = self.chats.clocks.get_mut(&job.primary())
                {
                    clock.due = None;
                }
            }
        }
    }

    pub(in crate::tui::accounts) fn forget_chat_login(&mut self, login: &LoginBinding) {
        self.chats.forget(login);
    }

    pub(in crate::tui::accounts) fn chat_rejected(&self, credential: Option<CredentialId>) -> bool {
        self.chats.is_rejected(credential)
    }

    pub(super) fn start_chat(&mut self) {
        self.ask_chat(Trigger::Auto);
    }

    pub(super) fn ask_chat(&mut self, trigger: Trigger) {
        if !self.chats.enabled || self.paused || !self.is_active() {
            return;
        }
        for job in self.chats.jobs(trigger == Trigger::Key) {
            if !(self.usage_open || job.in_use()) {
                continue;
            }
            if trigger == Trigger::Auto {
                if floor_passed(&self.chats.clocks, &job, super::COOLDOWN)
                    && let Some(clock) = self.chats.clocks.get_mut(&job.primary())
                {
                    clock.due = None;
                }
            } else if floor_passed(&self.chats.clocks, &job, ASK_JOIN)
                && !self.chats.flying(&job)
                && !self.chats.waits(&job, ASK_JOIN)
            {
                let asked = if trigger == Trigger::Key {
                    &mut self.chats.by_key
                } else {
                    &mut self.chats.by_user
                };
                asked.insert(job.sender.binding);
            }
        }
        self.pump_chats();
    }

    pub(in crate::tui::accounts) fn ask_by_key(&mut self) {
        self.ask_chat(Trigger::Key);
    }

    pub(super) fn pump_chats(&mut self) {
        if !self.chats.enabled || self.paused || !self.is_active() {
            return;
        }
        self.chats.reap();
        let now = Instant::now();
        for job in self.chats.jobs(false) {
            if self.chats.running.len() + self.chats.finishing() >= CALLS {
                break;
            }
            let asked = self.chats.asked(&job).is_some();
            let floor = if asked { ASK_JOIN } else { super::COOLDOWN };
            let wanted = asked
                || self
                    .chats
                    .clocks
                    .get(&job.primary())
                    .and_then(|clock| clock.due)
                    .is_none_or(|due| now >= due);
            if (self.usage_open || job.in_use())
                && wanted
                && !self.chats.flying(&job)
                && floor_passed(&self.chats.clocks, &job, floor)
                && !self.chats.waits(&job, floor)
            {
                self.start_job(job, now);
            }
        }
    }

    fn start_job(&mut self, job: Job, started_at: Instant) {
        let asked = self.chats.asked(&job);
        for member in &job.members {
            self.chats.by_key.remove(&member.binding);
            self.chats.by_user.remove(&member.binding);
        }
        let mut restore = Vec::new();
        for key in job.floors() {
            if restore.iter().any(|(known, _)| *known == key) {
                continue;
            }
            restore.push((key.clone(), self.chats.clocks.get(&key).copied()));
            let clock = self.chats.clocks.entry(key).or_default();
            clock.asked = Some(started_at);
            clock.due = Some(started_at + super::PERIOD);
        }
        for member in &job.members {
            let slot = self.chats.slots.entry(member.binding.clone()).or_default();
            slot.previous = match slot.state.replace(ResultState::Refreshing) {
                Some(ResultState::Value(value, tag, observed)) => Some((value, tag, observed)),
                _ => None,
            };
            slot.tag = None;
        }
        let id = self.next_id();
        let (sender, receiver) = watch::channel(false);
        let cancel = receiver.clone();
        let ask = job.name.clone().map_or(ChatAsk::InUse, ChatAsk::Saved);
        let (read, tx) = (self.chats.read.clone(), self.tx.clone());
        let handle = std::thread::spawn(move || {
            let reply = read(ask, receiver);
            let cancelled = *cancel.borrow() || cancel.has_changed().is_err();
            let _ = tx.send(Event::Chat {
                id,
                cancelled,
                reply,
            });
        });
        self.chats.running.push(RunningChat {
            id,
            cancel: sender,
            handle,
            job,
            started_at,
            asked,
            restore,
        });
    }

    pub(in crate::tui::accounts) fn close_chats(&mut self) {
        let in_use = self.chats.in_use();
        self.chats
            .by_key
            .retain(|login| Some(login) == in_use.as_ref());
        self.chats
            .by_user
            .retain(|login| Some(login) == in_use.as_ref());
        self.chats.cancel(true);
    }
}

#[cfg(test)]
impl LiveUsage {
    pub(in crate::tui::accounts) fn set_chat_login(&mut self, login: Option<LoginBinding>) {
        let targets = login
            .into_iter()
            .map(|binding| ChatTarget {
                name: "work".into(),
                binding,
                credential: None,
                in_use: true,
                state: State::SignedIn,
            })
            .collect();
        self.set_chat_targets(targets, true);
    }

    pub(in crate::tui::accounts) fn expire_chat_timers(&mut self) {
        let now = Instant::now();
        for clock in self.chats.clocks.values_mut() {
            clock.due = Some(now);
            clock.asked = None;
        }
    }

    pub(in crate::tui::accounts) fn expire_chat_floors(&mut self) {
        self.age_chat_asks(super::COOLDOWN);
    }

    pub(in crate::tui::accounts) fn age_chat_asks(&mut self, by: Duration) {
        for held in &mut self.chats.held {
            held.since -= by;
        }
        for clock in self.chats.clocks.values_mut() {
            if let Some(asked) = &mut clock.asked {
                *asked -= by;
            }
        }
    }

    pub(in crate::tui::accounts) fn shift_chat_due(&mut self, by: std::time::Duration) {
        for clock in self.chats.clocks.values_mut() {
            if let Some(due) = &mut clock.due {
                *due -= by;
            }
        }
    }
}

mod reply;
mod view;

#[cfg(test)]
mod tests;
