mod acp;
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

pub use cli::{Args, run};
pub use hub::{Activity, Hub, PendingPermission};
pub use local::{Service, Workspace};
