use super::lifecycle::elapsed;
use super::{CardRow, Event, FRESH, LiveUsage, ResultState, Row};
use crate::codex_accounts::HomeIdentity;
use crate::codex_accounts::view::{LoginBinding, State};
use crate::providers::codex::live_usage::{LiveChatGptFailure, LiveChatGptUsage};
use crate::providers::codex::sources::CredentialId;
use crate::providers::codex::translate::reasoning_signature::ReasoningAccount;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Instant, SystemTime};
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

type SlotKey = (Option<HomeIdentity>, Option<String>);

#[derive(Clone, PartialEq, Eq, Hash)]
enum FloorKey {
    User(String, String),
    Slot(SlotKey),
}

#[derive(Clone, Copy, Default)]
struct Clock {
    asked: Option<Instant>,
    due: Option<Instant>,
}

#[derive(Default)]
struct Slot {
    bound: Option<LoginBinding>,
    tag: Option<String>,
    state: Option<ResultState<LiveChatGptUsage, String, LiveChatGptFailure>>,
    previous: Option<(LiveChatGptUsage, String, SystemTime, Option<LoginBinding>)>,
}

#[derive(Clone)]
struct Member {
    slot: SlotKey,
    binding: LoginBinding,
    in_use: bool,
}

struct Job {
    name: Option<String>,
    sender: Member,
    credential: Option<CredentialId>,
    shared: Option<FloorKey>,
    members: Vec<Member>,
}

impl Job {
    fn primary(&self) -> FloorKey {
        self.shared
            .clone()
            .unwrap_or_else(|| FloorKey::Slot(self.sender.slot.clone()))
    }

