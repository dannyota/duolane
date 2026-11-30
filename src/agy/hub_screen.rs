use super::{Activity, Hub};
use uuid::Uuid;

impl Hub {
    pub fn activity(&self) -> Activity {
        let state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
        let mut activity = Activity::default();
        for task in state.tasks.values() {
            let s = task.state.lock().unwrap_or_else(|e| e.into_inner());
            if s.permission.is_some() {
                activity.pending_permissions += 1;
            }
            match s.status.as_str() {
                "running" => activity.running += 1,
                "completed" => activity.completed += 1,
                "cancelled" => activity.cancelled += 1,
                _ => activity.failed += 1,
            }
        }
        activity
    }
    pub(in crate::agy) fn busy(&self) -> bool {
        self.inner
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .active
            != 0
    }
    pub fn decide_permission(&self, id: Uuid, allow: bool) -> bool {
        let state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
        state
            .tasks
            .values()
            .any(|task| task.decide_permission(id, allow))
    }
    pub fn begin_shutdown(&self) {
        self.inner.stopping.send_replace(true);
        let mut state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
        state.stopping = true;
        for task in state.tasks.values() {
            task.cancel();
        }
        self.inner.notify.notify_waiters();
    }
    #[cfg(test)]
    pub async fn shutdown(&self) {
        self.begin_shutdown();
        self.closed().await;
    }
    pub async fn closed(&self) {
        loop {
            let notified = self.inner.notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            let done = {
                let state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
                state.stopping && state.active == 0
            };
            if done {
                break;
            }
            notified.await;
        }
    }
}
