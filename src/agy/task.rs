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
pub(super) const INVALID_CURSOR: &str = "invalid cursor; use next_cursor from the last status";

pub(super) fn valid_reported(value: &str) -> bool {
    !value.is_empty() && value.len() <= 256 && !value.chars().any(char::is_control)
}

#[cfg(test)]
thread_local! { static BEFORE_PERMISSION_LOCK: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = std::cell::RefCell::new(None); }

#[derive(Default)]
pub(super) struct PermissionQueue {
    pub(super) generation: u64,
    pub(super) entries: VecDeque<PendingPermission>,
}

impl std::ops::Deref for PermissionQueue {
    type Target = VecDeque<PendingPermission>;
    fn deref(&self) -> &Self::Target {
        &self.entries
    }
}

impl std::ops::DerefMut for PermissionQueue {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.entries
    }
}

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
    pub(super) quota: Option<Value>,
    pub(super) confirmation_deadline: Option<Option<Instant>>,
    pub(super) confirmation_bridge: Option<super::Bridge>,
    pub(super) model: Option<String>,
    pub(super) effort: Option<String>,
    pub(super) requested_effort: Option<String>,
    pub(super) error: Option<String>,
    pub(super) started: std::time::Instant,
    pub(super) ended: Option<std::time::Instant>,
    pub(super) permission: Option<Permission>,
    pub(super) prompt: Option<String>,
    result: String,
    result_truncated: bool,
}

