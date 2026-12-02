use super::*;

type Completion = (Arc<Task>, &'static str, Option<String>, Option<String>);

pub(in crate::agy) struct Reservation {
    pub(super) permit: Arc<super::super::children::ProcessPermit>,
    pub(super) completion: Arc<Mutex<Option<Completion>>>,
}
pub(super) struct ReservationLease {
    pub(super) inner: Weak<Inner>,
    pub(super) session: Option<String>,
    pub(super) operation: Option<Arc<super::super::bridge::Operation>>,
    pub(super) completion: Arc<Mutex<Option<Completion>>>,
}
impl Reservation {
    pub(super) fn finish(
        self,
        task: &Arc<Task>,
        status: &'static str,
        reason: Option<String>,
        error: Option<String>,
    ) {
        *self.completion.lock().unwrap_or_else(|e| e.into_inner()) =
            Some((task.clone(), status, reason, error));
    }
}
impl Drop for ReservationLease {
    fn drop(&mut self) {
        if let Some(inner) = self.inner.upgrade() {
            let mut state = inner.state.lock().unwrap_or_else(|e| e.into_inner());
            state.active -= 1;
            if let Some(id) = &self.session {
                state.sessions.remove(id);
            }
            drop(state);
            inner.notify.notify_waiters();
        }
        let completion = self
            .completion
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some((task, status, reason, error)) = completion {
            task.finish(status, reason, error);
        }
        let _ = &self.operation;
    }
}
