use super::hub::PendingPermission;
use anyhow::{Result, bail};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    path::PathBuf,
    sync::{Arc, Mutex},
};
use tokio::{
    sync::{oneshot, watch},
    time::Instant,
};
use uuid::Uuid;

const EVENT_LIMIT: usize = 256 * 1024;

pub(super) struct Permission {
    pub(super) id: Uuid,
    pub(super) sender: oneshot::Sender<bool>,
}
pub(super) struct TaskState {
    pub(super) status: String,
    pub(super) events: VecDeque<(u64, Value, usize, std::time::Instant)>,
    pub(super) bytes: usize,
    pub(super) first_cursor: u64,
    pub(super) next_cursor: u64,
    pub(super) stop_reason: Option<String>,
    pub(super) model: Option<String>,
    pub(super) error: Option<String>,
    pub(super) started: std::time::Instant,
    pub(super) ended: Option<std::time::Instant>,
    pub(super) permission: Option<Permission>,
    result: String,
    result_truncated: bool,
}

pub(super) struct Task {
    pub(super) session_id: String,
    pub(super) interactive: bool,
    pub(super) cancel: watch::Sender<Option<Instant>>,
    pub(super) changed: watch::Sender<u64>,
    pub(super) state: Mutex<TaskState>,
    pub(super) permissions: Arc<Mutex<VecDeque<PendingPermission>>>,
    pub(super) workspace: PathBuf,
}
impl Task {
    #[cfg(test)]
    pub(super) fn new(session_id: String, interactive: bool) -> Self {
        Self::new_shared(
            session_id,
            interactive,
            Arc::new(Mutex::new(VecDeque::new())),
            PathBuf::new(),
        )
    }
    pub(super) fn new_shared(
        session_id: String,
        interactive: bool,
        permissions: Arc<Mutex<VecDeque<PendingPermission>>>,
        workspace: PathBuf,
    ) -> Self {
        let (cancel, _) = watch::channel(None);
        Self {
            session_id,
            interactive,
            permissions,
            workspace,
            cancel,
            changed: watch::channel(0).0,
            state: Mutex::new(TaskState {
                status: "running".into(),
                events: VecDeque::new(),
                bytes: 0,
                first_cursor: 0,
                next_cursor: 0,
                stop_reason: None,
                model: None,
                error: None,
                started: std::time::Instant::now(),
                ended: None,
                permission: None,
                result: String::new(),
                result_truncated: false,
            }),
        }
    }
    pub(super) fn cancel_receiver(&self) -> watch::Receiver<Option<Instant>> {
        self.cancel.subscribe()
    }
    #[cfg(test)]
    pub(super) fn append_event(&self, kind: &str, fields: Value) {
        self.append_event_at(kind, fields, std::time::Instant::now());
    }
    pub(super) fn append_event_at(&self, kind: &str, fields: Value, received: std::time::Instant) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if kind == "agent_message_chunk"
            && !state.result_truncated
            && let Some(text) = fields.get("text").and_then(Value::as_str)
        {
            let available = (64 * 1024usize).saturating_sub(state.result.len());
            let mut end = text.len().min(available);
            while !text.is_char_boundary(end) {
                end -= 1;
            }
            state.result.push_str(&text[..end]);
            state.result_truncated |= end < text.len();
        }
        let mut event = serde_json::Map::new();
        event.insert("kind".into(), json!(kind));
        if let Some(fields) = fields.as_object() {
            for key in match kind {
                "agent_message_chunk" => &["text"][..],
                "tool_call" | "tool_call_update" => &["title", "status", "tool_call_id"][..],
                _ => &[][..],
            } {
                if let Some(Value::String(value)) = fields.get(*key)
                    && value.len() <= EVENT_LIMIT / 2
                {
                    event.insert((*key).into(), json!(value));
                }
            }
        }
        let cursor = state.next_cursor;
        state.next_cursor = state.next_cursor.saturating_add(1);
        self.changed
            .send_modify(|version| *version = version.wrapping_add(1));
        event.insert("cursor".into(), json!(cursor));
        let event = Value::Object(event);
        let size = serde_json::to_vec(&event).map_or(EVENT_LIMIT + 1, |v| v.len());
        if size > EVENT_LIMIT {
            state.first_cursor = state.next_cursor;
            state.events.clear();
            state.bytes = 0;
            return;
        }
        while state.bytes.saturating_add(size) > EVENT_LIMIT {
            if let Some((old, _, n, _)) = state.events.pop_front() {
                state.bytes -= n;
                state.first_cursor = old.saturating_add(1);
            } else {
                break;
            }
        }
        state.bytes += size;
        state.events.push_back((cursor, event, size, received));
    }
    pub(super) fn open_permission(
        &self,
        details: String,
        deadline: Instant,
    ) -> Option<(Uuid, oneshot::Receiver<bool>)> {
        if !self.interactive
            || self.cancel.borrow().is_some()
            || details.is_empty()
            || details.chars().count() > 512
        {
            return None;
        }
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.permission.is_some() || state.status != "running" || self.cancel.borrow().is_some()
        {
            return None;
        }
        let id = Uuid::new_v4();
        let (sender, receiver) = oneshot::channel();
        static SEQUENCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let mut queue = self.permissions.lock().unwrap_or_else(|e| e.into_inner());
        let sequence = SEQUENCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        queue.push_back(PendingPermission {
            id,
            sequence,
            details: details.clone(),
            workspace: self.workspace.clone(),
            session_id: self.session_id.clone(),
            deadline: deadline.into_std(),
        });
        state.permission = Some(Permission { id, sender });
        Some((id, receiver))
    }
    pub(super) fn clear_permission(&self, id: Uuid) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.permission.as_ref().is_some_and(|p| p.id == id) {
            state.permission = None;
            self.remove_permission(id);
        }
    }
    fn remove_permission(&self, id: Uuid) {
        self.permissions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|p| p.id != id);
    }
    pub(super) fn decide_permission(&self, id: Uuid, allow: bool) -> bool {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if self.cancel.borrow().is_some() || !state.permission.as_ref().is_some_and(|p| p.id == id)
        {
            return false;
        }
        self.remove_permission(id);
        state
            .permission
            .take()
            .is_some_and(|p| p.sender.send(allow).is_ok())
    }
    pub(super) fn cancel(&self) {
        self.cancel_running();
    }
    pub(super) fn cancel_running(&self) -> bool {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.status != "running" {
            return false;
        }
        self.cancel.send_if_modified(|at| {
            if at.is_some() {
                return false;
            }
            *at = Some(Instant::now());
            true
        });
        if let Some(p) = state.permission.take() {
            self.remove_permission(p.id);
        }
        true
    }
    pub(super) fn finish(&self, status: &str, reason: Option<String>, error: Option<String>) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.status = status.into();
        state.ended = Some(std::time::Instant::now());
        state.stop_reason = reason;
        state.error = error;
        if let Some(p) = state.permission.take() {
            self.remove_permission(p.id);
        }
        drop(state);
        self.changed
            .send_modify(|version| *version = version.wrapping_add(1));
    }
    pub(super) fn status(&self, id: &str, cursor: Option<u64>) -> Result<Value> {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let cursor = cursor.unwrap_or(0);
        if cursor > state.next_cursor {
            bail!("invalid cursor");
        }
        let events: Vec<_> = state
            .events
            .iter()
            .filter(|(n, _, _, _)| *n >= cursor)
            .map(|(_, e, _, _)| {
                let mut event = e.clone();
                if event
                    .get("title")
                    .and_then(Value::as_str)
                    .is_some_and(|title| title.chars().any(char::is_control))
                    && let Some(object) = event.as_object_mut()
                {
                    object.remove("title");
                }
                event
            })
            .collect();
        let mut value = json!({"task_id":id,"session_id":self.session_id,"status":state.status,"events":events,"next_cursor":state.next_cursor,"truncated":cursor < state.first_cursor});
        if state.status != "running" {
            value["result"] = json!(state.result);
            value["result_truncated"] = json!(state.result_truncated);
        }
        if let Some(reason) = &state.stop_reason {
            value["stop_reason"] = json!(reason);
        }
        if let Some(error) = &state.error {
            value["error"] = json!(error);
        }
        Ok(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finished_status_returns_joined_bounded_utf8_result() {
        let task = Task::new("session".into(), false);
        task.append_event("agent_message_chunk", json!({"text":"hello "}));
        task.append_event("agent_message_chunk", json!({"text":"world"}));
        let running = task.status("task", None).unwrap();
        assert!(running.get("result").is_none());
        assert!(running.get("result_truncated").is_none());
        task.finish("completed", None, None);
        let finished = task.status("task", None).unwrap();
        assert_eq!(finished["result"], "hello world");
        assert_eq!(finished["result_truncated"], false);

        let long = Task::new("session".into(), false);
        long.append_event("agent_message_chunk", json!({"text":"x"}));
        for _ in 0..8 {
            long.append_event("agent_message_chunk", json!({"text":"é".repeat(4097)}));
        }
        long.finish("completed", None, None);
        let finished = long.status("task", None).unwrap();
        assert_eq!(finished["result"].as_str().unwrap().len(), 65535);
        assert_eq!(finished["result_truncated"], true);
    }
}
