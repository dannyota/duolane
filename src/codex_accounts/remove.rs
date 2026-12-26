use super::codex_cli::{self, Codex};
use super::commands::{self, Held, Host, WAITS, interrupted};
use super::roster::{Locks, Reader};
use super::store::{AUTH, FILE_LOCK, READY, Store, explain_file, present, unlink};
use super::view::ACCOUNT_CHANGED;
use crate::account_store::process::run_bounded;
use crate::account_store::recorded_login::Confirmed;
use crate::account_store::signals::Signals;
use crate::account_store::{clean, identity::identity, store, tree};
use crate::paths;
use anyhow::{Context, Result, anyhow, ensure};
use rustix::fs::Mode;
use std::fs::File;
use std::io::{BufRead, Read, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

const KEPT: &str = "Codex logout failed; account kept";

pub(super) struct Target {
    homes: Store,
    name: String,
    home: File,
    path: PathBuf,
    expected: Option<Confirmed>,
    prompted: Option<String>,
}

#[derive(Debug)]
pub(super) struct Removed {
    reset: bool,
    sign_out_skipped: bool,
}

pub fn remove(name: &str, yes: bool, expected: Option<Confirmed>) -> Result<bool> {
    commands::require_terminal("remove")?;
    let mut target = open_target(&paths::config_dir(), name, expected)?;
    if !yes && !confirmed(&mut target)? {
        println!("Kept {name}.");
        return Ok(false);
    }
    let signals = Signals::install()?;
    let mut host = Host {
        config: &paths::config_dir(),
        limit: codex_cli::RUN_LIMIT,
        cancelled: signals.cancel_flag(),
        on_wait: &mut commands::waiting_notice(),
        waits: WAITS,
    };
    let removed = remove_in(&mut host, codex_cli::find, &target)?;
    println!("Removed {name}.");
    if removed.reset {
        println!("default is now selected.");
    }
    Ok(removed.sign_out_skipped)
}

pub(super) fn open_target(
    config: &Path,
    name: &str,
    expected: Option<Confirmed>,
) -> Result<Target> {
    ensure!(
        name != "default",
        "default (~/.codex) belongs to Codex CLI and cannot be removed"
    );
    let unknown = || format!("unknown Codex account {name}");
    let homes = Store::open_in(config)
        .map_err(|failure| anyhow!(failure))?
        .with_context(unknown)?;
    let home = tree::open_owned_child(&homes.dir, name)?.with_context(unknown)?;
    if let Some(expected) = &expected {
        ensure!(
            identity(&home)?.as_ref() == Some(&expected.identity),
            ACCOUNT_CHANGED
        );
    }
    let path = homes.home_path(name);
    walk(&home, &path)?;
    Ok(Target {
        homes,
        name: name.to_owned(),
        home,
        path,
        expected,
        prompted: None,
    })
}

fn walk(home: &File, path: &Path) -> Result<()> {
    tree::walk(home, 0).with_context(|| format!("cannot remove {path:?}; nothing changed"))
}

fn confirmed(target: &mut Target) -> Result<bool> {
    let Target { homes, name, .. } = target;
    let row = Reader::default().named_row(homes, name, Locks::None);
    target.prompted = Some(row.recorded_login());
    let shown = row
        .email()
        .map(clean)
        .filter(|email| !email.is_empty())
        .map(|email| format!(" ({email})"))
        .unwrap_or_default();
    eprint!(
        "Sign out of ChatGPT account {name}{shown} and delete everything duolane saved for it? ~/.codex stays in place. Type yes to confirm: "
    );
    std::io::stderr().flush()?;
    let mut answer = String::new();
    std::io::stdin().lock().take(65).read_line(&mut answer)?;
    Ok(answer == "yes\n" || answer == "yes\r\n")
}

pub(super) fn remove_in(
    host: &mut Host,
    find: impl FnOnce() -> Result<PathBuf>,
    target: &Target,
) -> Result<Removed> {
    let Target {
        homes,
        name,
        home,
        path,
        expected,
        prompted,
    } = target;
    let account = host.lock_account(&homes.dir, name)?;
    let file = match store::open_existing_private_readonly(home, FILE_LOCK) {
        Ok(Some(_)) => Some(host.lock_file(home, name)?),
        Ok(None) | Err(_) => None,
    };
    let current = tree::open_owned_child(&homes.dir, name)?.context(ACCOUNT_CHANGED)?;
    let (before, after) = (home.metadata()?, current.metadata()?);
    ensure!(
        before.dev() == after.dev() && before.ino() == after.ino(),
        ACCOUNT_CHANGED
    );
    if let Some(expected) = expected {
        commands::check_confirmed(homes, name, home, expected)?;
    }
    if let Some(prompted) = prompted {
        let row = Reader::default().named_row(homes, name, Locks::None);
        ensure!(row.recorded_login() == *prompted, ACCOUNT_CHANGED);
    }
    walk(home, path)?;
    store::open_existing_private_readonly(&homes.dir, ".selected")
        .map_err(|error| anyhow!(explain_file(error, &homes.selected_path())))?;
    interrupted(host.cancelled)?;

    let mut sign_out_skipped = false;
    if present(home, AUTH)? {
        if let Some(unsafe_path) = unsafe_path(homes, name, home) {
            eprintln!("skipped codex logout because {unsafe_path:?} is unsafe");
            sign_out_skipped = true;
        } else {
            let program = find()?;
            let locks: Vec<&Held> = std::iter::once(&account).chain(&file).collect();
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
                status.context(KEPT)?.is_some_and(|status| status.success()),
                KEPT
            );
        }
    }
    interrupted(host.cancelled)?;

    let selector = host.lock_selector(&homes.dir)?;
    let reset = matches!(homes.saved(), Ok(Some(saved)) if saved == *name);
    if reset {
        store::private_replace(&homes.dir, ".selected", b"default\n")
            .map_err(|error| anyhow!(explain_file(error, &homes.selected_path())))?;
    }
    drop(selector);
    delete_home(&homes.dir, name, home, || {})?;
    Ok(Removed {
        reset,
        sign_out_skipped,
    })
}

fn unsafe_path(homes: &Store, name: &str, home: &File) -> Option<PathBuf> {
    let path = homes.home_path(name);
    if !matches!(homes.open_home(name, false), Ok(Some(_))) {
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
