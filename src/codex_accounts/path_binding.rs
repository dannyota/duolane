use super::failure::SelectionFailure;
use crate::providers::codex::auth::identity::RefreshState;
use crate::providers::codex::auth::token_store::codex_auth_file;
use crate::providers::codex::translate::model_catalog::{Snapshot, single_catalog};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct HomeIdentity;

impl HomeIdentity {
    pub(crate) fn command_identity(&self) -> Option<String> {
        None
    }
}

pub(crate) struct Binding {
    path: PathBuf,
}

pub(crate) async fn bind() -> Result<Arc<Binding>, SelectionFailure> {
    Binding::resolve()
}

impl Binding {
    pub(crate) fn resolve() -> Result<Arc<Self>, SelectionFailure> {
        Ok(Self::unselected())
    }

    pub(crate) fn resolve_unlogged() -> Result<Arc<Self>, String> {
        Ok(Self::unselected())
    }

    pub(crate) fn unselected() -> Arc<Self> {
        Arc::new(Self {
            path: codex_auth_file(),
        })
    }

    pub(crate) fn missing_login(&self) -> Option<String> {
        None
    }

    pub(crate) fn catalog(&self, now: Instant) -> (Option<HomeIdentity>, Snapshot) {
        (None, single_catalog(now))
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn refresh_state(&self) -> Option<Arc<RefreshState>> {
        None
    }
}
