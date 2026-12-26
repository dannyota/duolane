#![cfg(unix)]
#![allow(dead_code)]

use crate::claude_accounts::live_usage::{LiveAccount, LiveClaudeUsage, LiveFailure};
#[cfg(test)]
use crate::providers::codex::live_usage::LiveChatGptFailure;
use crate::providers::codex::live_usage::{LiveChatGptError, LiveChatGptUsage};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant, SystemTime};
use tokio::sync::watch;

mod chat;
pub(super) use chat::{ChatAsk, ChatReply, ChatTarget};

use crate::tui::ASK_JOIN;

const COOLDOWN: Duration = Duration::from_secs(30);
const PERIOD: Duration = Duration::from_secs(300);
const FRESH: Duration = Duration::from_secs(900);

type Check = dyn Fn(&str, &AtomicBool) -> Result<LiveAccount, LiveFailure> + Send + Sync;
type ReadClaude = dyn Fn(
        &str,
        &LiveAccount,
        &AtomicBool,
        &dyn Fn(),
    ) -> Result<(LiveClaudeUsage, Option<String>), LiveFailure>
    + Send
    + Sync;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Trigger {
    Auto,
    User,
    Key,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum ResultState<T, A, E> {
    Refreshing,
    Value(T, A, SystemTime),
    Failed(E),
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Row<T, A, E> {
    Refreshing,
    Fresh(T, A, SystemTime),
    Stale { age: Duration },
    Failed(E),
    Unknown,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum CardRow<T, A, E> {
    Fresh {
        value: T,
        account: A,
        observed: SystemTime,
        identity: Option<String>,
        refreshing: bool,
    },
    Refreshing,
    Stale {
        age: Duration,
    },
    Failed(E),
    Unknown,
}

struct Profile {
    account: Option<LiveAccount>,
    identity: Option<String>,
    state: Option<ResultState<LiveClaudeUsage, LiveAccount, LiveFailure>>,
    previous: Option<(LiveClaudeUsage, LiveAccount, SystemTime, Option<String>)>,
    signed_out_at: Option<Instant>,
    due: Option<Instant>,
    version: u64,
    sequence: Arc<AtomicU64>,
    source: Option<(String, String)>,
    asked: u64,
    answered: Option<Instant>,
}

impl Profile {
    fn new() -> Self {
        Self {
            account: None,
            identity: None,
            state: None,
            previous: None,
            signed_out_at: None,
            due: None,
            version: 0,
            sequence: Arc::new(AtomicU64::new(0)),
            source: None,
            asked: 0,
            answered: None,
        }
    }
}

struct Group {
    id: u64,
    request: u64,
    account: LiveAccount,
    profiles: Vec<(String, u64)>,
    running: bool,
    started_at: Option<Instant>,
}

struct Attempt {
    request: u64,
    source: String,
    account: LiveAccount,
    at: Instant,
    due: Instant,
    result: Option<Result<LiveClaudeUsage, LiveFailure>>,
    identity: Option<String>,
}

struct QueuedCheck {
    name: String,
    version: u64,
    sequence: Arc<AtomicU64>,
}

struct RunningTask {
    id: u64,
    name: String,
    cancel: Arc<AtomicBool>,
    handle: std::thread::JoinHandle<()>,
    is_read: bool,
}

enum Event {
    Checked {
        id: u64,
        name: String,
        version: u64,
        started_at: Instant,
        cancelled: bool,
        result: Result<LiveAccount, LiveFailure>,
    },
    Started {
        id: u64,
        at: Instant,
    },
    Read {
        id: u64,
        name: String,
        account: LiveAccount,
        started_at: Instant,
        cancelled: bool,
        result: Result<(LiveClaudeUsage, Option<String>), LiveFailure>,
    },
    Verified {
        id: u64,
        name: String,
        version: u64,
        account: LiveAccount,
        started_at: Instant,
        cancelled: bool,
        result: Result<LiveAccount, LiveFailure>,
        usage: LiveClaudeUsage,
    },
    Chat {
        id: u64,
        cancelled: bool,
        reply: ChatReply,
    },
}

pub(super) struct LiveUsage {
    check: Arc<Check>,
    read: Arc<ReadClaude>,
    chats: chat::Chats,
    profiles: HashMap<String, Profile>,
    selected: Vec<String>,
    identities: BTreeMap<String, String>,
    attempts: Vec<Attempt>,
    groups: VecDeque<Group>,
    check_queue: VecDeque<QueuedCheck>,
    active_checks: Vec<RunningTask>,
    active_reads: Vec<RunningTask>,
    active_verifies: Vec<RunningTask>,
    finishing: Vec<RunningTask>,
    active_read_ids: HashSet<u64>,
    max_checks: usize,
    next_task_id: u64,
    usage_open: bool,
    overview_started: bool,
    overview_profile: Option<String>,
    blocked_profile: Option<String>,
    paused: bool,
    paused_at: Option<Instant>,
    request: u64,
    tx: mpsc::Sender<Event>,
    rx: mpsc::Receiver<Event>,
}

impl LiveUsage {
    pub(super) fn new(
        check: impl Fn(&str, &AtomicBool) -> Result<LiveAccount, LiveFailure> + Send + Sync + 'static,
        read: impl Fn(&str, &LiveAccount, &AtomicBool) -> Result<LiveClaudeUsage, LiveFailure>
        + Send
        + Sync
        + 'static,
        chat: impl Fn(watch::Receiver<bool>) -> Result<LiveChatGptUsage, LiveChatGptError>
        + Send
        + Sync
        + 'static,
    ) -> Self {
        Self::with_workers(check, read, chat, 2)
    }

    fn with_workers(
        check: impl Fn(&str, &AtomicBool) -> Result<LiveAccount, LiveFailure> + Send + Sync + 'static,
        read: impl Fn(&str, &LiveAccount, &AtomicBool) -> Result<LiveClaudeUsage, LiveFailure>
        + Send
        + Sync
        + 'static,
        chat: impl Fn(watch::Receiver<bool>) -> Result<LiveChatGptUsage, LiveChatGptError>
        + Send
        + Sync
        + 'static,
        worker_count: usize,
    ) -> Self {
        Self::with_sources(
            check,
            move |name, account, cancel, started| {
                started();
                read(name, account, cancel).map(|usage| (usage, None))
            },
            chat,
            worker_count,
        )
    }

    pub(super) fn new_with_start(
        check: impl Fn(&str, &AtomicBool) -> Result<LiveAccount, LiveFailure> + Send + Sync + 'static,
        read: impl Fn(
            &str,
            &LiveAccount,
            &AtomicBool,
            &dyn Fn(),
        ) -> Result<(LiveClaudeUsage, Option<String>), LiveFailure>
        + Send
        + Sync
        + 'static,
        chat: impl Fn(watch::Receiver<bool>) -> Result<LiveChatGptUsage, LiveChatGptError>
        + Send
        + Sync
        + 'static,
    ) -> Self {
        Self::with_sources(check, read, chat, 2)
    }

    fn with_sources(
        check: impl Fn(&str, &AtomicBool) -> Result<LiveAccount, LiveFailure> + Send + Sync + 'static,
        read: impl Fn(
            &str,
            &LiveAccount,
            &AtomicBool,
            &dyn Fn(),
        ) -> Result<(LiveClaudeUsage, Option<String>), LiveFailure>
        + Send
        + Sync
        + 'static,
        chat: impl Fn(watch::Receiver<bool>) -> Result<LiveChatGptUsage, LiveChatGptError>
        + Send
        + Sync
        + 'static,
        worker_count: usize,
    ) -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            check: Arc::new(check),
            read: Arc::new(read),
            chats: chat::Chats::new(Arc::new(move |_, cancel| ChatReply {
                result: chat(cancel),
                login: None,
            })),
            profiles: HashMap::new(),
            selected: Vec::new(),
            identities: BTreeMap::new(),
            attempts: Vec::new(),
            groups: VecDeque::new(),
            check_queue: VecDeque::new(),
            active_checks: Vec::new(),
            active_reads: Vec::new(),
            active_verifies: Vec::new(),
            finishing: Vec::new(),
            active_read_ids: HashSet::new(),
            max_checks: worker_count.max(1),
            next_task_id: 1,
            usage_open: false,
            overview_started: false,
            overview_profile: None,
            blocked_profile: None,
            paused: false,
            paused_at: None,
            request: 0,
            tx,
            rx,
        }
    }

    pub(in crate::tui::accounts) fn with_chat_enabled(mut self, enabled: bool) -> Self {
        self.chats.enabled = enabled;
        self
    }

    fn next_id(&mut self) -> u64 {
        let id = self.next_task_id;
        self.next_task_id = self.next_task_id.wrapping_add(1).max(1);
        id
    }

    pub(super) fn is_open(&self) -> bool {
        self.usage_open
    }

    pub(in crate::tui::accounts) fn is_active(&self) -> bool {
        self.usage_open || self.overview_started
    }

    pub(in crate::tui::accounts) fn is_paused(&self) -> bool {
        self.paused
    }

    pub(in crate::tui::accounts) fn sync_overview_profile(&mut self, profile: Option<&str>) {
        self.overview_profile = profile.map(str::to_owned);
    }

    pub(in crate::tui::accounts) fn set_blocked_profile(&mut self, profile: Option<&str>) {
        self.blocked_profile = profile.map(str::to_owned);
    }

    pub(in crate::tui::accounts) fn start_overview(
        &mut self,
        profile: Option<&str>,
        identities: &BTreeMap<String, String>,
        now: SystemTime,
    ) {
        if self.overview_started {
            return;
        }
        self.overview_started = true;
        self.overview_profile = profile.map(str::to_owned);
        if self.paused {
            return;
        }
        self.poll(now);
        self.set_identities(identities);
        if let Some(name) = profile {
            self.refresh_profiles(&[name.to_owned()], identities, Trigger::Auto);
        }
        self.start_chat();
    }

    pub(in crate::tui::accounts) fn set_overview_profile(
        &mut self,
        profile: Option<&str>,
        identities: &BTreeMap<String, String>,
        now: SystemTime,
    ) {
        let changed = self.overview_profile.as_deref() != profile;
        self.overview_profile = profile.map(str::to_owned);
        if self.paused || !self.is_active() || !changed {
            return;
        }
        self.poll(now);
        self.set_identities(identities);
        if let Some(name) = profile {
            self.refresh_profiles(&[name.to_owned()], identities, Trigger::Auto);
        }
    }

    pub(in crate::tui::accounts) fn refresh_overview_claude(
        &mut self,
        trigger: Trigger,
        profile: Option<&str>,
        identities: &BTreeMap<String, String>,
        now: SystemTime,
    ) {
        self.overview_started = true;
        self.overview_profile = profile.map(str::to_owned);
        if self.paused {
            return;
        }
        self.poll(now);
        self.set_identities(identities);
        if let Some(name) = profile {
            self.refresh_profiles(&[name.to_owned()], identities, trigger);
        }
    }

    pub(in crate::tui::accounts) fn refresh_overview(
        &mut self,
        profile: Option<&str>,
        identities: &BTreeMap<String, String>,
        now: SystemTime,
    ) {
        self.refresh_overview_as(Trigger::Auto, profile, identities, now);
    }

    pub(in crate::tui::accounts) fn refresh_overview_as(
        &mut self,
        trigger: Trigger,
        profile: Option<&str>,
        identities: &BTreeMap<String, String>,
        now: SystemTime,
    ) {
        self.refresh_overview_claude(trigger, profile, identities, now);
        self.ask_chat(trigger);
    }

    pub(super) fn open(
        &mut self,
        profiles: &[String],
        identities: &BTreeMap<String, String>,
        now: SystemTime,
    ) {
        if self.usage_open {
            return;
        }
        self.usage_open = true;
        self.selected = profiles.to_vec();
        if self.paused {
            return;
        }
        self.poll(now);
        self.refresh_profiles(profiles, identities, Trigger::User);
        self.ask_chat(Trigger::User);
    }

    pub(super) fn refresh(
        &mut self,
        profiles: &[String],
        identities: &BTreeMap<String, String>,
        now: SystemTime,
    ) {
        self.refresh_as(Trigger::Auto, profiles, identities, now);
    }

    pub(in crate::tui::accounts) fn refresh_as(
        &mut self,
        trigger: Trigger,
        profiles: &[String],
        identities: &BTreeMap<String, String>,
        now: SystemTime,
    ) {
        self.poll(now);
        if self.paused || !self.usage_open {
            return;
        }
        self.selected = profiles.to_vec();
        self.refresh_profiles(profiles, identities, trigger);
        self.ask_chat(trigger);
    }

    pub(super) fn refresh_profiles(
        &mut self,
        profiles: &[String],
        identities: &BTreeMap<String, String>,
        trigger: Trigger,
    ) {
        if self.paused || !self.is_active() {
            return;
        }
        self.set_identities(identities);
        let asked = if trigger == Trigger::Auto {
            0
        } else {
            self.request = self.request.wrapping_add(1).max(1);
            self.request
        };
        for name in profiles {
            if Some(name.as_str()) == self.blocked_profile.as_deref() {
                continue;
            }
            let Some(identity) = identities.get(name) else {
                continue;
            };
            if asked != 0 && self.join_refresh(name, asked) {
                continue;
            }
            let profile = self
                .profiles
                .entry(name.clone())
                .or_insert_with(Profile::new);
            if asked == 0 && matches!(profile.state, Some(ResultState::Refreshing)) {
                continue;
            }
            if recently_asked(profile, &self.attempts, asked != 0) {
                continue;
            }
            profile.asked = asked;
            profile.source = None;
            profile.sequence = Arc::new(AtomicU64::new(0));
            let sequence = profile.sequence.clone();
            profile.previous = match profile.state.take() {
                Some(ResultState::Value(value, account, observed)) => {
                    Some((value, account, observed, profile.identity.clone()))
                }
                Some(ResultState::Refreshing) => profile.previous.take(),
                _ => None,
            };
            profile.identity = Some(identity.clone());
            profile.state = Some(ResultState::Refreshing);
            self.check_queue.push_back(QueuedCheck {
                name: name.clone(),
                version: profile.version,
                sequence,
            });
        }
        self.start_queued_checks();
    }

    fn join_refresh(&mut self, name: &str, asked: u64) -> bool {
        let Some(profile) = self
            .profiles
            .get_mut(name)
            .filter(|profile| matches!(profile.state, Some(ResultState::Refreshing)))
        else {
            return false;
        };
        profile.asked = asked;
        let answered_long_ago = profile.account.as_ref().is_some_and(|account| {
            self.attempts
                .iter()
                .any(|a| a.account == *account && a.at.elapsed() >= ASK_JOIN)
        });
        if answered_long_ago
            && let Some(pos) = self.active_verifies.iter().position(|t| t.name == name)
        {
            let task = self.active_verifies.swap_remove(pos);
            task.cancel.store(true, Ordering::Release);
            self.finishing.push(task);
            return false;
        }
        for group in &mut self.groups {
            if group.profiles.iter().any(|(member, _)| member == name) {
                group.request = asked;
            }
        }
        true
    }

    pub(super) fn tick(&mut self, now: SystemTime) {
        self.poll(now);
        if self.paused || !self.is_active() {
            return;
        }
        let mut candidates = if self.usage_open {
            self.selected.clone()
        } else {
            Vec::new()
        };
        if let Some(overview) = &self.overview_profile
            && !candidates.iter().any(|name| name == overview)
        {
            candidates.push(overview.clone());
        }
        let now_mono = Instant::now();
        let due: Vec<String> = candidates
            .into_iter()
            .filter(|name| self.is_profile_due(name, now_mono))
            .collect();
        if !due.is_empty() {
            let identities = self.identities.clone();
            self.refresh_profiles(&due, &identities, Trigger::Auto);
        }
    }

    pub(super) fn close(&mut self) {
        self.usage_open = false;
        self.poll(SystemTime::now());
        self.close_chats();
        let keep_name = self.overview_profile.clone();
        let keep_account = keep_name
            .as_deref()
            .and_then(|name| self.profiles.get(name))
            .and_then(|profile| profile.account.clone());

        let mut cancelled_profiles = Vec::new();
        self.check_queue.retain(|queued| {
            let keep = keep_name.as_deref() == Some(queued.name.as_str());
            if !keep {
                cancelled_profiles.push(queued.name.clone());
            }
            keep
        });
        let mut i = 0;
        while i < self.active_checks.len() {
            if keep_name.as_deref() != Some(self.active_checks[i].name.as_str()) {
                let task = self.active_checks.swap_remove(i);
                task.cancel.store(true, Ordering::Release);
                cancelled_profiles.push(task.name.clone());
                self.finishing.push(task);
            } else {
                i += 1;
            }
        }
        let mut i = 0;
        while i < self.active_verifies.len() {
            if keep_name.as_deref() != Some(self.active_verifies[i].name.as_str()) {
                let task = self.active_verifies.swap_remove(i);
                task.cancel.store(true, Ordering::Release);
                cancelled_profiles.push(task.name.clone());
                self.finishing.push(task);
            } else {
                i += 1;
            }
        }
        let mut kept_groups = VecDeque::new();
        while let Some(mut group) = self.groups.pop_front() {
            let matches_overview = keep_name
                .as_deref()
                .is_some_and(|name| group.profiles.iter().any(|(p, _)| p == name))
                || keep_account.as_ref().is_some_and(|a| *a == group.account);
            if matches_overview {
                if let Some(ref ov) = keep_name {
                    let leader = group.profiles.first().map(|(p, _)| p.clone());
                    group.profiles.retain(|(p, _)| {
                        let keep = p == ov || leader.as_deref() == Some(p.as_str());
                        if !keep {
                            cancelled_profiles.push(p.clone());
                        }
                        keep
                    });
                }
                kept_groups.push_back(group);
            } else {
                if group.running
                    && let Some(pos) = self.active_reads.iter().position(|t| t.id == group.id)
                {
                    let task = self.active_reads.swap_remove(pos);
                    task.cancel.store(true, Ordering::Release);
                    self.finishing.push(task);
                }
                for (name, _) in group.profiles {
                    cancelled_profiles.push(name);
                }
            }
        }
        self.groups = kept_groups;
        for name in cancelled_profiles {
            if keep_name.as_deref() == Some(name.as_str()) {
                continue;
            }
            if let Some(profile) = self.profiles.get_mut(&name) {
                profile.version = profile.version.wrapping_add(1);
                if matches!(profile.state, Some(ResultState::Refreshing)) {
                    profile.state = None;
                    profile.previous = None;
                }
            }
        }
        self.reap_finishing();
    }
}

fn recently_asked(profile: &Profile, attempts: &[Attempt], by_user: bool) -> bool {
    let floor = if by_user { ASK_JOIN } else { COOLDOWN };
    if by_user && profile.state.is_none() {
        return false;
    }
    profile.signed_out_at.is_some_and(|at| at.elapsed() < floor)
        || profile.account.as_ref().is_some_and(|account| {
            attempts.iter().any(|attempt| {
                attempt.account == *account
                    && attempt.at.elapsed() < floor
                    && (!by_user || profile.answered.is_some_and(|at| at >= attempt.at))
            })
        })
}

mod events;
mod lifecycle;
use lifecycle::timestamp_time;

#[cfg(test)]
#[path = "live_usage_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "live_usage/incomplete_tests.rs"]
mod incomplete_tests;

#[cfg(test)]
#[path = "live_usage/ask_tests.rs"]
mod ask_tests;
