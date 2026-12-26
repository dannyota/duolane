#[cfg(test)]
#[path = "../tests/support/hermetic.rs"]
mod hermetic;

pub(crate) mod account_store;
pub mod agents;
#[cfg(unix)]
pub mod agy;
pub mod anthropic;
pub mod auth;
pub mod claude_accounts;
pub mod codex_accounts;
pub mod config;
pub mod inbound_auth;
pub mod intercept;
pub mod logging;
pub mod monitor;
pub mod openai_compat;
pub mod paths;
#[cfg(unix)]
pub(crate) mod process_group;
pub mod project;
pub mod provider;
pub mod providers;
pub mod registry;
pub mod request_identity;
pub mod retry;
pub mod server;
pub mod session;
#[cfg(test)]
#[path = "../tests/support/watchdog.rs"]
pub(crate) mod test_watchdog;
pub mod text;
pub mod tls;
pub mod traffic;
pub mod tui;
pub mod upstream_url;

pub use crate::anthropic::error::{ErrorDetail, ErrorEnvelope, json_error};
pub use crate::anthropic::schema::MessagesRequest;
#[cfg(unix)]
pub use crate::process_group::keep_exited_children;
pub use crate::provider::{AuthCommand, CliHandlers, Provider, RequestContext};
pub use crate::registry::Registry;
