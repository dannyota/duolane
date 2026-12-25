use super::store::{
    Auth, FILE_LOCK, READY, Store, default_auth, explain_file, not_signed_in, present,
};
use super::{default_login, override_login};
use crate::account_store::signals::Signals;
use crate::account_store::{clean, store};
use crate::paths;
use anyhow::{Context, Result, anyhow, bail};
use std::cell::Cell;
use std::fs::File;
use std::io::IsTerminal;
use std::ops::Deref;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const SELECTOR_LOCK: &str = ".selector.lock";
#[derive(Clone, Copy)]
pub(super) struct Waits {
    pub(super) account: Duration,
    pub(super) file: Duration,
    pub(super) selector: Duration,
}

pub(super) const WAITS: Waits = Waits {
    account: Duration::from_secs(10),
    file: Duration::from_secs(40),
    selector: Duration::from_secs(10),
};

pub(super) struct Held {
    file: File,
    kept: Cell<bool>,
}

impl Held {
    pub(super) fn keep_locked(&self) {
        self.kept.set(true);
    }
}

impl Deref for Held {
    type Target = File;

    fn deref(&self) -> &File {
        &self.file
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        if !self.kept.get() {
            let _ = rustix::fs::flock(&self.file, rustix::fs::FlockOperation::Unlock);
        }
    }
}

pub(super) struct Host<'a> {
    pub(super) config: &'a Path,
    pub(super) limit: Duration,
    pub(super) cancelled: &'a AtomicBool,
    pub(super) on_wait: &'a mut dyn FnMut(),
    pub(super) waits: Waits,
}

impl Host<'_> {
    fn exclusive(&mut self, dir: &File, name: &str, wait: Duration) -> Result<Option<Held>> {
        let deadline = Instant::now() + wait;
        let lock = store::lock_until_with(dir, name, deadline, self.cancelled, || {
            (self.on_wait)();
            std::thread::sleep(Duration::from_millis(10));
        })?;
        Ok(lock.map(|file| Held {
            file,
            kept: Cell::new(false),
        }))
    }

    fn lock(&mut self, dir: &File, file: &str, wait: Duration, name: &str) -> Result<Held> {
        self.exclusive(dir, file, wait)?.with_context(|| busy(name))
    }

    pub(super) fn lock_account(&mut self, store_dir: &File, name: &str) -> Result<Held> {
        self.lock(store_dir, &account_lock(name), self.waits.account, name)
    }

    pub(super) fn lock_file(&mut self, home: &File, name: &str) -> Result<Held> {
        self.lock(home, FILE_LOCK, self.waits.file, name)
    }

    pub(super) fn lock_selector(&mut self, store_dir: &File) -> Result<Held> {
        self.exclusive(store_dir, SELECTOR_LOCK, self.waits.selector)?
            .context(SELECTOR_BUSY)
    }
}

const SELECTOR_BUSY: &str = "the account selection is being changed; retry";

fn busy(name: &str) -> String {
    format!("account {name} is in use by another duolane process; retry when it finishes")
}

pub(super) fn interrupted(cancelled: &AtomicBool) -> Result<()> {
    if cancelled.load(Ordering::Relaxed) {
        bail!("interrupted");
    }
    Ok(())
}

pub(super) fn require_terminal(command: &str) -> Result<()> {
    if !std::io::stdin().is_terminal() || !std::io::stderr().is_terminal() {
        bail!(
            "duolane codex accounts {command} needs a terminal on standard input and standard error"
        );
    }
    Ok(())
}

pub(super) fn warn_override() {
    if let Some(sentence) = overridden() {
        eprintln!("warning: {sentence}");
    }
}

#[derive(Clone, Copy, PartialEq)]
enum State {
    Busy,
    Unsafe,
    NotSignedIn,
    SignedIn,
    RefreshesOnUse,
    Expired,
}

