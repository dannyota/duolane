use super::binding::{self, HomeIdentity};
use super::{Binding, SelectionFailure};
use crate::providers::codex::translate::model_allowlist::{
    forget_chatgpt_pin_fallbacks, routing_needs_catalog,
};
use crate::providers::codex::translate::model_catalog::Snapshot;
use std::future::Future;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Instant;

tokio::task_local! {
    static REQUEST: Arc<Request>;
}

static LAST_HOME: Mutex<Option<HomeIdentity>> = Mutex::new(None);

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum CatalogUse {
    Selected,
    Unselected,
    None,
}

struct Request {
    catalog: CatalogUse,
    taken: OnceLock<Taken>,
    failure: OnceLock<SelectionFailure>,
}

struct Taken {
    binding: Result<Arc<Binding>, String>,
    models: Snapshot,
}

fn take(catalog: CatalogUse) -> Taken {
    let binding = match catalog {
        CatalogUse::Selected => Binding::resolve_unlogged(),
        CatalogUse::Unselected | CatalogUse::None => Ok(Binding::unselected()),
    };
    let (home, models) = match &binding {
        Ok(binding) if catalog != CatalogUse::None => binding.catalog(Instant::now()),
        _ => Default::default(),
    };
    if catalog == CatalogUse::Selected
        && let Some(home) = home
    {
        let mut last = LAST_HOME.lock().unwrap_or_else(PoisonError::into_inner);
        if last.replace(home.clone()).is_some_and(|last| last != home) {
            forget_chatgpt_pin_fallbacks();
        }
    }
    Taken { binding, models }
}

pub(crate) fn scoped<F: Future>(catalog: CatalogUse, future: F) -> impl Future<Output = F::Output> {
    REQUEST.scope(
        Arc::new(Request {
            catalog,
            taken: OnceLock::new(),
            failure: OnceLock::new(),
        }),
        future,
    )
}

fn current() -> Option<Arc<Request>> {
    REQUEST.try_with(Arc::clone).ok()
}

pub(crate) async fn load() {
    let Some(request) = current() else {
        return;
    };
    if request.catalog == CatalogUse::None || request.taken.get().is_some() {
        return;
    }
    let catalog = request.catalog;
    if let Ok(taken) = tokio::task::spawn_blocking(move || take(catalog)).await {
        let _ = request.taken.set(taken);
    }
}

pub(crate) async fn load_for(model: &str) {
    if routing_needs_catalog(model) {
        load().await;
    }
}

pub(crate) async fn bind() -> Result<Arc<Binding>, SelectionFailure> {
    if let Some(request) = current().filter(|request| request.catalog == CatalogUse::Selected) {
        load().await;
        if let Some(taken) = request.taken.get() {
            return match &taken.binding {
                Ok(binding) => Ok(binding.clone()),
                Err(cause) => Err(*request.failure.get_or_init(|| SelectionFailure::new(cause))),
            };
        }
    }
    binding::bind().await
}

pub(crate) async fn request_failure() -> Option<SelectionFailure> {
    current().filter(|request| request.catalog == CatalogUse::Selected)?;
    bind().await.err()
}

pub(crate) fn catalog() -> Snapshot {
    if let Some(request) = current() {
        if request.catalog == CatalogUse::None {
            return Snapshot::default();
        }
        return request
            .taken
            .get_or_init(|| take(request.catalog))
            .models
            .clone();
    }
    if cfg!(test) {
        return Snapshot::default();
    }
    Binding::resolve_unlogged()
        .map(|binding| binding.catalog(Instant::now()).1)
        .unwrap_or_default()
}

