use std::future::Future;
use std::sync::Arc;

use super::auth::manager::{AuthFailure, ObservedCredential, classify_auth_failure};
use super::auth::token_store::StoredAuth;
use super::client::{CODEX_ACCOUNT_CHANGED_DETAIL, CodexError, CodexErrorOrigin, CodexHttpClient};
use super::recovery::RecoveryBudget;
use super::sources::{CredentialId, FailureKind};
use super::translate::reasoning_signature::ReasoningAccount;
use crate::codex_accounts::{self, Binding, LOGIN_UNAVAILABLE, LoginBusy, SelectionFailure};

pub(super) async fn retry_auth<T, F, Fut>(
    budget: &RecoveryBudget,
    mut operation: F,
) -> anyhow::Result<T>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = anyhow::Result<T>>,
{
    let mut retries = 0;
    loop {
        let error = match operation().await {
            Ok(value) => return Ok(value),
            Err(error) => error,
        };
        let kind = classify_auth_failure(&error);
        if kind == AuthFailure::Busy || (kind == AuthFailure::Transient && budget.is_tracked()) {
            let delay = crate::retry::compute_backoff_delay(retries, None);
            if budget.wait_retry(delay.wait_ms, false).await {
                retries += 1;
                continue;
            }
        }
        return Err(match kind {
            AuthFailure::Busy => {
                stamp_final(budget);
                let cause = error.downcast_ref().map(|busy: &LoginBusy| &*busy.cause);
                SelectionFailure::new(cause.unwrap_or_default()).into()
            }
            AuthFailure::Selection => {
                stamp_final(budget);
                error
            }
            AuthFailure::Transient => {
                budget.stamp(FailureKind::TransientExhausted, budget.send(), None);
                error
            }
            AuthFailure::Rejected(id) => {
                budget.stamp(
                    FailureKind::RejectedCredential,
                    super::api::SendEvidence::NotSent,
                    Some(id),
                );
                error
            }
            AuthFailure::Other => error,
        });
    }
}

fn stamp_final(budget: &RecoveryBudget) {
    budget.stamp(FailureKind::Final, budget.send(), None);
    budget.mark_final_only();
}

fn bind_account(account: &ReasoningAccount, auth: StoredAuth) -> Result<StoredAuth, CodexError> {
    if *account == ReasoningAccount::new(auth.account_id.as_deref()) {
        return Ok(auth);
    }
    Err(CodexError {
        detail: Some(CODEX_ACCOUNT_CHANGED_DETAIL.to_string()),
        origin: CodexErrorOrigin::Auth,
        ..CodexError::new(
            409,
            "The Codex login changed during this request; retry it".to_string(),
        )
    })
}

impl CodexHttpClient {
    pub(crate) async fn bind(self: &Arc<Self>) -> Result<Arc<Self>, SelectionFailure> {
        if self.auth_manager.is_bound() {
            return Ok(self.clone());
        }
        Ok(self.bound(codex_accounts::bind().await?))
    }

    pub(crate) async fn bind_unselected(self: &Arc<Self>) -> Result<Arc<Self>, SelectionFailure> {
        if self.auth_manager.is_bound() {
            return Ok(self.clone());
        }
        let binding = tokio::task::spawn_blocking(Binding::unselected)
            .await
            .map_err(|error| SelectionFailure::new(&error.to_string()))?;
        Ok(self.bound(binding))
    }

    pub(crate) async fn observed_credential(
        &self,
        budget: &RecoveryBudget,
    ) -> anyhow::Result<Option<ObservedCredential>> {
        retry_auth(budget, || self.auth_manager.current_credential_snapshot()).await
    }

    pub(super) async fn current_auth(
        &self,
        budget: &RecoveryBudget,
    ) -> Result<StoredAuth, CodexError> {
        let read = || self.auth_manager.get_auth();
        self.login(None, budget, "Auth error", read).await
    }

