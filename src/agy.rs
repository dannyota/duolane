mod acp;
mod bridge;
mod children;
mod cli;
#[cfg(test)]
mod group_kill_tests;
mod hub;
mod limits;
pub(crate) mod live_usage;
mod local;
mod mcp;
mod notify;
pub(crate) mod permissions;
mod printable;
pub(crate) mod quota;
mod registry;
mod review_launch;
mod review_outcome;
mod review_preflight;
mod review_profile;
mod review_roots;
mod review_tracker;
mod screen;
mod session;
mod task;
mod turn;
mod wait;
mod wire;

pub(crate) use acp::apply_child_env;
pub use bridge::{Bridge, CancelOutcome, ProjectActivity};
pub(crate) fn find_program() -> Option<std::path::PathBuf> {
    let path = std::env::var_os("PATH")?;
    local::find_program(&path)
}
pub(crate) use children::ProcessPermit;
pub use cli::{Args, run};
pub use hub::{Activity, PendingPermission};
pub use local::{Service, Workspace};
pub use screen::{Screen, ScreenEvent, ScreenEvents, ScreenProject, ScreenTask};
