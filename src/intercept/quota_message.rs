use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use http::StatusCode;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Outcome {
    #[cfg_attr(not(unix), allow(dead_code))]
    pub(crate) status: Option<StatusCode>,
    #[allow(dead_code)]
    pub(crate) had_window: bool,
}

#[derive(Debug)]
struct Message {
    profile: Arc<str>,
    claimed: AtomicBool,
    outcome: Mutex<Outcome>,
}

#[derive(Clone, Debug)]
pub(crate) struct QuotaMessage(Arc<Message>);

impl QuotaMessage {
    pub(super) fn claim(&self, profile: &str) -> bool {
        self.0.profile.as_ref() == profile && !self.0.claimed.swap(true, Ordering::SeqCst)
    }

    pub(crate) fn answered(&self, status: StatusCode, had_window: bool) {
        *lock(&self.0.outcome) = Outcome {
            status: Some(status),
            had_window,
        };
    }
}

static MESSAGES: Mutex<BTreeMap<String, QuotaMessage>> = Mutex::new(BTreeMap::new());

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(crate) fn find(id: &str) -> Option<QuotaMessage> {
    lock(&MESSAGES).get(id).cloned()
}

pub(crate) struct RegisteredMessage {
    id: String,
    message: QuotaMessage,
}

impl RegisteredMessage {
    #[cfg_attr(not(unix), allow(dead_code))]
    pub(crate) fn new(profile: &str) -> Self {
        let id = super::launch::new_id();
        let message = QuotaMessage(Arc::new(Message {
            profile: profile.into(),
            claimed: AtomicBool::new(false),
            outcome: Mutex::new(Outcome::default()),
        }));
        lock(&MESSAGES).insert(id.clone(), message.clone());
        Self { id, message }
    }

    #[cfg_attr(not(unix), allow(dead_code))]
    pub(crate) fn id(&self) -> &str {
        &self.id
    }

    #[cfg_attr(not(unix), allow(dead_code))]
    pub(crate) fn outcome(&self) -> Outcome {
        *lock(&self.message.0.outcome)
    }
}

impl Drop for RegisteredMessage {
    fn drop(&mut self) {
        lock(&MESSAGES).remove(&self.id);
    }
}

#[cfg(test)]
#[path = "quota_message_tests.rs"]
mod tests;
