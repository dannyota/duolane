use super::store::{Auth, Home, Store, default_auth, explain_file, not_signed_in};
use super::{default_login, override_login};
use crate::account_store::signals::Signals;
use crate::account_store::{clean, store};
use crate::paths;
use anyhow::{Context, Result, anyhow, bail};
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

const SELECTOR_LOCK: &str = ".selector.lock";
const SELECTOR_WAIT: Duration = Duration::from_secs(10);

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
}

impl Row {
    fn new(name: &str, auth: Option<&Auth>, state: State) -> Self {
        Self {
            name: name.to_owned(),
            email: auth.and_then(|auth| auth.email.clone()),
            account: auth.and_then(|auth| auth.stored.account_id.clone()),
            state,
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
        Ok(None) => return Row::new(name, None, State::Busy),
        Err(_) => return Row::new(name, None, State::Unsafe),
    };
    match accounts.home(name) {
        Ok(Some(Home { auth, ready, .. })) => {
            Row::new(name, auth.as_ref(), State::of(auth.as_ref(), ready))
        }
        Ok(None) => Row::new(name, None, State::NotSignedIn),
        Err(_) => Row::new(name, None, State::Unsafe),
    }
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
            match accounts.names() {
                Ok(names) => rows.extend(names.iter().map(|name| named_row(&accounts, name))),
                Err(failure) => failures.push(failure),
            }
            match accounts.saved() {
                Ok(saved) => {
                    let saved = saved.unwrap_or_else(|| "default".into());
                    if ignored.is_none()
                        && saved != "default"
                        && let Err(failure) = accounts.registered(&saved)
                    {
                        failures.push(failure);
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
    if let Some(sentence) = overridden() {
        eprintln!("warning: {sentence}");
    }
    let signals = Signals::install()?;
    select_in(&paths::config_dir(), name, signals.cancel_flag(), || {})?;
    println!("Codex requests now use {name}.");
    Ok(())
}

fn select_in(
    config: &Path,
    name: &str,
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
    let _account =
        if name == "default" {
            None
        } else {
            let lock = store::try_lock_shared(&accounts.dir, &account_lock(name))?.with_context(|| {
            format!("account {name} is in use by another duolane process; retry when it finishes")
        })?;
            let home = accounts
                .registered(name)
                .map_err(|failure| anyhow!(failure))?;
            if !State::of(home.auth.as_ref(), true).usable() {
                bail!(not_signed_in(name));
            }
            Some(lock)
        };
    let deadline = Instant::now() + SELECTOR_WAIT;
    let _selector = store::lock_until(&accounts.dir, SELECTOR_LOCK, deadline, cancelled)?
        .context("the account selection is being changed; retry")?;
    store::private_replace(&accounts.dir, ".selected", format!("{name}\n").as_bytes())
        .map_err(|error| anyhow!(explain_file(error, &accounts.selected_path())))?;
    saved();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn use_keeps_the_account_lock_until_the_selection_is_written() {
        let root = tempfile::tempdir().unwrap();
        let store_path = root.path().join("codex-accounts");
        let home = store_path.join("work");
        std::fs::create_dir_all(&home).unwrap();
        for dir in [root.path(), &store_path, &home] {
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        for (name, content) in [
            (".duolane-ready", "ready\n"),
            ("auth.json.duolane.lock", ""),
            ("auth.json", r#"{"tokens":{"access_token":"toy"}}"#),
        ] {
            let path = home.join(name);
            std::fs::write(&path, content).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
        let exclusive = || {
            let file = std::fs::File::open(store_path.join(".account-work.lock")).unwrap();
            file.try_lock().is_ok()
        };
        let mut observed = false;
        select_in(root.path(), "work", &AtomicBool::new(false), || {
            assert!(std::fs::read(store_path.join(".selected")).unwrap() == b"work\n");
            assert!(!exclusive());
            observed = true;
        })
        .unwrap();
        assert!(observed && exclusive());
    }
}
