use super::Hub;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use uuid::Uuid;

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Activity {
    pub running: u64,
    pub pending_permissions: u64,
    pub completed: u64,
    pub failed: u64,
    pub cancelled: u64,
}
#[derive(Clone, Debug)]
pub struct PendingPermission {
    pub id: Uuid,
    pub details: String,
    pub workspace: PathBuf,
    pub session_id: String,
    pub deadline: std::time::Instant,
}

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
    pub(in crate::agy) fn decide_permission_at(&self, id: Uuid, generation: u64) -> bool {
        let state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
        state
            .tasks
            .values()
            .any(|task| task.decide_permission_checked(id, true, Some(generation)))
    }
    pub fn begin_shutdown(&self) {
        self.inner
            .shutdown_at
            .get_or_init(tokio::time::Instant::now);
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

impl Hub {
    pub(in crate::agy) fn record_title(&self, session: &super::Session) {
        let Some(title) = &session.title else { return };
        let mut state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
        state.titles.retain(|(id, _)| id != &session.session_id);
        state
            .titles
            .push_back((session.session_id.clone(), title.clone()));
        while state.titles.len() > super::TASK_LIMIT {
            let candidate = state
                .titles
                .iter()
                .position(|(id, _)| !state.tasks.values().any(|task| task.session_id == *id))
                .unwrap_or(0);
            state.titles.remove(candidate);
        }
    }

    pub(in crate::agy) fn screen(
        &self,
        selected: Option<Uuid>,
    ) -> (
        crate::agy::ScreenProject,
        Vec<crate::agy::ScreenTask>,
        Option<crate::agy::ScreenEvents>,
    ) {
        use crate::agy::{ScreenEvent, ScreenEvents, ScreenProject, ScreenTask};
        let state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
        let mut project = ScreenProject {
            path: self.inner.cwd.clone(),
            running: 0,
            done: 0,
            failed: 0,
            cancelled: 0,
            last_activity: None,
        };
        let mut tasks = Vec::new();
        let mut selected_events = None;
        for (id, task) in &state.tasks {
            let Ok(id) = Uuid::parse_str(id) else {
                continue;
            };
            let s = task.state.lock().unwrap_or_else(|e| e.into_inner());
            match s.status.as_str() {
                "running" => project.running += 1,
                "completed" => project.done += 1,
                "cancelled" => project.cancelled += 1,
                _ => project.failed += 1,
            }
            let activity = s.ended.unwrap_or(s.started);
            project.last_activity = Some(
                project
                    .last_activity
                    .map_or(activity, |old| old.max(activity)),
            );
            if selected == Some(id) {
                selected_events = Some(ScreenEvents {
                    task_id: id,
                    events: s
                        .events
                        .iter()
                        .map(|(_, event, _, received)| ScreenEvent {
                            received: *received,
                            event: event.clone(),
                        })
                        .collect(),
                    dropped_older: s.first_cursor > 0,
                });
            }
            let last_event = if s.ended.is_none() {
                s.events.back().map(|(_, event, _, received)| {
                    let event = ["kind", "title", "status", "text", "outcome", "reason"]
                        .into_iter()
                        .filter_map(|key| {
                            event.get(key).map(|value| (key.to_owned(), value.clone()))
                        })
                        .collect();
                    let event = serde_json::Value::Object(event);
                    ScreenEvent {
                        received: *received,
                        event,
                    }
                })
            } else {
                None
            };
            tasks.push(ScreenTask {
                id,
                project: self.inner.cwd.clone(),
                session_id: task.session_id.clone(),
                title: state
                    .titles
                    .iter()
                    .find(|(key, _)| key == &task.session_id)
                    .map(|(_, title)| title.clone()),
                model: s.model.clone(),
                status: s.status.clone(),
                outcome_message: s
                    .ended
                    .map(|_| s.error.clone().unwrap_or_else(|| s.status.clone())),
                started: s.started,
                ended: s.ended,
                last_event,
            });
        }
        (project, tasks, selected_events)
    }
}

#[cfg(test)]
#[path = "hub_screen_tests.rs"]
mod tests;
