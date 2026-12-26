use std::path::PathBuf;

#[cfg(any(target_os = "macos", target_os = "linux"))]
mod binding;
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
#[path = "path_binding.rs"]
mod binding;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod catalog_file;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod codex_cli;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod commands;
mod failure;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod login;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod login_file;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod remove;
mod request_catalog;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod roster;
#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
mod roster_tests;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod store;
#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
pub(crate) mod test_support;
#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
mod tests;

pub(crate) mod view;

pub use crate::account_store::recorded_login::Confirmed;

pub const SIGN_OUT_SKIPPED: i32 = 3;

pub(crate) use binding::{Binding, HomeIdentity};
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) use commands::select_expected;
pub(crate) use failure::{LOGIN_UNAVAILABLE, LoginBusy, SelectionFailure};
pub(crate) use request_catalog::{
    CatalogUse, bind, catalog, inherit, load, load_for, request_failure, scoped, without_catalog,
};
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) use roster::{Reader, saved_login};
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub(crate) fn select_expected(_: &str, expected: view::Expected<'_>) -> Result<String, String> {
    let _ = (expected.selection, expected.binding);
    Err("ChatGPT accounts are unavailable on this platform".into())
}
#[cfg(all(unix, not(any(target_os = "macos", target_os = "linux"))))]
pub(crate) fn saved_login(_: &str) -> Option<view::SavedLogin> {
    None
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub use commands::{list, select};
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub use login::login;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub use remove::remove;

pub fn selection_failure() -> Option<String> {
    use crate::config::codex_auth::{AuthSource, load_order};
    let order = load_order(
        &crate::paths::config_dir(),
        std::env::var_os("DUOLANE_CODEX_AUTH_ORDER").as_deref(),
    );
    if order.is_ok_and(|order| !order.sources().contains(&AuthSource::ChatGpt)) {
        return None;
    }
    match selected().login {
        Login::Failed(failure) => Some(crate::text::terminal_text(&failure).to_string()),
        _ => None,
    }
}

pub fn valid_account(name: &str) -> bool {
    name == "default" || crate::account_store::valid_name(name)
}

pub(crate) enum Login {
    Path(Option<PathBuf>),
    #[cfg_attr(not(any(target_os = "macos", target_os = "linux")), allow(dead_code))]
    Named {
        name: String,
        path: PathBuf,
        auth: Option<StoredAuth>,
    },
    #[cfg_attr(not(any(target_os = "macos", target_os = "linux")), allow(dead_code))]
    Failed(String),
}

pub(crate) struct Selected {
    pub(crate) header: Option<String>,
    pub(crate) login: Login,
}

use crate::providers::codex::auth::token_store::StoredAuth;

fn set(name: &str) -> Option<std::ffi::OsString> {
    std::env::var_os(name).filter(|value| !value.is_empty())
}

fn override_login() -> Option<(&'static str, PathBuf)> {
    if let Some(file) = set("DUOLANE_CODEX_AUTH_FILE") {
        return Some(("DUOLANE_CODEX_AUTH_FILE", file.into()));
    }
    set("CODEX_HOME").map(|home| ("CODEX_HOME", PathBuf::from(home).join("auth.json")))
}

fn default_login() -> Option<PathBuf> {
    set("HOME").map(|home| PathBuf::from(home).join(".codex").join("auth.json"))
}

pub(crate) fn unselected_login() -> Option<PathBuf> {
    override_login()
        .map(|(_, path)| path)
        .or_else(default_login)
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) fn login_path() -> PathBuf {
    unselected_login().unwrap_or_else(|| PathBuf::from("~/.codex/auth.json"))
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub(crate) fn login_path() -> PathBuf {
    crate::providers::codex::auth::token_store::codex_auth_file()
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) fn selected() -> Selected {
    let overridden = override_login();
    let saved = store::Store::open().and_then(|store| match store {
        Some(store) => store.saved().map(|name| (Some(store), name)),
        None => Ok((None, None)),
    });
    let named = match &saved {
        Ok((Some(_), Some(name))) if name != "default" => Some(name.clone()),
        _ => None,
    };
    let header = named.as_ref().map(|name| match &overridden {
        Some((variable, _)) => format!("ChatGPT account: {name} (ignored: {variable} is set)"),
        None => format!("ChatGPT account: {name}"),
    });
    let login = if let Some((_, path)) = overridden {
        Login::Path(Some(path))
    } else {
        match saved {
            Err(failure) => Login::Failed(failure),
            Ok((Some(store), Some(name))) if name != "default" => match store.registered(&name) {
                Ok(home) => Login::Named {
                    name,
                    path: home.auth_path,
                    auth: home.login.map(|login| login.stored),
                },
                Err(failure) => Login::Failed(failure),
            },
            Ok(_) => Login::Path(default_login()),
        }
    };
    Selected { header, login }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) fn named_selection() -> Option<String> {
    if override_login().is_some() {
        return None;
    }
    let name = store::Store::open().ok()??.saved().ok()??;
    (name != "default").then_some(name)
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub(crate) fn named_selection() -> Option<String> {
    None
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub fn warn_selection() {
    if let Login::Failed(failure) = selected().login {
        eprintln!("warning: {}", crate::text::terminal_text(&failure));
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub(crate) fn selected() -> Selected {
    Selected {
        header: None,
        login: Login::Path(Some(login_path())),
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub fn warn_selection() {}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub fn list() -> anyhow::Result<()> {
    anyhow::bail!("ChatGPT accounts are unavailable on this platform")
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub fn select(_: &str) -> anyhow::Result<()> {
    anyhow::bail!("ChatGPT accounts are unavailable on this platform")
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub fn login(_: &str, _: Option<&Confirmed>, _: bool) -> anyhow::Result<()> {
    anyhow::bail!("ChatGPT accounts are unavailable on this platform")
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub fn remove(_: &str, _: bool, _: Option<Confirmed>) -> anyhow::Result<bool> {
    anyhow::bail!("ChatGPT accounts are unavailable on this platform")
}