impl State {
    fn of(auth: Option<&Auth>, ready: bool) -> Self {
        let Some(auth) = auth.filter(|_| ready) else {
            return Self::NotSignedIn;
        };
        let now = jiff::Timestamp::now().as_millisecond();
        if i64::try_from(auth.stored.expires).is_ok_and(|expires| expires <= now) {
            if auth.stored.refresh.is_empty() {
                Self::Expired
            } else {
                Self::RefreshesOnUse
            }
        } else {
            Self::SignedIn
        }
    }

    fn usable(self) -> bool {
        matches!(self, Self::SignedIn | Self::RefreshesOnUse)
    }

    fn label(self) -> &'static str {
        match self {
            Self::Busy => "busy",
            Self::Unsafe => "unsafe",
            Self::NotSignedIn => "not signed in",
            Self::SignedIn => "signed in",
            Self::RefreshesOnUse => "refreshes on use",
            Self::Expired => "expired",
        }
    }
}

struct Row {
    name: String,
    email: Option<String>,
    account: Option<String>,
    state: State,
    failure: Option<String>,
}

impl Row {
    fn new(name: &str, auth: Option<&Auth>, state: State) -> Self {
        Self {
            name: name.to_owned(),
            email: auth.and_then(|auth| auth.email.clone()),
            account: auth.and_then(|auth| auth.stored.account_id.clone()),
            state,
            failure: None,
        }
    }

    fn identity(&self) -> Option<(&str, String)> {
        Some((
            self.account.as_deref()?,
            self.email.as_ref()?.to_lowercase(),
        ))
    }
}

fn default_row() -> Row {
    match default_login().map(|path| default_auth(&path)) {
        Some(Err(_)) => Row::new("default", None, State::Unsafe),
        Some(Ok(auth)) => Row::new("default", auth.as_ref(), State::of(auth.as_ref(), true)),
        None => Row::new("default", None, State::NotSignedIn),
    }
}

fn named_row(accounts: &Store, name: &str) -> Row {
    let _lock = match store::try_lock_shared(&accounts.dir, &account_lock(name)) {
        Ok(Some(lock)) => lock,
        locked => {
            let state = if locked.is_ok() {
                State::Busy
            } else {
                State::Unsafe
            };
            let mut row = Row::new(name, None, state);
            row.failure = unregistered(accounts, name);
            return row;
        }
    };
    match accounts.home(name) {
        Ok(home) => {
            let auth = home.as_ref().and_then(|home| home.auth.as_ref());
            let ready = home.as_ref().is_some_and(|home| home.ready);
            let mut row = Row::new(name, auth, State::of(auth, ready));
            row.failure = accounts.require_registered(name, home).err();
            row
        }
        Err(failure) => {
            let mut row = Row::new(name, None, State::Unsafe);
            row.failure = Some(failure);
            row
        }
    }
}

fn unregistered(accounts: &Store, name: &str) -> Option<String> {
    match accounts.open_home(name, false) {
        Ok(Some(home)) if matches!(present(&home, READY), Ok(true)) => None,
        Ok(_) => Some(not_signed_in(name)),
        Err(failure) => Some(failure),
    }
}

pub(super) fn twin(accounts: &Store, name: &str, auth: &Auth) -> Option<String> {
    let added = Row::new(name, Some(auth), State::SignedIn);
    let identity = added.identity()?;
    let others = accounts.names().unwrap_or_default();
    std::iter::once(default_row())
        .chain(
            others
                .iter()
                .filter(|other| *other != name)
                .map(|other| named_row(accounts, other)),
        )
        .find(|row| row.identity().as_ref() == Some(&identity))
        .map(|row| row.name)
}

pub(super) fn account_lock(name: &str) -> String {
    format!(".account-{name}.lock")
}

fn overridden() -> Option<String> {
    override_login()
        .map(|(variable, _)| format!("{variable} is set, so duolane ignores the selected account"))
}

