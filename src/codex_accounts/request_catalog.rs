use super::binding::{self, HomeIdentity};
use super::{Binding, Login, SelectionFailure, selected};
use crate::providers::codex::translate::model_allowlist::forget_chatgpt_pin_fallbacks;
use crate::providers::codex::translate::model_catalog::Snapshot;
use std::future::Future;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Instant;

tokio::task_local! {
    static REQUEST: Arc<Request>;
}

static LAST_HOME: Mutex<Option<HomeIdentity>> = Mutex::new(None);

pub(crate) struct Request {
    uses_selection: bool,
    taken: OnceLock<Taken>,
}

#[derive(Clone)]
struct Taken {
    binding: Result<Arc<Binding>, SelectionFailure>,
    models: Snapshot,
}

fn take(uses_selection: bool) -> Taken {
    let binding = if uses_selection {
        Binding::resolve()
    } else {
        Ok(Binding::unselected())
    };
    let (home, models) = binding
        .as_ref()
        .map(|binding| binding.catalog(Instant::now()))
        .unwrap_or_default();
    if uses_selection && let Some(home) = home {
        let mut last = LAST_HOME.lock().unwrap_or_else(PoisonError::into_inner);
        if last.replace(home.clone()).is_some_and(|last| last != home) {
            forget_chatgpt_pin_fallbacks();
        }
    }
    Taken { binding, models }
}

pub(crate) fn scoped<F: Future>(
    uses_selection: bool,
    future: F,
) -> impl Future<Output = F::Output> {
    REQUEST.scope(
        Arc::new(Request {
            uses_selection,
            taken: OnceLock::new(),
        }),
        future,
    )
}

fn current() -> Option<Arc<Request>> {
    REQUEST.try_with(Arc::clone).ok()
}

pub(crate) async fn prime() {
    let Some(request) = current() else {
        return;
    };
    if request.taken.get().is_some() {
        return;
    }
    let uses_selection = request.uses_selection;
    if let Ok(taken) = tokio::task::spawn_blocking(move || take(uses_selection)).await {
        let _ = request.taken.set(taken);
    }
}

pub(crate) async fn prime_for(model: &str) {
    if !model.starts_with("claude-") && !crate::registry::is_anthropic_alias(model) {
        prime().await;
    }
}

pub(crate) async fn bind() -> Result<Arc<Binding>, SelectionFailure> {
    if let Some(request) = current().filter(|request| request.uses_selection) {
        prime().await;
        if let Some(taken) = request.taken.get() {
            return taken.binding.clone();
        }
    }
    binding::bind().await
}

pub(crate) fn selection_failed() -> bool {
    current().is_some_and(|request| {
        request
            .taken
            .get()
            .is_some_and(|taken| taken.binding.is_err())
    })
}

pub(crate) fn catalog() -> Snapshot {
    if let Some(request) = current() {
        return request
            .taken
            .get_or_init(|| take(request.uses_selection))
            .models
            .clone();
    }
    if cfg!(test) || matches!(selected().login, Login::Failed(_)) {
        return Snapshot::default();
    }
    Binding::resolve()
        .map(|binding| binding.catalog(Instant::now()).1)
        .unwrap_or_default()
}

pub(crate) fn inherit<T>(task: impl FnOnce() -> T) -> impl FnOnce() -> T {
    let request = current();
    move || match request {
        Some(request) => REQUEST.sync_scope(request, task),
        None => task(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[tokio::test]
    async fn a_request_keeps_its_snapshot_when_the_file_changes() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("models_cache.json");
        let write = |slug: &str| {
            let catalog = serde_json::json!({"models": [
                {"slug": slug, "supported_in_api": true, "visibility": "list"}
            ]});
            std::fs::write(&path, catalog.to_string()).unwrap();
        };
        unsafe {
            std::env::remove_var("DUOLANE_CODEX_AUTH_FILE");
            std::env::set_var("CODEX_HOME", home.path());
        }
        write("gpt-before");
        scoped(false, async {
            prime().await;
            assert_eq!(catalog()[0].slug, "gpt-before");
            write("gpt-after-change");
            let later = Instant::now() + Duration::from_secs(2);
            assert_eq!(
                Binding::unselected().catalog(later).1[0].slug,
                "gpt-after-change"
            );
            assert_eq!(catalog()[0].slug, "gpt-before");
        })
        .await;
    }
}
