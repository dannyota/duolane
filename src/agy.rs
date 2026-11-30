mod acp;
mod bridge;
mod children;
mod cli;
mod hub;
mod local;
mod mcp;
mod permissions;
mod registry;
mod session;
mod task;
mod turn;
mod wire;

pub use bridge::{Bridge, ProjectActivity};
pub use cli::{Args, run};
pub use hub::{Activity, PendingPermission};
pub use local::{Service, Workspace};