fn table(rows: &[Row], selected: Option<&str>) {
    let cells: Vec<[String; 4]> = rows
        .iter()
        .enumerate()
        .map(|(index, row)| {
            let same = row.identity().and_then(|identity| {
                rows[..index]
                    .iter()
                    .find(|other| other.identity().as_ref() == Some(&identity))
            });
            [
                row.name.clone(),
                row.email
                    .as_deref()
                    .map(clean)
                    .filter(|email| !email.is_empty())
                    .unwrap_or_else(|| "unknown".into()),
                row.state.label().into(),
                same.map(|other| format!("same as {}", other.name))
                    .unwrap_or_default(),
            ]
        })
        .collect();
    let titles = ["NAME", "ACCOUNT", "LOGIN", ""].map(str::to_owned);
    let widths: [usize; 4] = std::array::from_fn(|column| {
        cells
            .iter()
            .chain([&titles])
            .map(|row| row[column].chars().count())
            .max()
            .unwrap_or(0)
    });
    let print = |marker: &str, row: &[String; 4]| {
        let joined: Vec<String> = row
            .iter()
            .zip(widths)
            .map(|(cell, width)| format!("{cell:<width$}"))
            .collect();
        println!(" {marker} {}", joined.join("   ").trim_end());
    };
    print(" ", &titles);
    for (row, cells) in rows.iter().zip(&cells) {
        let marker = if selected == Some(row.name.as_str()) {
            "●"
        } else {
            " "
        };
        print(marker, cells);
    }
}

pub fn list() -> Result<()> {
    let ignored = overridden();
    let mut rows = vec![default_row()];
    let mut failures = Vec::new();
    let mut selected = Some("default".to_owned());
    match Store::open() {
        Ok(None) => {}
        Err(failure) => {
            selected = None;
            failures.push(failure);
        }
        Ok(Some(accounts)) => {
            let listed = match accounts.names() {
                Ok(names) => {
                    rows.extend(names.iter().map(|name| named_row(&accounts, name)));
                    true
                }
                Err(failure) => {
                    failures.push(failure);
                    false
                }
            };
            match accounts.saved() {
                Ok(saved) => {
                    let saved = saved.unwrap_or_else(|| "default".into());
                    if ignored.is_none() && saved != "default" {
                        match rows.iter().find(|row| row.name == saved) {
                            Some(row) => failures.extend(row.failure.clone()),
                            None if listed => failures.push(not_signed_in(&saved)),
                            None => {}
                        }
                    }
                    selected = Some(saved);
                }
                Err(failure) => {
                    selected = None;
                    if ignored.is_none() {
                        failures.push(failure);
                    }
                }
            }
        }
    }
    table(&rows, selected.as_deref());
    for failure in failures {
        println!("{}", crate::text::terminal_text(&failure));
    }
    if let Some(sentence) = ignored {
        println!("{sentence}");
    }
    Ok(())
}

pub fn select(name: &str) -> Result<()> {
    warn_override();
    let signals = Signals::install()?;
    let cancelled = signals.cancel_flag();
    select_in(&paths::config_dir(), name, WAITS.selector, cancelled, || {})?;
    println!("Codex requests now use {name}.");
    Ok(())
}

pub(super) fn select_in(
    config: &Path,
    name: &str,
    wait: Duration,
    cancelled: &AtomicBool,
    saved: impl FnOnce(),
) -> Result<()> {
    let accounts = Store::open_in(config).map_err(|failure| anyhow!(failure))?;
    let Some(accounts) = accounts else {
        if name == "default" {
            return Ok(());
        }
        bail!(not_signed_in(name));
    };
    let _account = if name == "default" {
        None
    } else {
        let lock = store::try_lock_shared(&accounts.dir, &account_lock(name))?
            .with_context(|| busy(name))?;
        let home = accounts
            .registered(name)
            .map_err(|failure| anyhow!(failure))?;
        if !State::of(home.auth.as_ref(), true).usable() {
            bail!(not_signed_in(name));
        }
        Some(lock)
    };
    let deadline = Instant::now() + wait;
    let _selector = store::lock_until(&accounts.dir, SELECTOR_LOCK, deadline, cancelled)?
        .context(SELECTOR_BUSY)?;
    store::private_replace(&accounts.dir, ".selected", format!("{name}\n").as_bytes())
        .map_err(|error| anyhow!(explain_file(error, &accounts.selected_path())))?;
    saved();
    Ok(())
}
