use std::sync::{Arc, Mutex, PoisonError};

struct Endpoint {
    port: u16,
    password: String,
}

static RUNNING: Mutex<Option<Arc<Endpoint>>> = Mutex::new(None);

pub(super) struct Serving(Arc<Endpoint>);

pub(super) fn publish(port: u16, password: String) -> Serving {
    let endpoint = Arc::new(Endpoint { port, password });
    *RUNNING.lock().unwrap_or_else(PoisonError::into_inner) = Some(endpoint.clone());
    Serving(endpoint)
}

impl Drop for Serving {
    fn drop(&mut self) {
        let mut running = RUNNING.lock().unwrap_or_else(PoisonError::into_inner);
        if running
            .as_ref()
            .is_some_and(|endpoint| Arc::ptr_eq(endpoint, &self.0))
        {
            *running = None;
        }
    }
}

#[cfg(unix)]
pub(crate) fn listener_serves() -> bool {
    RUNNING
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .is_some()
}

#[cfg(unix)]
pub(crate) fn message_environment(
    profile: &str,
    message_id: &str,
) -> Option<Vec<(&'static str, String)>> {
    use super::wrapper::{HTTPS_PROXY, LOOPBACK_NO_PROXY, NO_PROXY};

    let url = message_proxy_url(profile, message_id)?;
    let install = super::wrapper::Install::new(String::new()).ok()?;
    let mut variables = install.fixed();
    for (name, value) in &mut variables {
        if HTTPS_PROXY.contains(name) {
            value.clone_from(&url);
        }
    }
    variables.extend(NO_PROXY.map(|name| (name, LOOPBACK_NO_PROXY.to_string())));
    Some(variables)
}

#[cfg(unix)]
fn message_proxy_url(profile: &str, message_id: &str) -> Option<String> {
    let endpoint = RUNNING
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()?;
    let mut install = super::wrapper::Install::new(endpoint.password.clone()).ok()?;
    install.port = endpoint.port;
    Some(install.profile_url(Some(profile), Some(message_id)))
}

#[cfg(all(test, unix))]
#[path = "running_tests.rs"]
mod tests;
