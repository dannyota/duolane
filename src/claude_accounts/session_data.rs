mod backup;
mod files;
mod migrate;
mod ops;
mod validate;

#[cfg(test)]
mod core_tests;
#[cfg(test)]
mod exdev_tests;
#[cfg(test)]
mod migration_tests;
#[cfg(test)]
mod race_tests;
#[cfg(test)]
mod safety_tests;

use std::fs::File;
use std::path::Path;

use anyhow::Result;

use ops::RealOps;

#[allow(dead_code)]
pub(crate) const SHARED_SESSION_DIRS: [&str; 5] =
    ["projects", "file-history", "plans", "tasks", "paste-cache"];

const LEGACY_PROJECTS_DIR: &str = ".duolane-projects";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Limits {
    pub(crate) max_depth: usize,
    pub(crate) max_entries: usize,
    pub(crate) max_file_bytes: u64,
    pub(crate) buffer_bytes: usize,
}

impl Limits {
    pub(crate) const PRODUCTION: Self = Self {
        max_depth: 16,
        max_entries: 50_000,
        max_file_bytes: 256 * 1024 * 1024,
        buffer_bytes: 64 * 1024,
    };
}

#[allow(dead_code)]
pub(crate) fn check(profile_dir: &File, home: &Path) -> Result<()> {
    validate::validate_phase1(profile_dir, home, Limits::PRODUCTION).map(|_| ())
}

#[allow(dead_code)]
pub(crate) fn prepare(profile_dir: &File, home: &Path, warn: &mut dyn FnMut(&str)) -> Result<()> {
    let mut ops = RealOps;
    migrate::run_prepare(profile_dir, home, Limits::PRODUCTION, &mut ops, warn)
}

#[cfg(test)]
fn check_with(profile_dir: &File, home: &Path, limits: Limits) -> Result<()> {
    validate::validate_phase1(profile_dir, home, limits).map(|_| ())
}

#[cfg(test)]
fn prepare_with(
    profile_dir: &File,
    home: &Path,
    limits: Limits,
    ops: &mut dyn ops::Ops,
    warn: &mut dyn FnMut(&str),
) -> Result<()> {
    migrate::run_prepare(profile_dir, home, limits, ops, warn)
}
