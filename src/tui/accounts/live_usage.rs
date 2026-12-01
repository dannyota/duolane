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
    signed_out_at: Option<SystemTime>,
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
}

struct Attempt {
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
        result: Result<LiveAccount, LiveFailure>,
    },
    Started {
        name: String,
        account: LiveAccount,
        at: Instant,
    },
    Read {
        epoch: u64,
        name: String,
        account: LiveAccount,
        result: Result<(LiveClaudeUsage, Option<String>), LiveFailure>,
    },
    Verified {
        epoch: u64,
        name: String,
        version: u64,
        account: LiveAccount,
        result: Result<LiveAccount, LiveFailure>,
        usage: LiveClaudeUsage,
    },
    Chat {
        epoch: u64,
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
    chat_attempt: Option<SystemTime>,
    chat_tag: Option<String>,
    chat_state: Option<ResultState<LiveChatGptUsage, String, LiveChatGptFailure>>,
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
        Self::with_started_reader(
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
        Self::with_started_reader(check, read, chat, 2)
    }

    fn with_started_reader(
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
        self.refresh(profiles, identities, now);
    }

    pub(super) fn refresh(
        &mut self,
        profiles: &[String],
        identities: &BTreeMap<String, String>,
        now: SystemTime,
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
            if matches!(profile.state, Some(ResultState::Refreshing))
                || profile
                    .signed_out_at
                    .is_some_and(|at| elapsed(now, at) < COOLDOWN)
            {
                continue;
            }
            if profile.account.as_ref().is_some_and(|account| {
                self.attempts
                    .iter()
                    .any(|attempt| attempt.account == *account && attempt.at.elapsed() < COOLDOWN)
            }) {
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
                    sequence.store(
                        crate::tui::account_details::next_sequence(),
                        Ordering::Relaxed,
                    );
                    let result = check(&name, &cancel);
                    let _ = tx.send(Event::Checked {
                        epoch,
                        name,
                        version,
                        result,
                    });
                }));
            }
        }
        self.start_chat(now);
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

    pub(super) fn shutdown(&mut self) {
        self.close();
        self.work.take();
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        for worker in self.workers.drain(..) {
            while !worker.is_finished() && std::time::Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(10));
            }
            if worker.is_finished() {
                let _ = worker.join();
            }
        }
    }

    fn start_chat(&mut self, now: SystemTime) {
        if self.chat_running
            || self
                .chat_attempt
                .is_some_and(|at| elapsed(now, at) < COOLDOWN)
        {
            return;
        }
        let (sender, receiver) = watch::channel(false);
        self.chat_cancel = Some(sender);
        self.chat_running = true;
        self.chat_attempt = Some(now);
        self.chat_tag = None;
        self.chat_state = Some(ResultState::Refreshing);
        let (chat, tx, epoch) = (self.chat.clone(), self.tx.clone(), self.epoch);
        self.workers.push(std::thread::spawn(move || {
            let result = chat(receiver);
            let _ = tx.send(Event::Chat { epoch, result });
        }));
    }

    fn poll(&mut self, now: SystemTime) {
        while let Ok(event) = self.rx.try_recv() {
            match event {
                Event::Checked {
                    epoch,
                    name,
                    version,
                    result,
                } if self.open && epoch == self.epoch => self.checked(name, version, result, now),
                Event::Started { name, account, at } => {
                    self.attempts.retain(|a| a.account != account);
                    self.attempts.push(Attempt {
                        source: name.clone(),
                        account,
                        at,
                        result: None,
                        identity: self.profiles.get(&name).and_then(|p| p.identity.clone()),
                    });
                }
                Event::Read {
                    epoch,
                    name,
                    account,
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
                            let result = if source.is_some() {
                                result
                            } else {
                                Err(LiveFailure::NotAvailable)
                            };
                            self.completed(group, result, now, source);
                        }
                    }
                }
                Event::Verified {
                    epoch,
                    name,
                    version,
                    account,
                    result,
                    usage,
                } if self.open && epoch == self.epoch => {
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
                                profile.signed_out_at = Some(now);
                                ResultState::Failed(LiveFailure::SignedOut)
                            }
                            Err(error) => ResultState::Failed(error),
                        });
                    }
                }
                Event::Chat { epoch, result } if self.open && epoch == self.epoch => {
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
                _ => {}
            }
        }
        self.start_queued(now);
    }

    fn checked(
        &mut self,
        name: String,
        version: u64,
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
                profile.signed_out_at = Some(now);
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
        } else if let Some(attempt) = self
            .attempts
            .iter()
            .find(|a| a.account == account && a.at.elapsed() < COOLDOWN)
        {
            if let Some(result) = &attempt.result {
                self.completed(
                    Group {
                        epoch: self.epoch,
                        account,
                        profiles: vec![(name, version)],
                        running: false,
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
            });
        }
    }

    fn start_queued(&mut self, _now: SystemTime) {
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
            self.running += 1;
            let (read, cancel, tx) = (self.read.clone(), self.cancel.clone(), self.tx.clone());
            if let Some(work) = &self.work {
                let _ = work.send(Box::new(move || {
                    let result = if cancel.load(Ordering::Relaxed) {
                        Err(LiveFailure::NotAvailable)
                    } else {
                        read(&name, &account, &cancel, &|| {
                            let _ = tx.send(Event::Started {
                                name: name.clone(),
                                account: account.clone(),
                                at: Instant::now(),
                            });
                        })
                    };
                    let _ = tx.send(Event::Read {
                        epoch,
                        name,
                        account,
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
                            let result = check(&name, &cancel);
                            let _ = tx.send(Event::Verified {
                                epoch,
                                name,
                                version,
                                account,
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

mod lifecycle;
use lifecycle::{elapsed, timestamp_time};

#[cfg(test)]
#[path = "live_usage_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "live_usage/incomplete_tests.rs"]
mod incomplete_tests;