pub(crate) fn without_catalog<F: Future>(future: F) -> impl Future<Output = F::Output> {
    scoped(CatalogUse::None, future)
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
        scoped(CatalogUse::Unselected, async {
            load().await;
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

    #[tokio::test]
    async fn routing_a_claude_model_resolves_no_account_and_reads_no_catalog() {
        let registry = crate::registry::Registry::new(crate::config::AliasProvider::Anthropic);
        scoped(CatalogUse::Selected, async {
            for model in [
                "claude-opus-5-5",
                "claude-opus-5-fast",
                "claude-sol-fast",
                "gpt-5.4-fast",
            ] {
                load_for(model).await;
                assert!(registry.provider_for_model(model, None).is_some());
            }
            assert!(current().unwrap().taken.get().is_none());
        })
        .await;
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[tokio::test]
    async fn a_switch_after_the_snapshot_does_not_change_the_login() {
        use std::os::unix::fs::PermissionsExt;
        let config = tempfile::tempdir().unwrap();
        let store = config.path().join("codex-accounts");
        let write = |path: &std::path::Path, content: &str| {
            std::fs::write(path, content).unwrap();
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
        };
        let private = |path: &std::path::Path| {
            std::fs::create_dir_all(path).unwrap();
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
        };
        private(config.path());
        private(&store);
        for name in ["one", "two"] {
            let home = store.join(name);
            private(&home);
            write(&home.join(".duolane-ready"), "ready\n");
            write(&home.join("auth.json.duolane.lock"), "");
            let catalog = serde_json::json!({"models": [
                {"slug": format!("gpt-{name}"), "supported_in_api": true, "visibility": "list"}
            ]});
            write(&home.join("models_cache.json"), &catalog.to_string());
        }
        unsafe {
            std::env::remove_var("DUOLANE_CODEX_AUTH_FILE");
            std::env::remove_var("CODEX_HOME");
            std::env::set_var("DUOLANE_CONFIG_DIR", config.path());
        }
        write(&store.join(".selected"), "one\n");
        scoped(CatalogUse::Selected, async {
            load().await;
            write(&store.join(".selected"), "two\n");
            assert_eq!(catalog()[0].slug, "gpt-one");
            assert!(
                bind()
                    .await
                    .is_ok_and(|bound| bound.account() == Some("one"))
            );
        })
        .await;
    }

    #[tokio::test]
    async fn a_request_the_api_key_serves_resolves_no_account() {
        use crate::providers::codex::source_startup::StartupInput;
        const DONE: &str = "data: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"type\":\"message\"}}\n\ndata: {\"type\":\"response.output_text.delta\",\"output_index\":0,\"delta\":\"hello\"}\n\ndata: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"type\":\"message\"}}\n\ndata: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_1\",\"status\":\"completed\",\"usage\":{\"input_tokens\":5,\"output_tokens\":2}}}\n\n";
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/v1", listener.local_addr().unwrap());
        let app = axum::Router::new()
            .route(
                "/v1/models",
                axum::routing::get(|| async { r#"{"data":[{"id":"gpt-5.4"}]}"# }),
            )
            .route(
                "/v1/responses",
                axum::routing::post(|| async { ([("content-type", "text/event-stream")], DONE) }),
            );
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let config = tempfile::tempdir().unwrap();
        let registry = crate::registry::Registry::for_serve_with_input(
            crate::config::AliasProvider::Anthropic,
            StartupInput {
                config_dir: config.path().to_owned(),
                order: Some("api-key,chatgpt".into()),
                key: Some("toy-key".into()),
                base_url: Some(base.into()),
            },
        )
        .await
        .unwrap();
        let body = serde_json::from_value(serde_json::json!({
            "model": "gpt-5.4-fast", "messages": [{"role": "user", "content": "hello"}]
        }))
        .unwrap();
        let context = crate::provider::RequestContext {
            recovery_budget: Default::default(),
            req_id: "toy".into(),
            session_id: None,
            traffic: None,
            monitor: None,
            passthrough: None,
        };
        scoped(CatalogUse::Selected, async {
            load_for("gpt-5.4-fast").await;
            assert!(registry.provider_for_model("gpt-5.4-fast", None).is_some());
            let response = crate::providers::codex::selected_messages::handle(
                &registry, &body, &context, None,
            )
            .await;
            assert_eq!(response.status(), http::StatusCode::OK);
            assert!(current().unwrap().taken.get().is_none());
        })
        .await;
        server.abort();
    }
}