    pub(super) async fn renewed_auth(
        &self,
        rejected: &StoredAuth,
        budget: &RecoveryBudget,
    ) -> Result<StoredAuth, CodexError> {
        let renew = || self.auth_manager.force_refresh(&rejected.access);
        self.login(None, budget, "Unauthorized", renew).await
    }

    pub(super) async fn auth_for(
        &self,
        account: &ReasoningAccount,
        budget: &RecoveryBudget,
    ) -> Result<StoredAuth, CodexError> {
        let read = || self.auth_manager.get_auth();
        self.login(Some(account), budget, "Auth error", read).await
    }

    pub(super) async fn refreshed_auth(
        &self,
        current: &StoredAuth,
        budget: &RecoveryBudget,
    ) -> Result<StoredAuth, CodexError> {
        let account = ReasoningAccount::new(current.account_id.as_deref());
        let renew = || self.auth_manager.force_refresh(&current.access);
        self.login(Some(&account), budget, "Unauthorized", renew)
            .await
    }

    async fn login<F, Fut>(
        &self,
        account: Option<&ReasoningAccount>,
        budget: &RecoveryBudget,
        message: &str,
        operation: F,
    ) -> Result<StoredAuth, CodexError>
    where
        F: FnMut() -> Fut,
        Fut: Future<Output = anyhow::Result<StoredAuth>>,
    {
        let auth = retry_auth(budget, operation)
            .await
            .map_err(|error| self.login_error(message, &error))?;
        let auth = match account {
            Some(account) => bind_account(account, auth)?,
            None => auth,
        };
        budget.set_credential(CredentialId::for_chatgpt_auth(&auth));
        Ok(auth)
    }

    fn login_error(&self, message: &str, error: &anyhow::Error) -> CodexError {
        if let Some(failure) = error.downcast_ref::<SelectionFailure>() {
            return CodexError::selection(failure);
        }
        let named = self.auth_manager.store.missing_login().is_some();
        CodexError {
            detail: Some(error.to_string()),
            origin: CodexErrorOrigin::Auth,
            ..CodexError::new(
                401,
                if named { LOGIN_UNAVAILABLE } else { message }.to_string(),
            )
        }
    }
}

#[cfg(test)]
mod auth_retry_tests {
    use super::super::client::CodexError;
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[tokio::test(start_paused = true)]
    async fn tracked_transient_auth_retries_and_exhausts() {
        let budget = super::super::recovery::RecoveryBudget::with_gate(
            super::super::sources::ReplayGate::new(false),
        );
        budget.begin_http_attempt();
        let calls = AtomicUsize::new(0);
        let result: anyhow::Result<()> = retry_auth(&budget, || async {
            calls.fetch_add(1, Ordering::SeqCst);
            Err(super::super::auth::manager::test_transient_error())
        })
        .await;
        assert!(result.is_err());
        assert_eq!(calls.load(Ordering::SeqCst), 4);
        let failure = budget.failure(CodexError::recovery_exhausted());
        assert_eq!(
            failure.kind,
            super::super::sources::FailureKind::TransientExhausted
        );
        assert_eq!(failure.send, super::super::api::SendEvidence::NotSent);
        assert!(failure.credential.is_none());

        let budget = super::super::recovery::RecoveryBudget::with_gate(
            super::super::sources::ReplayGate::new(true),
        );
        budget.set_send(super::super::api::SendEvidence::OutcomeUnknown);
        let result: anyhow::Result<()> = retry_auth(&budget, || async {
            Err(super::super::auth::manager::test_transient_error())
        })
        .await;
        assert!(result.is_err());
        let failure = budget.failure(CodexError::recovery_exhausted());
        assert_eq!(
            failure.kind,
            super::super::sources::FailureKind::TransientExhausted
        );
        assert_eq!(
            failure.send,
            super::super::api::SendEvidence::OutcomeUnknown
        );
        assert!(failure.credential.is_none());

        let untracked = super::super::recovery::RecoveryBudget::default();
        let calls = AtomicUsize::new(0);
        let result: anyhow::Result<()> = retry_auth(&untracked, || async {
            calls.fetch_add(1, Ordering::SeqCst);
            Err(super::super::auth::manager::test_transient_error())
        })
        .await;
        assert!(result.is_err());
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        let budget = super::super::recovery::RecoveryBudget::with_gate(
            super::super::sources::ReplayGate::new(false),
        );
        let calls = AtomicUsize::new(0);
        let result = retry_auth(&budget, || async {
            if calls.fetch_add(1, Ordering::SeqCst) == 0 {
                Err(super::super::auth::manager::test_transient_error())
            } else {
                Ok(())
            }
        })
        .await;
        assert!(result.is_ok());
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }
}

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
mod selected_account_tests {
    use super::super::auth::manager::CodexAuthManager;
    use super::super::auth::token_store::unbound_store;
    use super::super::sources::ReplayGate;
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn write(path: &Path, bytes: &[u8]) {
        std::fs::write(path, bytes).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }

