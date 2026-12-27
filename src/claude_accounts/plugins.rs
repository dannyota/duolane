use std::path::{Path, PathBuf};
use std::process::Command;

pub(crate) const PLUGINS_VARIABLE: &str = "CLAUDE_CODE_PLUGIN_CACHE_DIR";
#[cfg(unix)]
const PLUGINS: &str = ".claude/plugins";

#[derive(Debug, Default)]
pub(crate) struct LaunchEnvironment {
    pub(crate) extra_no_proxy: Vec<String>,
    pub(crate) plugins_dir: Option<PathBuf>,
}

#[cfg(unix)]
pub(super) fn checked_plugins_dir(home: &Path) -> anyhow::Result<PathBuf> {
    use super::shared_config::paths::{resolve_checked_dir, resolve_checked_home};
    use anyhow::Context;

    let checked = resolve_checked_home(home)?.join(PLUGINS);
    resolve_checked_dir(&checked, false).with_context(|| {
        format!(
            "unsafe plugins folder {}",
            crate::text::filter_terminal_text(&checked.to_string_lossy())
        )
    })?;
    Ok(home.join(PLUGINS))
}

pub(super) fn plugins_overridden() -> bool {
    std::env::var_os(PLUGINS_VARIABLE).is_some_and(|value| !value.is_empty())
}

pub(crate) fn share_plugins(command: &mut Command, plugins: &Path) {
    if !plugins_overridden() {
        command.env(PLUGINS_VARIABLE, plugins);
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn only_a_named_profile_child_gets_the_shared_plugins_folder() {
        let plugins = |config| {
            crate::claude_accounts::claude_command(config)
                .get_envs()
                .find(|(name, _)| *name == PLUGINS_VARIABLE)
                .and_then(|(_, value)| value.map(PathBuf::from))
        };
        let shared = crate::paths::home_dir().unwrap().join(".claude/plugins");
        assert_eq!(plugins(Some(Path::new("profile"))), Some(shared));
        assert_eq!(plugins(None), None);
    }
}
