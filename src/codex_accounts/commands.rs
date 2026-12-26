use super::roster::{Locks, Parsed, Reader, mark_twins, state};
use super::store::{Auth, FILE_LOCK, Store, explain_file, not_signed_in};
use super::view::{
    ACCOUNT_CHANGED, Expected, Row, SavedSelection, State, override_sentence, use_refusal,
};
use super::{override_login, set};
use crate::account_store::identity::identity;
use crate::account_store::recorded_login::Confirmed;
use crate::account_store::signals::Signals;
use crate::account_store::{clean, store};
use crate::paths;
use anyhow::{Context, Result, anyhow, bail, ensure};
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
    pub(super) on_wait: &'a mut dyn FnMut(Option<&str>),
    pub(super) waits: Waits,
}

impl Host<'_> {
    fn exclusive(
        &mut self,
        dir: &File,
        file: &str,
        wait: Duration,
        waiting: Option<&str>,
    ) -> Result<Option<Held>> {
        let deadline = Instant::now() + wait;
        let lock = store::lock_until_with(dir, file, deadline, self.cancelled, || {
            (self.on_wait)(waiting);
            std::thread::sleep(Duration::from_millis(10));
        })?;
        Ok(lock.map(|file| Held {
            file,
            kept: Cell::new(false),
        }))
    }

    fn lock(&mut self, dir: &File, file: &str, wait: Duration, name: &str) -> Result<Held> {
        self.exclusive(dir, file, wait, Some(name))?
            .with_context(|| busy(name))
    }

    pub(super) fn lock_account(&mut self, store_dir: &File, name: &str) -> Result<Held> {
        self.lock(store_dir, &home_lock(name), self.waits.account, name)
    }

    pub(super) fn lock_file(&mut self, home: &File, name: &str) -> Result<Held> {
        self.lock(home, FILE_LOCK, self.waits.file, name)
    }

    pub(super) fn lock_selector(&mut self, store_dir: &File) -> Result<Held> {
        self.exclusive(store_dir, SELECTOR_LOCK, self.waits.selector, None)?
            .context(SELECTOR_BUSY)
    }
}

const SELECTION_CHANGED: &str = "Selection not saved; reload and retry";
const SELECTOR_BUSY: &str = "the account selection is being changed; retry";

fn busy(name: &str) -> String {
    format!(
        "another sign-in, removal, or token refresh is running for {name}; retry when it finishes"
    )
}