    const LOGIN: &[u8] = br#"{"tokens":{"access_token":"toy","refresh_token":"toy"}}"#;

    fn broken_login(
        config: &Path,
    ) -> (
        CodexAuthManager<super::super::auth::token_store::CodexCliAuthStore>,
        PathBuf,
        std::fs::File,
    ) {
        let store = config.join("codex-accounts");
        let home = store.join("work");
        std::fs::create_dir_all(&home).unwrap();
        for dir in [config, &store, &home] {
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        write(&store.join(".selected"), b"work\n");
        write(&home.join(".duolane-ready"), b"ready\n");
        write(&home.join("auth.json.duolane.lock"), b"");
        write(&home.join("auth.json"), LOGIN);
        unsafe {
            for name in ["CODEX_HOME", "DUOLANE_CODEX_AUTH_FILE"] {
                std::env::remove_var(name);
            }
            std::env::set_var("DUOLANE_CONFIG_DIR", config);
        }
        let manager = CodexAuthManager::new(unbound_store()).bound(Binding::resolve().unwrap());
        write(&home.join("auth.json"), b"{");
        write(&store.join(".account-work.lock"), b"");
        let command = std::fs::File::open(store.join(".account-work.lock")).unwrap();
        command.try_lock().unwrap();
        (manager, home.join("auth.json"), command)
    }

    #[tokio::test(start_paused = true)]
    async fn a_login_a_command_holds_is_retried_within_the_budget() {
        let root = tempfile::tempdir().unwrap();
        let (manager, auth, command) = broken_login(root.path());
        let command = std::sync::Mutex::new(Some(command));
        let calls = AtomicUsize::new(0);
        let read = retry_auth(&RecoveryBudget::default(), || {
            if calls.fetch_add(1, Ordering::SeqCst) == 1 {
                write(&auth, LOGIN);
                drop(command.lock().unwrap().take());
            }
            manager.get_auth()
        })
        .await;
        assert!(read.is_ok_and(|auth| auth.access == "toy"));
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn a_login_a_command_keeps_is_a_final_selection_failure() {
        let root = tempfile::tempdir().unwrap();
        let (manager, _, _command) = broken_login(root.path());
        let tracked = RecoveryBudget::with_gate(ReplayGate::new(false));
        for budget in [RecoveryBudget::default(), tracked.clone()] {
            let calls = AtomicUsize::new(0);
            let read = retry_auth(&budget, || {
                calls.fetch_add(1, Ordering::SeqCst);
                manager.get_auth()
            })
            .await;
            assert!(read.is_err_and(|error| error.is::<SelectionFailure>()));
            assert_eq!(calls.load(Ordering::SeqCst), 4);
        }
        let failure = tracked.failure(CodexError::recovery_exhausted());
        assert!(failure.kind == FailureKind::Final);
    }
}