    fn floors(&self) -> [FloorKey; 2] {
        [self.primary(), FloorKey::Slot(self.sender.slot.clone())]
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
    restore: Vec<(FloorKey, Option<Clock>)>,
}

pub(super) struct Chats {
    pub(super) enabled: bool,
    pub(super) read: Arc<ReadChat>,
    targets: Option<Vec<ChatTarget>>,
    slots: HashMap<SlotKey, Slot>,
    clocks: HashMap<FloorKey, Clock>,
    by_key: HashSet<SlotKey>,
    rejected: Vec<(Option<HomeIdentity>, CredentialId)>,
    running: Vec<RunningChat>,
    finishing: Vec<std::thread::JoinHandle<()>>,
}

fn chatgpt_is_fresh(value: &LiveChatGptUsage, observed: SystemTime, now: SystemTime) -> bool {
    let age = elapsed(now, observed);
    let now_secs = now
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let reset = [&value.primary, &value.secondary]
        .into_iter()
        .flatten()
        .any(|window| crate::claude_accounts::roster::reset_passed(window.reset_at, now_secs));
    age < FRESH && !reset
}

fn slot_key(binding: &LoginBinding) -> SlotKey {
    (binding.home.clone(), binding.account.clone())
}

fn floor_passed(clocks: &HashMap<FloorKey, Clock>, job: &Job) -> bool {
    job.floors().iter().all(|key| {
        clocks
            .get(key)
            .and_then(|clock| clock.asked)
            .is_none_or(|asked| asked.elapsed() >= super::COOLDOWN)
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
            rejected: Vec::new(),
            running: Vec::new(),
            finishing: Vec::new(),
        }
    }

    fn is_rejected(&self, home: &Option<HomeIdentity>, credential: Option<CredentialId>) -> bool {
        credential.is_some_and(|credential| {
            self.rejected
                .iter()
                .any(|(marked, id)| marked == home && *id == credential)
        })
    }

    fn jobs(&self, rejected_too: bool) -> Vec<Job> {
        let Some(targets) = &self.targets else {
            let sender = Member {
                slot: Default::default(),
                binding: Default::default(),
                in_use: true,
            };
            return vec![Job {
                name: None,
                members: vec![sender.clone()],
                sender,
                credential: None,
                shared: None,
            }];
        };
        let mut jobs: Vec<Job> = Vec::new();
        for target in targets {
            let eligible = if target.in_use {
                target.state.usable()
            } else {
                target.state == State::SignedIn
            };
            if !eligible {
                continue;
            }
            let member = Member {
                slot: slot_key(&target.binding),
                binding: target.binding.clone(),
                in_use: target.in_use,
            };
            let name = (!target.in_use).then(|| target.name.clone());
            let rejected = self.is_rejected(&target.binding.home, target.credential);
            if rejected && !rejected_too && !self.by_key.contains(&member.slot) {
                continue;
            }
            let shared = target
                .binding
                .account
                .clone()
                .zip(target.binding.email.as_deref().map(str::to_lowercase))
                .filter(|_| !rejected)
                .map(|(account, email)| FloorKey::User(account, email));
            let twin = jobs
                .iter_mut()
                .find(|job| shared.is_some() && job.shared == shared);
            match twin {
                Some(job) => {
                    if target.in_use {
                        job.name = name;
                        job.sender = member.clone();
                        job.credential = target.credential;
                    }
                    job.members.push(member);
                }
                None => jobs.push(Job {
                    name,
                    members: vec![member.clone()],
                    sender: member,
                    credential: target.credential,
                    shared,
                }),
            }
        }
        jobs.sort_by_key(|job| !job.in_use());
        jobs
    }

    fn holds(&self, bound: Option<&LoginBinding>, tag: Option<&str>, row: &LoginBinding) -> bool {
        self.targets.is_none()
            || (bound == Some(row)
                && tag.is_none_or(|tag| {
                    ReasoningAccount::new(row.account.as_deref()).tag() == Some(tag)
                }))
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

    fn value(
        &self,
        row: &LoginBinding,
        now: SystemTime,
    ) -> Row<LiveChatGptUsage, String, LiveChatGptFailure> {
        let key = match &self.targets {
            None => Default::default(),
            Some(_) => slot_key(row),
        };
        let Some(slot) = self.slots.get(&key) else {
            return Row::Unknown;
        };
        if !self.holds(slot.bound.as_ref(), slot.tag.as_deref(), row) {
            return Row::Unknown;
        }
        match slot.state.as_ref() {
            Some(ResultState::Refreshing) => Row::Refreshing,
            Some(ResultState::Failed(error)) => Row::Failed(*error),
            Some(ResultState::Value(value, tag, observed)) => {
                if chatgpt_is_fresh(value, *observed, now) {
                    Row::Fresh(value.clone(), tag.clone(), *observed)
                } else {
                    Row::Stale {
                        age: elapsed(now, *observed),
                    }
                }
            }
            None => Row::Unknown,
        }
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
            if let Some(slot) = self.slots.get_mut(&member.slot)
                && matches!(slot.state, Some(ResultState::Refreshing))
            {
                slot.state = None;
                slot.previous = None;
            }
        }
    }

    fn cancel(&mut self, keep_in_use: bool) {
        let kept = self
            .in_use()
            .filter(|_| keep_in_use)
            .map(|binding| match &self.targets {
                None => Default::default(),
                Some(_) => slot_key(&binding),
            });
        let mut i = 0;
        while i < self.running.len() {
            let keep = self.running[i]
                .job
                .members
                .iter()
                .any(|member| Some(&member.slot) == kept.as_ref());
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
        self.cancel(false);
        self.by_key.clear();
        for slot in self.slots.values_mut() {
            slot.previous = None;
        }
        std::mem::take(&mut self.finishing)
    }

    pub(super) fn resume(&mut self, paused_for: std::time::Duration) {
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

    pub(in crate::tui::accounts) fn set_chat_targets(&mut self, targets: Vec<ChatTarget>) {
        let before = self.chats.targets.is_some().then(|| self.chats.in_use());
        self.chats.targets = Some(targets);
        if before.is_some_and(|before| before != self.chats.in_use()) {
            for job in self.chats.jobs(false).iter().filter(|job| job.in_use()) {
                if floor_passed(&self.chats.clocks, job)
                    && let Some(clock) = self.chats.clocks.get_mut(&job.primary())
                {
                    clock.due = None;
                }
            }
        }
    }

    pub(in crate::tui::accounts) fn chat_rejected(
        &self,
        home: &Option<HomeIdentity>,
        credential: Option<CredentialId>,
    ) -> bool {
        self.chats.is_rejected(home, credential)
    }

    pub(super) fn start_chat(&mut self) {
        self.ask_chat(false);
    }

    pub(super) fn ask_chat(&mut self, by_key: bool) {
        if !self.chats.enabled || self.paused || !self.is_active() {
            return;
        }
        for job in self.chats.jobs(by_key) {
            if !(self.usage_open || job.in_use()) || !floor_passed(&self.chats.clocks, &job) {
                continue;
            }
            if let Some(clock) = self.chats.clocks.get_mut(&job.primary()) {
                clock.due = None;
            }
            if by_key {
                self.chats.by_key.insert(job.sender.slot);
            }
        }
        self.pump_chats();
    }

    pub(in crate::tui::accounts) fn ask_by_key(&mut self) {
        self.ask_chat(true);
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
            let wanted = self.chats.by_key.contains(&job.sender.slot)
                || self
                    .chats
                    .clocks
                    .get(&job.primary())
                    .and_then(|clock| clock.due)
                    .is_none_or(|due| now >= due);
            let floors = job.floors();
            let flying = self
                .chats
                .running
                .iter()
                .any(|run| run.job.floors().iter().any(|key| floors.contains(key)));
            if (self.usage_open || job.in_use())
                && wanted
                && !flying
                && floor_passed(&self.chats.clocks, &job)
            {
                self.start_job(job, now);
            }
        }
    }

    fn start_job(&mut self, job: Job, started_at: Instant) {
        self.chats.by_key.remove(&job.sender.slot);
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
            let slot = self.chats.slots.entry(member.slot.clone()).or_default();
            let bound = slot.bound.replace(member.binding.clone());
            slot.previous = match slot.state.replace(ResultState::Refreshing) {
                Some(ResultState::Value(value, tag, observed)) => {
                    Some((value, tag, observed, bound))
                }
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
            restore,
        });
    }

    pub(super) fn chat_replied(&mut self, id: u64, cancelled: bool, reply: ChatReply) {
        let Some(index) = self.chats.running.iter().position(|run| run.id == id) else {
            return;
        };
        let run = self.chats.running.remove(index);
        if cancelled || self.paused {
            self.chats.restore(&run);
            self.chats.finishing.push(run.handle);
            return;
        }
        let job = &run.job;
        if let Some(clock) = self.chats.clocks.get_mut(&job.primary()) {
            clock.due = Some(run.started_at + super::PERIOD);
        }
        let home = job.sender.slot.0.clone();
        let other_login = reply
            .sent
            .as_ref()
            .is_some_and(|sent| *sent != job.sender.binding);
        match &reply.result {
            Ok(_) => self.chats.rejected.retain(|(marked, _)| *marked != home),
            Err(error) if error.failure == LiveChatGptFailure::LoginRejected => {
                let spent = [job.credential, reply.rejected];
                for credential in spent.into_iter().flatten() {
                    if !self.chats.is_rejected(&home, Some(credential)) {
                        self.chats.rejected.push((home.clone(), credential));
                    }
                }
                if let Some(clock) = self.chats.clocks.get_mut(&job.primary()) {
                    clock.due = None;
                }
            }
            Err(_) => {}
        }
        for member in &job.members {
            let is_sender = member.slot == job.sender.slot;
            let Some(slot) = self.chats.slots.get_mut(&member.slot) else {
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
                        && !matches!(
                            error.failure,
                            LiveChatGptFailure::LoginChanged | LiveChatGptFailure::LoginRejected
                        ) =>
                {
                    slot.tag = error.account_tag.clone();
                    slot.state = Some(ResultState::Failed(error.failure));
                }
                _ => slot.state = None,
            }
        }
        self.chats.finishing.push(run.handle);
    }

    pub(in crate::tui::accounts) fn chat_value(
        &self,
        row: &LoginBinding,
        now: SystemTime,
    ) -> Row<LiveChatGptUsage, String, LiveChatGptFailure> {
        self.chats.value(row, now)
    }

    pub(in crate::tui::accounts) fn chatgpt_fresh(
        &self,
        current_tag: Option<&str>,
        now: SystemTime,
    ) -> Row<LiveChatGptUsage, String, LiveChatGptFailure> {
        let Some(login) = self.chats.in_use() else {
            return Row::Unknown;
        };
        let value = self.chats.value(&login, now);
        let slot = match &self.chats.targets {
            None => self.chats.slots.get(&Default::default()),
            Some(_) => self.chats.slots.get(&slot_key(&login)),
        };
        if !matches!(value, Row::Refreshing)
            && current_tag.is_some()
            && current_tag != slot.and_then(|slot| slot.tag.as_deref())
        {
            return Row::Unknown;
        }
        value
    }

    pub(in crate::tui::accounts) fn card_chatgpt(
        &self,
        current_tag: Option<&str>,
        now: SystemTime,
    ) -> CardRow<LiveChatGptUsage, String, LiveChatGptFailure> {
        let value = self.chatgpt_fresh(current_tag, now);
        if matches!(value, Row::Refreshing)
            && let Some(login) = self.chats.in_use()
        {
            let key = match &self.chats.targets {
                None => Default::default(),
                Some(_) => slot_key(&login),
            };
            if let Some(slot) = self.chats.slots.get(&key)
                && let Some((value, tag, observed, bound)) = &slot.previous
                && (current_tag.is_none() || current_tag == Some(tag.as_str()))
                && self.chats.holds(bound.as_ref(), Some(tag), &login)
                && chatgpt_is_fresh(value, *observed, now)
            {
                return CardRow::Fresh {
                    value: value.clone(),
                    account: tag.clone(),
                    observed: *observed,
                    identity: None,
                    refreshing: true,
                };
            }
        }
        match value {
            Row::Fresh(value, tag, observed) => CardRow::Fresh {
                value,
                account: tag,
                observed,
                identity: None,
                refreshing: false,
            },
            Row::Refreshing => CardRow::Refreshing,
            Row::Stale { age } => CardRow::Stale { age },
            Row::Failed(error) => CardRow::Failed(error),
            Row::Unknown => CardRow::Unknown,
        }
    }

    pub(in crate::tui::accounts) fn close_chats(&mut self) {
        let in_use = self.chats.in_use().map(|login| slot_key(&login));
        self.chats
            .by_key
            .retain(|slot| Some(slot) == in_use.as_ref());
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
        self.set_chat_targets(targets);
    }

    pub(in crate::tui::accounts) fn expire_chat_timers(&mut self) {
        let now = Instant::now();
        for clock in self.chats.clocks.values_mut() {
            clock.due = Some(now);
            clock.asked = None;
        }
    }

    pub(in crate::tui::accounts) fn expire_chat_floors(&mut self) {
        for clock in self.chats.clocks.values_mut() {
            if let Some(asked) = &mut clock.asked {
                *asked -= super::COOLDOWN;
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

#[cfg(test)]
mod tests;
