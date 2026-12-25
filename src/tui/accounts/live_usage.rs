#![cfg(unix)]
#![allow(dead_code)]

use crate::claude_accounts::live_usage::{LiveAccount, LiveClaudeUsage, LiveFailure};
use crate::codex_accounts::view::LoginBinding;
use crate::providers::codex::live_usage::{LiveChatGptError, LiveChatGptFailure, LiveChatGptUsage};
use crate::providers::codex::translate::reasoning_signature::ReasoningAccount;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant, SystemTime};
use tokio::sync::watch;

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
type ReadChat =
    dyn Fn(watch::Receiver<bool>) -> Result<LiveChatGptUsage, LiveChatGptError> + Send + Sync;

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
        }
    }
}

struct Group {
    id: u64,
    open_epoch: u64,
    account: LiveAccount,
    profiles: Vec<(String, u64)>,
    running: bool,
    started_at: Option<Instant>,
}

struct Attempt {
    open_epoch: u64,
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
    open_epoch: u64,
    force: bool,
    sequence: Arc<AtomicU64>,
}

struct RunningTask {
    id: u64,
    name: String,
    cancel: Arc<AtomicBool>,
    handle: std::thread::JoinHandle<()>,
    is_read: bool,
}

struct RunningChat {
    id: u64,
    cancel: watch::Sender<bool>,
    handle: std::thread::JoinHandle<()>,
}

enum Event {
    Checked {
        id: u64,
        open_epoch: u64,
        name: String,
        version: u64,
        started_at: Instant,
        cancelled: bool,
        force: bool,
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
        started_at: Instant,
        cancelled: bool,
        result: Result<LiveChatGptUsage, LiveChatGptError>,
    },
}

pub(super) struct LiveUsage {
    check: Arc<Check>,
    read: Arc<ReadClaude>,
    chat: Arc<ReadChat>,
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
    open_epoch: u64,
    chat_enabled: bool,
    chat_login: Option<Option<LoginBinding>>,
    chat_bound: Option<LoginBinding>,
    previous_bound: Option<LoginBinding>,
    chat_running: Option<RunningChat>,
    finishing_chats: Vec<std::thread::JoinHandle<()>>,
    chat_attempt: Option<Instant>,
    chat_due: Option<Instant>,
    chat_tag: Option<String>,
    chat_state: Option<ResultState<LiveChatGptUsage, String, LiveChatGptFailure>>,
    chat_previous: Option<(LiveChatGptUsage, String, SystemTime)>,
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
            chat: Arc::new(chat),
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
            open_epoch: 0,
            chat_enabled: true,
            chat_login: None,
            chat_bound: None,
            previous_bound: None,
            chat_running: None,
            finishing_chats: Vec::new(),
            chat_attempt: None,
            chat_due: None,
            chat_tag: None,
            chat_state: None,
            chat_previous: None,
            tx,
            rx,
        }
    }

    pub(in crate::tui::accounts) fn set_chat_login(&mut self, login: Option<LoginBinding>) {
        self.chat_login = Some(login);
    }

    fn chat_bound_holds(&self, bound: Option<&LoginBinding>, tag: Option<&str>) -> bool {
        match &self.chat_login {
            None => true,
            Some(login) => login.as_ref().is_some_and(|login| {
                bound == Some(login)
                    && tag.is_none_or(|tag| {
                        ReasoningAccount::new(login.account.as_deref()).tag() == Some(tag)
                    })
            }),
        }
    }

    pub(in crate::tui::accounts) fn with_chat_enabled(mut self, enabled: bool) -> Self {
        self.chat_enabled = enabled;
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
            self.refresh_profiles(&[name.to_owned()], identities, false);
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
            self.refresh_profiles(&[name.to_owned()], identities, false);
        }
    }

    pub(in crate::tui::accounts) fn refresh_overview_claude(
        &mut self,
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
            self.refresh_profiles(&[name.to_owned()], identities, false);
        }
    }

    pub(in crate::tui::accounts) fn refresh_overview(
        &mut self,
        profile: Option<&str>,
        identities: &BTreeMap<String, String>,
        now: SystemTime,
    ) {
        self.refresh_overview_claude(profile, identities, now);
        self.start_chat();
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
        self.open_epoch = self.open_epoch.wrapping_add(1);
        self.usage_open = true;
        for group in &mut self.groups {
            group.open_epoch = self.open_epoch;
        }
        for queued in &mut self.check_queue {
            queued.open_epoch = self.open_epoch;
            queued.force = true;
        }
        self.selected = profiles.to_vec();
        if self.paused {
            return;
        }
        self.poll(now);
        self.refresh_profiles(profiles, identities, true);
        self.start_chat();
    }

    pub(super) fn refresh(
        &mut self,
        profiles: &[String],
        identities: &BTreeMap<String, String>,
        now: SystemTime,
    ) {
        self.poll(now);
        if self.paused || !self.usage_open {
            return;
        }
        self.selected = profiles.to_vec();
        self.refresh_profiles(profiles, identities, false);
        self.start_chat();
    }

    pub(super) fn refresh_profiles(
        &mut self,
        profiles: &[String],
        identities: &BTreeMap<String, String>,
        force: bool,
    ) {
        if self.paused || !self.is_active() {
            return;
        }
        self.set_identities(identities);
        for name in profiles {
            if Some(name.as_str()) == self.blocked_profile.as_deref() {
                continue;
            }
            let Some(identity) = identities.get(name) else {
                continue;
            };
            let profile = self
                .profiles
                .entry(name.clone())
                .or_insert_with(Profile::new);
            if matches!(profile.state, Some(ResultState::Refreshing)) {
                continue;
            }
            if !force
                && (profile
                    .signed_out_at
                    .is_some_and(|at| at.elapsed() < COOLDOWN)
                    || profile.account.as_ref().is_some_and(|account| {
                        self.attempts.iter().any(|attempt| {
                            attempt.account == *account && attempt.at.elapsed() < COOLDOWN
                        })
                    }))
            {
                continue;
            }
            profile.source = None;
            profile.sequence = Arc::new(AtomicU64::new(0));
            let sequence = profile.sequence.clone();
            profile.previous = match profile.state.take() {
                Some(ResultState::Value(value, account, observed)) => {
                    Some((value, account, observed, profile.identity.clone()))
                }
                _ => None,
            };
            profile.identity = Some(identity.clone());
            profile.state = Some(ResultState::Refreshing);
            self.check_queue.push_back(QueuedCheck {
                name: name.clone(),
                version: profile.version,
                open_epoch: self.open_epoch,
                force,
                sequence,
            });
        }
        self.start_queued_checks();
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
            self.refresh_profiles(&due, &identities, false);
        }
        if self.is_chat_due(now_mono) {
            self.start_chat();
        }
    }

    pub(super) fn close(&mut self) {
        self.usage_open = false;
        self.poll(SystemTime::now());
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

mod events;
mod lifecycle;
use lifecycle::timestamp_time;

#[cfg(test)]
#[path = "live_usage_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "live_usage/incomplete_tests.rs"]
mod incomplete_tests;
