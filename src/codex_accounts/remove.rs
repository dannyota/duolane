use super::codex_cli::{self, Codex};
use super::commands::{self, Host, interrupted};
use super::store::{AUTH, FILE_LOCK, READY, Store, explain_file, present, unlink};
use crate::account_store::process::run_bounded;
use crate::account_store::signals::Signals;
use crate::account_store::{identity::identity, store, tree};
use crate::paths;
use anyhow::{Context, Result, anyhow, ensure};
use rustix::fs::Mode;
use std::fs::File;
use std::io::{BufRead, Read, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

const FILE_WAIT: Duration = Duration::from_secs(40);
const CHANGED: &str = "account changed or identity unknown; reload and retry";

pub(super) struct Target {
    accounts: Store,
    name: String,
    home: File,
    path: PathBuf,
}

pub fn remove(name: &str, yes: bool, expected: Option<&str>) -> Result<()> {
    commands::require_terminal("remove")?;
    let target = open_target(&paths::config_dir(), name, expected)?;
    if !yes && !confirmed(name)? {
        println!("Kept {name}.");
        return Ok(());
    }
    let signals = Signals::install()?;
    let mut host = Host {
        config: &paths::config_dir(),
        limit: codex_cli::RUN_LIMIT,
        cancelled: signals.cancel_flag(),
        on_wait: &mut || {},
    };
    let reset = remove_in(&mut host, codex_cli::find, &target)?;
    println!("Removed {name}.");
    if reset {
        println!("default is now selected.");
    }
    Ok(())
}

pub(super) fn open_target(config: &Path, name: &str, expected: Option<&str>) -> Result<Target> {
    ensure!(name != "default", "the default login cannot be removed");
    let unknown = || format!("unknown Codex account {name}");
    let accounts = Store::open_in(config)
        .map_err(|failure| anyhow!(failure))?
        .with_context(unknown)?;
    let home = tree::open_owned_child(&accounts.dir, name)?.with_context(unknown)?;
    if let Some(expected) = expected {
        ensure!(identity(&home)?.as_deref() == Some(expected), CHANGED);
    }
    let path = accounts.home_path(name);
    walk(&home, &path)?;
    Ok(Target {
        accounts,
        name: name.to_owned(),
        home,
        path,
    })
}

fn walk(home: &File, path: &Path) -> Result<()> {
    tree::walk(home, 0).with_context(|| format!("cannot remove {path:?}; nothing changed"))
}

fn confirmed(name: &str) -> Result<bool> {
    eprint!("Sign out of ChatGPT account {name} and delete its Codex home? Type yes to confirm: ");
    std::io::stderr().flush()?;
    let mut answer = String::new();
    std::io::stdin().lock().take(65).read_line(&mut answer)?;
    Ok(answer == "yes\n" || answer == "yes\r\n")
}

pub(super) fn remove_in(
    host: &mut Host,
    find: impl FnOnce() -> Result<PathBuf>,
    target: &Target,
) -> Result<bool> {
    let Target {
        accounts,
        name,
        home,
        path,
    } = target;
    let account = host.lock_account(&accounts.dir, name)?;
    let file = match store::open_existing_private_readonly(home, FILE_LOCK) {
        Ok(Some(_)) => Some(host.lock(home, FILE_LOCK, FILE_WAIT, name)?),
        Ok(None) | Err(_) => None,
    };
    let current = tree::open_owned_child(&accounts.dir, name)?.context(CHANGED)?;
    let (before, after) = (home.metadata()?, current.metadata()?);
    ensure!(
        before.dev() == after.dev() && before.ino() == after.ino(),
        CHANGED
    );
    walk(home, path)?;
    store::open_existing_private_readonly(&accounts.dir, ".selected")
        .map_err(|error| anyhow!(explain_file(error, &accounts.selected_path())))?;
    interrupted(host.cancelled)?;

    if present(home, AUTH)? {
        if let Some(unsafe_path) = unsafe_path(accounts, name, home) {
            eprintln!("skipped codex logout because {unsafe_path:?} is unsafe");
        } else {
            let program = find()?;
            let locks: Vec<&File> = std::iter::once(&*account).chain(file.as_deref()).collect();
            let codex = Codex {
                program: &program,
                home,
                path,
                locks: &locks,
            };
            let mut logout = codex.quiet(&["logout"])?;
            let status = run_bounded(&mut logout, host.limit, host.cancelled);
            interrupted(host.cancelled)?;
            ensure!(
                status?.is_some_and(|status| status.success()),
                "Codex logout failed; account kept"
            );
        }
    }
    interrupted(host.cancelled)?;

    let selector = host.lock_selector(&accounts.dir)?;
    let reset = matches!(accounts.saved(), Ok(Some(saved)) if saved == *name);
    if reset {
        store::private_replace(&accounts.dir, ".selected", b"default\n")
            .map_err(|error| anyhow!(explain_file(error, &accounts.selected_path())))?;
    }
    drop(selector);
    delete_home(&accounts.dir, name, home, || {})?;
    Ok(reset)
}

fn unsafe_path(accounts: &Store, name: &str, home: &File) -> Option<PathBuf> {
    let path = accounts.home_path(name);
    if !matches!(accounts.open_home(name, false), Ok(Some(_))) {
        return Some(path);
    }
    if store::open_existing_private_readonly(home, AUTH).is_err() {
        return Some(path.join(AUTH));
    }
    match codex_cli::unsafe_entry(home) {
        Ok(None) => None,
        Ok(Some(entry)) => Some(path.join(entry)),
        Err(_) => Some(path),
    }
}

pub(super) fn delete_home(
    store_dir: &File,
    name: &str,
    home: &File,
    unregistered: impl FnOnce(),
) -> Result<()> {
    if home.metadata()?.mode() & 0o7777 != 0o700 {
        rustix::fs::fchmod(home, Mode::RWXU)?;
    }
    unlink(home, READY)?;
    unregistered();
    store::remove_dir_tree_nofollow(store_dir, name, home)
}
