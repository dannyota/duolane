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

#[allow(dead_code)]
pub(crate) fn message_proxy_url(profile: &str, message_id: &str) -> Option<String> {
    let endpoint = RUNNING
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()?;
    let mut install = super::wrapper::Install::new(endpoint.password.clone()).ok()?;
    install.port = endpoint.port;
    Some(install.profile_url(Some(profile), Some(message_id)))
}

#[cfg(test)]
#[path = "running_tests.rs"]
mod tests;
