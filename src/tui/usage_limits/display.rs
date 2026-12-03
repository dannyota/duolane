use std::path::Path;

const FILE: &str = "monitor-usage-display";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::tui) enum UsageDisplay {
    #[default]
    Used,
    Left,
}

impl UsageDisplay {
    pub(in crate::tui) fn load() -> Self {
        Self::load_from(&crate::paths::state_dir())
    }

    #[cfg(unix)]
    pub(in crate::tui) fn load_from(state_dir: &Path) -> Self {
        crate::claude_accounts::store::checked_dir(state_dir, false)
            .ok()
            .flatten()
            .and_then(|dir| crate::claude_accounts::store::private_read(&dir, FILE, 16).ok())
            .flatten()
            .filter(|bytes| bytes.trim_ascii() == b"left")
            .map_or(Self::Used, |_| Self::Left)
    }

    #[cfg(not(unix))]
    pub(in crate::tui) fn load_from(_: &Path) -> Self {
        Self::Used
    }

    #[cfg(not(test))]
    pub(in crate::tui) fn save(self) -> bool {
        self.save_to(&crate::paths::state_dir())
    }

    #[cfg(unix)]
    pub(in crate::tui) fn save_to(self, state_dir: &Path) -> bool {
        crate::claude_accounts::store::checked_dir(state_dir, true)
            .ok()
            .flatten()
            .is_some_and(|dir| {
                crate::claude_accounts::store::private_replace(
                    &dir,
                    FILE,
                    match self {
                        Self::Left => b"left\n",
                        Self::Used => b"used\n",
                    },
                )
                .is_ok()
            })
    }

    #[cfg(not(unix))]
    pub(in crate::tui) fn save_to(self, _: &Path) -> bool {
        false
    }

    pub(in crate::tui) fn toggle(self) -> Self {
        match self {
            Self::Used => Self::Left,
            Self::Left => Self::Used,
        }
    }

    pub(in crate::tui) fn is_left(self) -> bool {
        self == Self::Left
    }

    pub(in crate::tui) fn shown(self, used: u64) -> u64 {
        match self {
            Self::Left => 100u64.saturating_sub(used.min(100)),
            Self::Used => used.min(100),
        }
    }

    pub(in crate::tui) fn shown_f64(self, used: f64) -> f64 {
        match self {
            Self::Left => 100.0 - used,
            Self::Used => used,
        }
    }

    pub(in crate::tui) fn word(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Used => "used",
        }
    }

    pub(in crate::tui) fn header_suffix(self) -> &'static str {
        match self {
            Self::Left => " LEFT",
            Self::Used => "",
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};

    #[test]
    fn the_choice_flips_the_shown_percent_and_survives_a_reload() {
        let dir = tempfile::tempdir().unwrap();
        let mode = UsageDisplay::load_from(dir.path());
        assert_eq!(mode, UsageDisplay::Used);
        assert_eq!((mode.shown(30), mode.header_suffix()), (30, ""));
        let left = mode.toggle();
        assert!(left.save_to(dir.path()));
        assert_eq!((left.shown(30), left.header_suffix()), (70, " LEFT"));
        assert_eq!(UsageDisplay::load_from(dir.path()), UsageDisplay::Left);
        let used = left.toggle();
        assert!(used.save_to(dir.path()));
        assert_eq!(UsageDisplay::load_from(dir.path()), UsageDisplay::Used);
    }

    #[test]
    fn unsafe_or_invalid_state_files_fall_back_to_default() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE);
        std::fs::write(&path, b"left\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(UsageDisplay::load_from(dir.path()), UsageDisplay::Left);

        std::fs::write(&path, b"garbage\xff\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(UsageDisplay::load_from(dir.path()), UsageDisplay::Used);

        std::fs::write(&path, b"left             \n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(UsageDisplay::load_from(dir.path()), UsageDisplay::Used);

        std::fs::write(&path, b"left\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(UsageDisplay::load_from(dir.path()), UsageDisplay::Used);
        assert!(!UsageDisplay::Left.save_to(dir.path()));

        std::fs::remove_file(&path).unwrap();
        let target = dir.path().join("target");
        std::fs::write(&target, b"keep\n").unwrap();
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o600)).unwrap();
        symlink(&target, &path).unwrap();
        assert_eq!(UsageDisplay::load_from(dir.path()), UsageDisplay::Used);
        assert!(!UsageDisplay::Left.save_to(dir.path()));
        assert_eq!(std::fs::read(&target).unwrap(), b"keep\n");

        std::fs::write(&target, b"left\n").unwrap();
        assert_eq!(UsageDisplay::load_from(dir.path()), UsageDisplay::Used);
    }
}
