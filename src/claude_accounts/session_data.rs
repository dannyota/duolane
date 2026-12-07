mod backup;
mod files;
#[cfg(test)]
mod hook_ops;
mod lock;
mod migrate;
mod ops;
mod overlap;
mod temps;
mod validate;

#[cfg(test)]
mod core_tests;
#[cfg(test)]
mod exdev_tests;
#[cfg(test)]
mod lock_tests;
#[cfg(test)]
mod migration_tests;
#[cfg(test)]
mod overlap_tests;
#[cfg(test)]
mod race_tests;
#[cfg(test)]
mod safety_tests;
#[cfg(test)]
mod temps_tests;

use std::fs::File;
use std::path::Path;
use std::time::Duration;

use anyhow::Result;

use ops::RealOps;

pub(crate) use ops::open_dir_nofollow;

pub(crate) const SHARED_SESSION_DIRS: [&str; 5] =
    ["projects", "file-history", "plans", "tasks", "paste-cache"];

const LEGACY_PROJECTS_DIR: &str = ".duolane-projects";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Limits {
    pub(crate) max_depth: usize,
    pub(crate) max_entries: usize,
    pub(crate) max_file_bytes: u64,
    pub(crate) buffer_bytes: usize,
    pub(crate) lock_wait: Duration,
}

impl Limits {
    pub(crate) const PRODUCTION: Self = Self {
        max_depth: 16,
        max_entries: 50_000,
        max_file_bytes: 256 * 1024 * 1024,
        buffer_bytes: 64 * 1024,
        lock_wait: Duration::from_secs(30),
    };
}

pub(crate) fn check(profile_dir: &File, profile_path: &Path, home: &Path) -> Result<()> {
    validate::validate_phase1(profile_dir, profile_path, home, Limits::PRODUCTION).map(|_| ())
}

pub(crate) fn prepare(
    profile_dir: &File,
    profile_path: &Path,
    home: &Path,
    warn: &mut dyn FnMut(&str),
) -> Result<()> {
    let mut ops = RealOps;
    migrate::run_prepare(
        profile_dir,
        profile_path,
        home,
        Limits::PRODUCTION,
        &mut ops,
        warn,
    )
}

#[cfg(test)]
fn check_with(profile_dir: &File, profile_path: &Path, home: &Path, limits: Limits) -> Result<()> {
    validate::validate_phase1(profile_dir, profile_path, home, limits).map(|_| ())
}

#[cfg(test)]
fn prepare_with(
    profile_dir: &File,
    profile_path: &Path,
    home: &Path,
    limits: Limits,
    ops: &mut dyn ops::Ops,
    warn: &mut dyn FnMut(&str),
) -> Result<()> {
    migrate::run_prepare(profile_dir, profile_path, home, limits, ops, warn)
}