pub(super) fn waiting_notice() -> impl FnMut(Option<&str>) {
    let mut told = false;
    move |waiting| {
        if let Some(name) = waiting
            && !told
        {
            told = true;
            eprintln!("waiting for another sign-in, removal, or token refresh of {name}");
        }
    }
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

pub(super) fn twin(homes: &Store, name: &str, login: &Auth) -> Option<String> {
    let added = (
        login
            .stored
            .account_id
            .clone()
            .filter(|id| !id.is_empty())?,
        login.email.as_ref()?.to_lowercase(),
    );
    let mut reader = Reader::default();
    let others = homes.names().unwrap_or_default();
    std::iter::once(reader.default_row())
        .chain(
            others
                .iter()
                .filter(|other| *other != name)
                .map(|other| reader.named_row(homes, other, Locks::Shared)),
        )
        .find(|row| {
            row.identity()
                .is_some_and(|(account, email)| account == added.0 && email == added.1)
        })
        .map(|row| row.name)
}

pub(super) fn home_lock(name: &str) -> String {
    format!(".account-{name}.lock")
}

fn overridden() -> Option<String> {
    override_login().map(|(variable, _)| override_sentence(variable))
}

fn table(rows: &[Row], selected: Option<&str>) {
    let cells: Vec<[String; 4]> = rows
        .iter()
        .map(|row| {
            [
                row.name.clone(),
                row.email()
                    .map(clean)
                    .filter(|email| !email.is_empty())
                    .unwrap_or_else(|| "unknown".into()),
                row.state.label().into(),
                row.same_as
                    .as_ref()
                    .map(|other| format!("same as {other}"))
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
    let mut listing = Reader::default().listing(Locks::Shared);
    mark_twins(&mut listing.rows);
    table(&listing.rows, listing.selected.as_deref());
    let file_errors: Vec<(&str, &str)> = listing
        .rows
        .iter()
        .filter(|row| row.state == State::Unsafe)
        .filter_map(|row| Some((row.name.as_str(), row.failure.as_deref()?)))
        .collect();
    let lines = file_errors
        .iter()
        .map(|(name, failure)| format!("{name}: {failure}"));
    let others = listing
        .failures
        .iter()
        .filter(|failure| !file_errors.iter().any(|(_, shown)| shown == failure))
        .cloned();
    for line in lines.chain(others) {
        println!("{}", crate::text::terminal_text(&line));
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
    select_in(
        &paths::config_dir(),
        name,
        WAITS.selector,
        cancelled,
        None,
        || {},
    )?;
    match override_login() {
        Some((variable, _)) => println!(
            "Saved {name}; it takes effect when {variable} is no longer set for duolane serve."
        ),
        None => println!("{}", selected_text(name)),
    }
    if name == "default" {
        warn_unusable_default();
    }
    Ok(())
}

pub(crate) fn select_expected(name: &str, expected: Expected<'_>) -> Result<String, String> {
    let (config, wait) = (paths::config_dir(), Duration::ZERO);
    let cancelled = AtomicBool::new(false);
    select_in(&config, name, wait, &cancelled, Some(expected), || {})
        .map(|()| selected_text(name))
        .map_err(|error| format!("{error:#}"))
}

fn selected_text(name: &str) -> String {
    format!("Codex requests now use {name}.")
}

fn check_expected(expected: Expected<'_>, homes: Option<&Store>, name: &str) -> Result<()> {
    let selection = homes.map_or(SavedSelection::Absent, |homes| homes.selection().into());
    ensure!(selection == *expected.selection, SELECTION_CHANGED);
    let mut reader = Reader::default();
    let row = match homes {
        Some(homes) if name != "default" => reader.named_row(homes, name, Locks::None),
        _ => reader.default_row(),
    };
    ensure!(
        expected.binding.unchanged(name, &row.binding),
        ACCOUNT_CHANGED
    );
    match use_refusal(name, row.state) {
        Some(refusal) => bail!(refusal),
        None => Ok(()),
    }
}

pub(super) fn check_confirmed(
    homes: &Store,
    name: &str,
    home: &File,
    confirmed: &Confirmed,
) -> Result<()> {
    let row = Reader::default().named_row(homes, name, Locks::None);
    let expected = Some(confirmed.identity.as_str());
    ensure!(
        identity(home)?.as_deref() == expected
            && row.binding.command_identity().as_deref() == expected
            && row.recorded_login() == confirmed.login,
        ACCOUNT_CHANGED
    );
    Ok(())
}

fn warn_unusable_default() {
    let row = Reader::default().default_row();
    let next = if set("CODEX_HOME").is_some() {
        "unset CODEX_HOME, then run codex login"
    } else {
        "run codex login"
    };
    let problem = match row.state {
        State::NotSignedIn => Some(format!("default is not signed in; {next}")),
        State::Expired => Some(format!("default login expired; {next}")),
        State::Unsafe => row.failure,
        _ => None,
    };
    if let Some(problem) = problem {
        eprintln!("warning: {}", crate::text::terminal_text(&problem));
    }
}

pub(super) fn select_in(
    config: &Path,
    name: &str,
    wait: Duration,
    cancelled: &AtomicBool,
    expected: Option<Expected<'_>>,
    saved: impl FnOnce(),
) -> Result<()> {
    let homes = Store::open_in(config).map_err(|failure| anyhow!(failure))?;
    let Some(homes) = homes else {
        if name == "default" {
            return expected.map_or(Ok(()), |expected| check_expected(expected, None, name));
        }
        bail!(not_signed_in(name));
    };
    let _account = if name == "default" {
        None
    } else {
        let lock =
            store::try_lock_shared(&homes.dir, &home_lock(name))?.with_context(|| busy(name))?;
        let home = homes.registered(name).map_err(|failure| anyhow!(failure))?;
        let login = home.login.map(Parsed::from);
        match state(login.as_ref()) {
            State::Expired => {
                bail!("Codex account {name} login expired; run duolane codex accounts login {name}")
            }
            found if !found.usable() => bail!(not_signed_in(name)),
            _ => {}
        }
        Some(lock)
    };
    let deadline = Instant::now() + wait;
    let _selector = store::lock_until(&homes.dir, SELECTOR_LOCK, deadline, cancelled)?
        .context(SELECTOR_BUSY)?;
    if let Some(expected) = expected {
        check_expected(expected, Some(&homes), name)?;
    }
    store::private_replace(&homes.dir, ".selected", format!("{name}\n").as_bytes())
        .map_err(|error| anyhow!(explain_file(error, &homes.selected_path())))?;
    saved();
    Ok(())
}