pub(super) struct Task {
    pub(super) session_id: String,
    pub(super) interactive: Arc<std::sync::atomic::AtomicBool>,
    pub(super) cancel: watch::Sender<Option<Instant>>,
    pub(super) changed: watch::Sender<u64>,
    pub(super) state: Mutex<TaskState>,
    pub(super) permissions: Arc<Mutex<PermissionQueue>>,
    pub(super) workspace: PathBuf,
}
impl Task {
    #[cfg(test)]
    pub(super) fn new(session_id: String, interactive: bool) -> Self {
        Self::new_shared(
            session_id,
            interactive,
            Arc::new(Mutex::new(PermissionQueue::default())),
            PathBuf::new(),
        )
    }
    #[cfg(test)]
    pub(super) fn new_shared(
        session_id: String,
        interactive: bool,
        permissions: Arc<Mutex<PermissionQueue>>,
        workspace: PathBuf,
    ) -> Self {
        Self::new_shared_controlled(
            session_id,
            Arc::new(std::sync::atomic::AtomicBool::new(interactive)),
            permissions,
            workspace,
        )
    }
    pub(super) fn new_shared_controlled(
        session_id: String,
        interactive: Arc<std::sync::atomic::AtomicBool>,
        permissions: Arc<Mutex<PermissionQueue>>,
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
                quota: None,
                confirmation_deadline: None,
                confirmation_bridge: None,
                model: None,
                effort: None,
                requested_effort: None,
                error: None,
                started: std::time::Instant::now(),
                ended: None,
                permission: None,
                prompt: None,
                result: String::new(),
                result_truncated: false,
            }),
        }
    }
    pub(super) fn sync_session(
        &self,
        session: &super::session::Session,
        requested_effort: Option<&str>,
    ) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.model = session.model.clone();
        state.effort = session.effort.clone();
        state.requested_effort = requested_effort.map(str::to_owned);
    }
    pub(super) fn safe_error(error: &anyhow::Error) -> String {
        let detail = error.to_string();
        match detail.as_str() {
            "model not advertised"
            | "model configuration unavailable"
            | "model confirmation failed" => "requested model is unavailable".to_owned(),
            "session not found"
            | super::session::DELETED_SESSION
            | "session setup timed out"
            | "effort not offered"
            | "effort confirmation failed"
            | "session list unsupported"
            | "session resume unsupported"
            | "workspace changed; restart the service"
            | "project directory is not responding"
            | "review policy unavailable"
            | "review blocked by .agents"
            | "review blocked by .agents/hooks.json"
            | "review blocked by .agents/mcp_config.json"
            | "review blocked by .agents/plugins"
            | "agy process cleanup could not be confirmed; restart the service"
            | "unsupported ACP version" => detail,
            _ => "operation failed".to_owned(),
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
                "permission_resolved" => &["outcome", "reason"][..],
                "review_continue" => &[][..],
                "review_policy_violation" => &["tool_call_id", "tool_kind"][..],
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
    ) -> std::result::Result<(Uuid, oneshot::Receiver<bool>), super::permissions::Reason> {
        if details.is_empty() {
            return Err(super::permissions::Reason::MissingDetails);
        }
        if serde_json::from_str::<Value>(&details)
            .ok()
            .and_then(|action| super::permissions::display_action(&action))
            .map_or(details.len(), |(display, _)| display.len())
            > super::permissions::MAX_ACTION_BYTES
        {
            return Err(super::permissions::Reason::TooLarge);
        }
        #[cfg(test)]
        BEFORE_PERMISSION_LOCK.with(|hook| {
            if let Some(hook) = hook.borrow_mut().take() {
                hook();
            }
        });
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if self.cancel.borrow().is_some() {
            return Err(super::permissions::Reason::Cancelled);
        }
        if state.permission.is_some() {
            return Err(super::permissions::Reason::Busy);
        }
        if !self.interactive.load(std::sync::atomic::Ordering::Acquire) || state.status != "running"
        {
            return Err(super::permissions::Reason::ReviewUnavailable);
        }
        let id = Uuid::new_v4();
        let (sender, receiver) = oneshot::channel();
        let mut queue = self.permissions.lock().unwrap_or_else(|e| e.into_inner());
        if queue.is_empty() {
            queue.generation = queue.generation.wrapping_add(1);
        }
        queue.push_back(PendingPermission {
            id,
            details: details.clone(),
            workspace: self.workspace.clone(),
            session_id: self.session_id.clone(),
            deadline: deadline.into_std(),
        });
        state.permission = Some(Permission { id, sender });
        Ok((id, receiver))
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
        self.decide_permission_checked(id, allow, None)
    }
    pub(super) fn decide_permission_checked(
        &self,
        id: Uuid,
        allow: bool,
        generation: Option<u64>,
    ) -> bool {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if self.cancel.borrow().is_some() || !state.permission.as_ref().is_some_and(|p| p.id == id)
        {
            return false;
        }
        let mut queue = self.permissions.lock().unwrap_or_else(|e| e.into_inner());
        if generation.is_some_and(|expected| {
            queue.generation != expected
                || queue.front().is_none_or(|entry| {
                    entry.id != id || entry.deadline <= std::time::Instant::now()
                })
        }) {
            return false;
        }
        queue.retain(|entry| entry.id != id);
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
        let mut status = status;
        let mut reason = reason;
        if let Some(deadline) = state.confirmation_deadline.take() {
            let cancelled = [
                *self.cancel.borrow(),
                state
                    .confirmation_bridge
                    .take()
                    .and_then(|bridge| bridge.shutdown_at()),
            ]
            .into_iter()
            .flatten()
            .min();
            if cancelled.is_some_and(|at| deadline.is_none_or(|end| at <= end)) {
                status = "cancelled";
                reason = None;
                state.quota = None;
            } else if deadline.is_some_and(|end| Instant::now() >= end) {
                status = "timed_out";
                reason = None;
                state.quota = None;
            } else if cancelled.is_some() {
                status = "cancelled";
                reason = None;
                state.quota = None;
            }
        }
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
    #[cfg(test)]
    pub(super) fn status(&self, id: &str, cursor: Option<u64>) -> Result<Value> {
        self.status_options(id, cursor, true, false)
    }
    pub(super) fn status_options(
        &self,
        id: &str,
        cursor: Option<u64>,
        include_events: bool,
        include_prompt: bool,
    ) -> Result<Value> {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let cursor = cursor.unwrap_or(0);
        if cursor > state.next_cursor {
            bail!("{INVALID_CURSOR}");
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
        if !include_events && let Some(object) = value.as_object_mut() {
            object.remove("events");
        }
        if include_prompt && let Some(prompt) = &state.prompt {
            value["prompt"] = json!(prompt);
        }
        if state.status != "running" {
            value["result"] = json!(state.result);
            value["result_truncated"] = json!(state.result_truncated);
        }
        if let Some(model) = state.model.as_deref().filter(|value| valid_reported(value)) {
            value["model"] = json!(model);
        }
        if let Some(effort) = state
            .effort
            .as_deref()
            .filter(|value| valid_reported(value))
        {
            value["effort"] = json!(effort);
        }
        if let Some(requested) = state
            .requested_effort
            .as_deref()
            .filter(|value| valid_reported(value))
        {
            value["requested_effort"] = json!(requested);
        }
        if let Some(reason) = &state.stop_reason {
            value["stop_reason"] = json!(reason);
        }
        if state.status == "failed"
            && state.stop_reason.as_deref() == Some("quota_exhausted")
            && let Some(quota) = &state.quota
        {
            value["quota"] = quota.clone();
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

    #[tokio::test(start_paused = true)]
    async fn shutdown_before_deadline_wins_over_late_task_cancel() {
        let task = Task::new("session".into(), false);
        let deadline = Instant::now() + std::time::Duration::from_secs(1);
        let bridge = super::super::Bridge::new("/unused".into(), false, false);
        {
            let mut state = task.state.lock().unwrap();
            state.confirmation_deadline = Some(Some(deadline));
            state.confirmation_bridge = Some(bridge.clone());
        }
        bridge.begin_shutdown();
        tokio::time::advance(std::time::Duration::from_secs(2)).await;
        task.cancel();
        task.finish("cancelled", None, None);
        assert_eq!(task.status("id", None).unwrap()["status"], "cancelled");
    }

    #[test]
    fn cancellation_before_confirmation_is_published_wins() {
        let task = Task::new("session".into(), false);
        task.state.lock().unwrap().confirmation_deadline = Some(None);
        task.cancel();
        task.finish("failed", Some("quota_exhausted".into()), None);
        let status = task.status("id", None).unwrap();
        assert_eq!(status["status"], "cancelled");
        assert!(status.get("stop_reason").is_none());
    }

    #[test]
    fn cancellation_between_validation_and_lock_rejects_open() {
        let task = Arc::new(Task::new("session".into(), true));
        let cancelling = task.clone();
        BEFORE_PERMISSION_LOCK
            .with(|hook| *hook.borrow_mut() = Some(Box::new(move || cancelling.cancel())));
        assert!(matches!(
            task.open_permission("action".into(), Instant::now()),
            Err(super::super::permissions::Reason::Cancelled)
        ));
        assert!(task.permissions.lock().unwrap().is_empty());
    }

    #[test]
    fn expired_permission_cannot_be_approved() {
        let task = Task::new("session".into(), true);
        let (id, _receiver) = task
            .open_permission(
                "action".into(),
                Instant::now() - std::time::Duration::from_secs(1),
            )
            .unwrap();
        assert!(!task.decide_permission_checked(id, true, Some(1)));
    }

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

    #[test]
    fn review_policy_error_is_reported_without_details() {
        assert_eq!(
            Task::safe_error(&anyhow::anyhow!("review policy unavailable")),
            "review policy unavailable"
        );
    }

    #[test]
    fn status_reports_validated_model_and_effort_and_maps_model_errors() {
        for detail in [
            "model not advertised",
            "model configuration unavailable",
            "model confirmation failed",
        ] {
            assert_eq!(
                Task::safe_error(&anyhow::anyhow!(detail)),
                "requested model is unavailable"
            );
        }
        let task = Task::new("session".into(), false);
        let initial = task.status("task", None).unwrap();
        assert!(initial.get("model").is_none());
        assert!(initial.get("effort").is_none());

        for bad in ["".to_owned(), "bad\nvalue".to_owned(), "a".repeat(257)] {
            {
                let mut state = task.state.lock().unwrap();
                state.model = Some(bad.clone());
                state.effort = Some(bad.clone());
                state.requested_effort = Some(bad);
            }
            let status = task.status("task", None).unwrap();
            assert!(status.get("model").is_none());
            assert!(status.get("effort").is_none());
            assert!(status.get("requested_effort").is_none());
        }

        {
            let mut state = task.state.lock().unwrap();
            state.model = Some("gemini-4-carbon".into());
            state.effort = Some("high".into());
        }
        let status = task.status("task", None).unwrap();
        assert_eq!(status["model"], "gemini-4-carbon");
        assert_eq!(status["effort"], "high");
    }
}
