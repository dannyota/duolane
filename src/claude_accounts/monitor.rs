use super::{identity, profile_state, unix, valid_name};
use crate::account_store::{identity::identity as dir_identity, store};
use anyhow::Result;
use std::path::PathBuf;

pub(crate) struct MonitorRoster {
    pub names: Vec<String>,
    pub identities: std::collections::BTreeMap<String, String>,
    pub selected: String,
    pub overridden: bool,
}

pub(super) fn ready_profile(name: &str) -> Result<Option<PathBuf>> {
    let Some((path, profile_dir)) = unix::profile_dir(name, false)? else {
        return Ok(None);
    };
    Ok(store::private_read(&profile_dir, ".duolane-ready", 64)?.map(|_| path))
}

pub(crate) fn monitor_roster() -> Result<MonitorRoster> {
    let mut names = vec!["default".to_owned()];
    names.extend(
        unix::registered_with_warnings(false)?
            .into_iter()
            .map(|(name, _)| name),
    );
    let identities = names
        .iter()
        .filter_map(|name| {
            if name == "default" {
                return identity::default_identity().map(|id| (name.clone(), id));
            }
            unix::profile_dir(name, false)
                .ok()
                .flatten()
                .and_then(|(_, dir)| dir_identity(&dir).ok().flatten())
                .map(|id| (name.clone(), id))
        })
        .collect();
    Ok(MonitorRoster {
        names,
        identities,
        selected: unix::current_selection()?,
        overridden: std::env::var_os("CLAUDE_CONFIG_DIR").is_some_and(|v| !v.is_empty()),
    })
}

pub(crate) fn monitor_details(
    cancelled: &std::sync::atomic::AtomicBool,
) -> Option<profile_state::Roster> {
    let profiles = unix::registered_with_warnings(false).ok()?;
    profile_state::Roster::check(&profiles, cancelled)
}

pub(crate) fn monitor_profile_details(
    name: &str,
    cancelled: &std::sync::atomic::AtomicBool,
) -> Option<profile_state::Roster> {
    if name == "default" {
        return profile_state::Roster::check_profile("default", None, cancelled);
    }
    let path = valid_name(name)
        .then(|| ready_profile(name).ok().flatten())
        .flatten()?;
    profile_state::Roster::check_profile(name, Some(&path), cancelled)
}
