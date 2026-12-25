use super::codex_cli::{self, Codex};
use super::commands::{self, Host, WAITS, interrupted};
use super::store::{AUTH, READY, Store, unlink};
use crate::account_store::process::run_bounded;
use crate::account_store::signals::Signals;
use crate::account_store::{clean, identity::identity, store};
use crate::paths;
use anyhow::{Context, Result, anyhow, bail, ensure};
use std::os::unix::fs::MetadataExt;
use std::path::Path;

const FAILED: &str = "Codex login failed";
const CATALOG: &str = "models_cache.json";
const CATALOG_LIMIT: u64 = 8 * 1024 * 1024;
const STALE: [&str; 4] = [CATALOG, AUTH, "auth.json.lock", "auth.lock"];

pub fn login(name: &str, expected: Option<&str>, absent: bool) -> Result<()> {
    commands::require_terminal("login")?;
    ensure!(
        name != "default",
        "the default login belongs to Codex CLI; run codex login"
    );
    commands::warn_override();
    let codex = codex_cli::find()?;
    let signals = Signals::install()?;
    let mut host = Host {
        config: &paths::config_dir(),
        limit: codex_cli::RUN_LIMIT,
        cancelled: signals.cancel_flag(),
        on_wait: &mut commands::waiting_notice(),
        waits: WAITS,
    };
    login_in(&mut host, &codex, name, expected, absent)
}

pub(super) fn login_in(
    host: &mut Host,
    codex: &Path,
    name: &str,
    expected: Option<&str>,
    absent: bool,
) -> Result<()> {
    let homes = Store::create_in(host.config).map_err(|failure| anyhow!(failure))?;
    let account = host.lock_account(&homes.dir, name)?;
    let path = homes.home_path(name);
    let existing = homes
        .open_home(name, false)
        .map_err(|failure| anyhow!(failure))?;
    let changed = "account changed or identity unknown; reload and retry";
    if let Some(expected) = expected {
        let current = existing.as_ref().map(identity).transpose()?.flatten();
        ensure!(current.as_deref() == Some(expected), changed);
    }
    if absent && let Some(home) = &existing {
        ensure!(!super::store::present(home, READY)?, changed);
    }
    interrupted(host.cancelled)?;
    let home = match existing {
        Some(home) => home,
        None => homes
            .open_home(name, true)
            .map_err(|failure| anyhow!(failure))?
            .context("cannot create the account home")?,
    };
    let file = host.lock_file(&home, name)?;
    let locks = [&account, &file];
    let codex = Codex {
        program: codex,
        home: &home,
        path: &path,
        locks: &locks,
    };
    codex.check_entries()?;
    interrupted(host.cancelled)?;

    unlink(&home, READY)?;
    if matches!(homes.saved(), Ok(Some(saved)) if saved == name) {
        eprintln!("warning: {name} is selected, so Codex requests fail until the sign-in finishes");
    }
    if super::store::present(&home, AUTH)? {
        let mut logout = codex.quiet(&["logout"])?;
        let _ = run_bounded(&mut logout, host.limit, host.cancelled);
        interrupted(host.cancelled)?;
    }
    for stale in STALE {
        unlink(&home, stale)?;
    }

    let login = codex.command(&["login"])?;
    let status = codex.run_in_terminal(login, host.cancelled);
    interrupted(host.cancelled)?;
    if !status
        .context(FAILED)?
        .is_some_and(|status| status.success())
    {
        bail!(FAILED);
    }
    let saved = saved_login(&homes, name, &home).map_err(|_| {
        anyhow!("Codex CLI did not save a private ChatGPT login in {path:?}; the account was not registered")
    })?;
    let mut models = codex.quiet(&["debug", "models"])?;
    let _ = run_bounded(&mut models, host.limit, host.cancelled);
    interrupted(host.cancelled)?;
    store::private_replace(&home, READY, b"ready\n")?;
    drop(file);
    drop(account);

    match saved.email.as_deref().map(clean) {
        Some(email) if !email.is_empty() => println!("Signed in to {name} as {email}."),
        _ => println!("Signed in to {name}."),
    }
    if let Some(twin) = commands::twin(&homes, name, &saved) {
        eprintln!(
            "warning: {name} is the same ChatGPT account as {twin}. To add another account, open the sign-in link in a private browser window, then run duolane codex accounts login {name} again."
        );
    } else if !matches!(homes.saved(), Ok(Some(saved)) if saved == name) {
        println!("Run `duolane codex accounts use {name}` to select it.");
    }
    if !matches!(
        store::settings_read(&home, CATALOG, CATALOG_LIMIT),
        Ok(Some(_))
    ) {
        println!("{name} uses the built-in models until Codex CLI writes a model list.");
    }
    Ok(())
}

fn saved_login(homes: &Store, name: &str, home: &std::fs::File) -> Result<super::store::Auth> {
    let current = homes
        .open_home(name, false)
        .map_err(|failure| anyhow!(failure))?
        .context("the account home is missing")?;
    let (before, after) = (home.metadata()?, current.metadata()?);
    ensure!(
        before.dev() == after.dev() && before.ino() == after.ino(),
        "the account home changed during login"
    );
    let login = super::store::read_login(home)?.context("no access token")?;
    ensure!(!login.stored.refresh.is_empty(), "no refresh token");
    Ok(login)
}
