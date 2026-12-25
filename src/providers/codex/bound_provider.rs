use std::sync::Arc;

use super::CodexProvider;
use super::auth::manager::ObservedCredential;
use super::auth::token_store::CodexCliAuthStore;
use super::recovery::RecoveryBudget;
use crate::auth::AuthStorage;
use crate::codex_accounts::{Binding, SelectionFailure};

impl CodexProvider {
    pub(super) async fn bind(&self) -> Result<Self, SelectionFailure> {
        Ok(Self {
            client: self.client.bind().await?,
            first_source: self.first_source,
        })
    }

    pub(super) fn missing_login(&self) -> Option<String> {
        self.client.auth_manager().store.missing_login()
    }

    pub(super) fn login_command(&self) -> String {
        self.client.auth_manager().store.login_command()
    }

    pub(super) async fn observed_credential(
        &self,
        budget: &RecoveryBudget,
    ) -> anyhow::Result<Option<ObservedCredential>> {
        self.client.observed_credential(budget).await
    }

    pub async fn current_credential_snapshot(&self) -> anyhow::Result<Option<ObservedCredential>> {
        self.bind()
            .await?
            .observed_credential(&RecoveryBudget::default())
            .await
    }

    pub(crate) async fn bound_credential(
        &self,
        binding: Arc<Binding>,
    ) -> anyhow::Result<Option<ObservedCredential>> {
        self.client
            .bound(binding)
            .observed_credential(&RecoveryBudget::default())
            .await
    }
}

pub(super) fn missing_login_hint() -> Option<&'static str> {
    let Ok(binding) = Binding::resolve() else {
        return Some("run `duolane codex accounts list`");
    };
    let store = CodexCliAuthStore::bound(binding);
    if store.load().is_ok_and(|auth| auth.is_some()) {
        return None;
    }
    Some(match store.missing_login() {
        Some(_) => "run `duolane codex accounts list`",
        None => "run `codex login`",
    })
}
