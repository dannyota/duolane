#![cfg(unix)]
#![allow(dead_code)]

use crate::claude_accounts::live_usage::{LiveAccount, LiveClaudeUsage, LiveFailure};
use crate::providers::codex::live_usage::{LiveChatGptError, LiveChatGptFailure, LiveChatGptUsage};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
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
type Work = Box<dyn FnOnce() + Send>;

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

struct Profile {
    account: Option<LiveAccount>,
    identity: Option<String>,
    state: Option<ResultState<LiveClaudeUsage, LiveAccount, LiveFailure>>,
    signed_out_at: Option<Instant>,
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
            signed_out_at: None,
            version: 0,
            sequence: Arc::new(AtomicU64::new(0)),
            source: None,
        }
    }
}

struct Group {
    epoch: u64,
    account: LiveAccount,
    profiles: Vec<(String, u64)>,
    running: bool,
    started_at: Option<Instant>,
}

struct Attempt {
    epoch: u64,
    source: String,
    account: LiveAccount,
    at: Instant,
    result: Option<Result<LiveClaudeUsage, LiveFailure>>,
    identity: Option<String>,
}

enum Event {
    Checked {
        epoch: u64,
        name: String,
        version: u64,
        started_at: Instant,
        cancelled: bool,
        force: bool,
        result: Result<LiveAccount, LiveFailure>,
    },
    Started {
        epoch: u64,
        account: LiveAccount,
        at: Instant,
    },
    Read {
        epoch: u64,
        name: String,
        account: LiveAccount,
        cancelled: bool,
        result: Result<(LiveClaudeUsage, Option<String>), LiveFailure>,
    },
    Verified {
        epoch: u64,
        name: String,
        version: u64,
        account: LiveAccount,
        started_at: Instant,
        cancelled: bool,
        result: Result<LiveAccount, LiveFailure>,
        usage: LiveClaudeUsage,
    },
    Chat {
        epoch: u64,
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
    running: usize,
    open: bool,
    epoch: u64,
    next: SystemTime,
    cancel: Arc<AtomicBool>,
    chat_cancel: Option<watch::Sender<bool>>,
    chat_running: bool,
    chat_attempt: Option<Instant>,
    chat_tag: Option<String>,
    chat_state: Option<ResultState<LiveChatGptUsage, String, LiveChatGptFailure>>,
    chat_workers: Vec<std::thread::JoinHandle<()>>,
    work: Option<mpsc::Sender<Work>>,
    workers: Vec<std::thread::JoinHandle<()>>,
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
        let (work, tasks) = mpsc::channel::<Work>();
        let tasks = Arc::new(Mutex::new(tasks));
        let mut workers = Vec::new();
        for _ in 0..worker_count {
            let tasks = tasks.clone();
            workers.push(std::thread::spawn(move || {
                loop {
                    let task = match tasks.lock() {
                        Ok(receiver) => receiver.recv(),
                        Err(_) => return,
                    };
                    match task {
                        Ok(task) => task(),
                        Err(_) => return,
                    }
                }
            }));
        }
        Self {
            check: Arc::new(check),
            read: Arc::new(read),
            chat: Arc::new(chat),
            profiles: HashMap::new(),
            selected: Vec::new(),
            identities: BTreeMap::new(),
            attempts: Vec::new(),
            groups: VecDeque::new(),
            running: 0,
            open: false,
            epoch: 0,
            next: SystemTime::UNIX_EPOCH,
            cancel: Arc::new(AtomicBool::new(false)),
            chat_cancel: None,
            chat_running: false,
            chat_attempt: None,
            chat_tag: None,
            chat_state: None,
            chat_workers: Vec::new(),
            work: Some(work),
            workers,
            tx,
            rx,
        }
    }

    pub(super) fn open(
        &mut self,
        profiles: &[String],
        identities: &BTreeMap<String, String>,
        now: SystemTime,
    ) {
        if self.open {
            return;
        }
        self.epoch = self.epoch.wrapping_add(1);
        self.open = true;
        self.cancel = Arc::new(AtomicBool::new(false));
        self.refresh_claude(profiles, identities, now, true);
        self.start_chat();
    }

    pub(super) fn refresh(
        &mut self,
        profiles: &[String],
        identities: &BTreeMap<String, String>,
        now: SystemTime,
    ) {
        self.refresh_claude(profiles, identities, now, false);
        self.start_chat();
    }

    fn refresh_claude(
        &mut self,
        profiles: &[String],
        identities: &BTreeMap<String, String>,
        now: SystemTime,
        force: bool,
    ) {
        self.poll(now);
        if !self.open {
            return;
        }
        self.next = now.checked_add(PERIOD).unwrap_or(now);
        self.selected = profiles.to_vec();
        self.set_identities(identities);
        for name in profiles {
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
            profile.identity = Some(identity.clone());
            profile.state = Some(ResultState::Refreshing);
            let (name, version, epoch) = (name.clone(), profile.version, self.epoch);
            let (check, cancel, tx) = (self.check.clone(), self.cancel.clone(), self.tx.clone());
            if let Some(work) = &self.work {
                let _ = work.send(Box::new(move || {
                    if cancel.load(Ordering::Relaxed) {
                        return;
                    }
                    let started_at = Instant::now();
                    sequence.store(
                        crate::tui::account_details::next_sequence(),
                        Ordering::Relaxed,
                    );
                    let result = check(&name, &cancel);
                    let cancelled = cancel.load(Ordering::Relaxed);
                    let _ = tx.send(Event::Checked {
                        epoch,
                        name,
                        version,
                        started_at,
                        cancelled,
                        force,
                        result,
                    });
                }));
            }
        }
    }

    pub(super) fn is_open(&self) -> bool {
        self.open
    }

    pub(super) fn tick(&mut self, now: SystemTime) {
        self.poll(now);
        if self.open && now >= self.next {
            let names = self.selected.clone();
            let identities = self.identities.clone();
            self.refresh(&names, &identities, now);
        }
    }

    pub(super) fn close(&mut self) {
        self.open = false;
        self.poll(SystemTime::now());
        self.cancel.store(true, Ordering::Relaxed);
        self.chat_cancel.take();
        self.chat_running = false;
        self.groups.retain(|group| group.running);
        for profile in self.profiles.values_mut() {
            if matches!(profile.state, Some(ResultState::Refreshing)) {
                profile.state = None;
            }
        }
        if matches!(self.chat_state, Some(ResultState::Refreshing)) {
            self.chat_state = None;
        }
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
