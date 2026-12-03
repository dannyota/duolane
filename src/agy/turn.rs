use super::{acp, hub, permissions};
use anyhow::{Result, anyhow};
use permissions::{Outcome as PermissionOutcome, Reason};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    time::Duration,
};
use tokio::{sync::oneshot, time::Instant};
use uuid::Uuid;

#[cfg(test)]
tokio::task_local! { static FRAME_CLOCK: Instant; }

fn frame_received() -> Instant {
    #[cfg(test)]
    if let Ok(received) = FRAME_CLOCK.try_with(|received| *received) {
        return received;
    }
    Instant::now()
}

pub(super) struct Outcome {
    pub(super) status: &'static str,
    pub(super) stop_reason: Option<String>,
}

#[derive(Default)]
struct ToolCache {
    entries: VecDeque<Value>,
    flagged: HashSet<String>,
    unclassifiable: bool,
    lost: HashMap<String, bool>,
    loss_overflow: bool,
}

impl ToolCache {
    fn observe(&mut self, call: &Value) {
        if !["rawInput", "args"]
            .iter()
            .any(|key| call.get(*key).is_some_and(permissions::bypass_input))
        {
            return;
        }
        let Some(id) = call
            .get("toolCallId")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty() && id.len() <= 256 && !id.chars().any(char::is_control))
        else {
            self.unclassifiable = true;
            return;
        };
        if self.flagged.len() < 1024 {
            self.flagged.insert(id.to_owned());
        }
        if self.flagged.len() >= 1024 {
            self.unclassifiable = true;
        }
    }

    fn consistent(&self, request: &Value) -> bool {
        let Some(call) = request.get("toolCall").filter(|call| call.is_object()) else {
            return false;
        };
        let Some(id) = call
            .get("toolCallId")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty() && id.len() <= 256 && !id.chars().any(char::is_control))
        else {
            return false;
        };
        if request
            .get("toolCallId")
            .is_some_and(|outer| outer.as_str() != Some(id))
        {
            return false;
        }
        let cached = self.entries.iter().find(|item| item["toolCallId"] == id);
        for key in ["rawInput", "args"] {
            let own = call.get(key);
            let previous = cached.and_then(|item| item.get(key));
            if key == "rawInput"
                && (own.is_some_and(|v| !v.is_object()) || previous.is_some_and(|v| !v.is_object()))
            {
                return false;
            }
            if own.zip(previous).is_some_and(|(a, b)| a != b) {
                return false;
            }
        }
        true
    }

    fn complete(&self, request: &Value) -> bool {
        if !self.consistent(request) {
            return false;
        }
        let call = &request["toolCall"];
        let id = call["toolCallId"].as_str().unwrap_or("");
        call.get("rawInput")
            .or_else(|| {
                self.entries
                    .iter()
                    .find(|item| item["toolCallId"] == id)
                    .and_then(|item| item.get("rawInput"))
            })
            .is_some()
    }

    fn unsafe_call(&self, request: &Value) -> bool {
        let call = &request["toolCall"];
        self.unclassifiable
            || call
                .get("toolCallId")
                .and_then(Value::as_str)
                .is_some_and(|id| self.flagged.contains(id))
            || ["rawInput", "args"]
                .iter()
                .any(|key| call.get(*key).is_some_and(permissions::bypass_input))
    }

    fn mark_lost(&mut self, action: &Value) {
        let Some(id) = action.get("toolCallId").and_then(Value::as_str) else {
            return;
        };
        let input = action.get("rawInput").is_some() || action.get("args").is_some();
        if let Some(previous) = self.lost.get_mut(id) {
            *previous |= input;
        } else if self.lost.len() < 1024 {
            self.lost.insert(id.to_owned(), input);
        } else {
            self.loss_overflow = true;
        }
    }

    fn lost_call(&self, request: &Value) -> Option<bool> {
        request
            .get("toolCall")?
            .get("toolCallId")?
            .as_str()
            .and_then(|id| self.lost.get(id).copied())
    }

    fn classifiable(&mut self, request: &Value) -> bool {
        if let Some(call) = request.get("toolCall") {
            self.observe(call);
        }
        !self.loss_overflow
            && self.lost_call(request).is_none()
            && self.complete(request)
            && !self.unsafe_call(request)
    }

    fn update(&mut self, value: &Value) {
        self.observe(value);
        let Some(id) = value.get("toolCallId").and_then(Value::as_str) else {
            return;
        };
        if id.is_empty() || id.len() > 256 || id.chars().any(char::is_control) {
            return;
        }
        let mut action = self
            .entries
            .iter()
            .find(|item| item["toolCallId"] == id)
            .cloned()
            .unwrap_or_else(|| json!({"toolCallId":id}));
        for key in ["title", "kind", "rawInput", "args", "locations", "content"] {
            if let Some(field) = value.get(key) {
                action[key] = field.clone();
            }
        }
        self.entries.retain(|item| item["toolCallId"] != id);
        if permissions::display_action(&action)
            .is_none_or(|(details, _)| details.len() > permissions::MAX_ACTION_BYTES)
        {
            self.mark_lost(&action);
            return;
        }
        if self.entries.len() == 32
            && let Some(evicted) = self.entries.pop_front()
        {
            self.mark_lost(&evicted);
        }
        self.entries.push_back(action);
    }

    fn merge(&self, request: &mut Value) {
        let Some(call) = request.get_mut("toolCall").and_then(Value::as_object_mut) else {
            return;
        };
        let Some(id) = call.get("toolCallId").and_then(Value::as_str) else {
            return;
        };
        let Some(cached) = self
            .entries
            .iter()
            .find(|item| item["toolCallId"] == id)
            .and_then(Value::as_object)
        else {
            return;
        };
        for (key, value) in cached {
            call.entry(key.clone()).or_insert_with(|| value.clone());
        }
    }
}

struct Pending {
    rpc_id: Value,
    id: Uuid,
    receiver: oneshot::Receiver<bool>,
    allow: String,
    reject: String,
    deadline: Instant,
    action: Value,
}

fn action_changed(action: &Value, update: &Value) -> bool {
    action.get("toolCallId") == update.get("toolCallId")
        && ["rawInput", "args", "locations", "content", "title", "kind"]
            .iter()
            .any(|key| {
                update
                    .get(*key)
                    .is_some_and(|value| action.get(*key) != Some(value))
            })
}

async fn send(client: &mut acp::Client, value: &Value, grace: Option<Instant>) -> Result<()> {
    match grace {
        Some(end) if Instant::now() >= end => Err(anyhow!("cancellation write timed out")),
        Some(end) => tokio::time::timeout_at(end, client.send(value))
            .await
            .map_err(|_| anyhow!("cancellation write timed out"))?,
        None => client.send(value).await,
    }
}

fn cancelled(id: &Value) -> Value {
    json!({"jsonrpc":"2.0","id":id,"result":{"outcome":{"outcome":"cancelled"}}})
}

fn selected(id: &Value, option: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"result":{"outcome":{"outcome":"selected","optionId":option}}})
}

fn bounded(value: Option<&Value>, max: usize) -> Option<String> {
    let text = value?.as_str()?;
    if text.is_empty() || text.chars().any(char::is_control) || text.chars().count() > max {
        return None;
    }
    Some(text.to_owned())
}

fn rejection(request: &Value) -> Option<String> {
    permissions::options(request)
        .ok()?
        .reject
        .map(str::to_owned)
}

fn resolved(task: &hub::Task, outcome: PermissionOutcome, reason: Reason, received: Instant) {
    task.append_event_at(
        "permission_resolved",
        json!({"outcome": outcome, "reason": reason}),
        received.into_std(),
    );
}

async fn resolve(
    client: &mut acp::Client,
    task: &hub::Task,
    pending: Pending,
    decision: Option<bool>,
    grace: Option<Instant>,
    received: Option<Instant>,
    reason: Reason,
) -> Result<()> {
    task.clear_permission(pending.id);
    let outcome = match decision {
        Some(true) => PermissionOutcome::Allowed,
        Some(false) => PermissionOutcome::Rejected,
        None => PermissionOutcome::Cancelled,
    };
    resolved(task, outcome, reason, received.unwrap_or_else(Instant::now));
    let response = match decision {
        Some(true) => selected(&pending.rpc_id, &pending.allow),
        Some(false) => selected(&pending.rpc_id, &pending.reject),
        None => cancelled(&pending.rpc_id),
    };
    send(client, &response, grace).await
}

const REVIEW_NOTICE: &str = "This is a read-only review turn. Every command, every file change, and every read outside the workspace will be rejected. Use only file reads and searches under the workspace.\n\n";
const REVIEW_CONTINUE: &str = "The previous request was rejected because this is a read-only review turn. Continue the task using only file reads and searches under the workspace, then give your answer.";
const MAX_REVIEW_FOLLOWUPS: usize = 2;

struct PromptState {
    review: bool,
    review_turn: bool,
    rejected_without_reply: bool,
}

pub(super) async fn run(
    client: &mut acp::Client,
    task: &hub::Task,
    session_id: &str,
    message: &str,
    timeout: Duration,
    review: bool,
    review_turn: bool,
) -> Result<Outcome> {
    let cancel = task.cancel_receiver();
    let deadline = Instant::now() + timeout;
    let initial = if review_turn {
        format!("{REVIEW_NOTICE}{message}")
    } else {
        message.to_owned()
    };
    let mut state = PromptState {
        review,
        review_turn,
        rejected_without_reply: false,
    };
    let mut followups = 0;
    let mut prompt = initial.as_str();
    loop {
        let outcome = match run_inner(client, task, session_id, prompt, deadline, &mut state).await
        {
            Err(_) if cancel.borrow().is_some() || Instant::now() >= deadline => {
                return Ok(Outcome {
                    status: "cancellation_unconfirmed",
                    stop_reason: None,
                });
            }
            Err(error) => return Err(error),
            Ok(outcome) => outcome,
        };
        if !review_turn
            || outcome.status != "completed"
            || outcome.stop_reason.as_deref() != Some("end_turn")
            || !state.rejected_without_reply
            || followups >= MAX_REVIEW_FOLLOWUPS
        {
            return Ok(outcome);
        }
        if cancel.borrow().is_some() {
            return Ok(Outcome {
                status: "cancelled",
                stop_reason: None,
            });
        }
        if Instant::now() >= deadline {
            return Ok(Outcome {
                status: "timed_out",
                stop_reason: None,
            });
        }
        followups += 1;
        task.append_event_at("review_continue", json!({}), Instant::now().into_std());
        prompt = REVIEW_CONTINUE;
    }
}

async fn run_inner(
    client: &mut acp::Client,
    task: &hub::Task,
    session_id: &str,
    message: &str,
    deadline: Instant,
    state: &mut PromptState,
) -> Result<Outcome> {
    let mut cancel = task.cancel_receiver();
    if cancel.borrow().is_some() {
        return Ok(Outcome {
            status: "cancelled",
            stop_reason: None,
        });
    }
    if Instant::now() >= deadline {
        return Ok(Outcome {
            status: "timed_out",
            stop_reason: None,
        });
    }
    let prompt_id = client.next_id();
    let frame = json!({"jsonrpc":"2.0","id":prompt_id,"method":"session/prompt","params":{"sessionId":session_id,"prompt":[{"type":"text","text":message}]}});
    tokio::time::timeout_at(deadline, client.send(&frame))
        .await
        .map_err(|_| anyhow!("prompt write timed out"))??;
    let mut grace = None;
    let mut retry = Instant::now();
    let mut timed_out = false;
    let mut pending: Option<Pending> = None;
    let mut received_permission: Option<Instant> = None;
    let mut tools = ToolCache::default();
    let result: Result<Outcome> = async {
    loop {
        let now = Instant::now();
        let requested = *cancel.borrow();
        if grace.is_none() && (requested.is_some() || now >= deadline) {
            let started = requested.map_or(deadline, |at| at.min(deadline));
            timed_out = requested.is_none_or(|at| at > deadline);
            grace = Some(started + Duration::from_secs(5));
            retry = now;
            if let Some(p) = pending.take() {
                resolve(
                    client,
                    task,
                    p,
                    None,
                    grace,
                    None,
                    if timed_out {
                        Reason::Expired
                    } else {
                        Reason::Cancelled
                    },
                )
                .await?;
            }
        }
        if let Some(end) = grace {
            if Instant::now() >= end {
                return Ok(Outcome {
                    status: "cancellation_unconfirmed",
                    stop_reason: None,
                });
            }
            if Instant::now() >= retry {
                tokio::time::timeout_at(end, client.send(&json!({"jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":session_id}}))).await.map_err(|_| anyhow!("cancellation write timed out"))??;
                retry = Instant::now() + Duration::from_millis(250);
            }
        }
        if grace.is_none()
            && pending
                .as_ref()
                .is_some_and(|p| Instant::now() >= p.deadline)
            && let Some(p) = pending.take()
        {
            resolve(client, task, p, Some(false), None, None, Reason::Expired).await?;
        }
        let wake = if let Some(end) = grace {
            end.min(retry)
        } else {
            deadline.min(pending.as_ref().map_or(deadline, |p| p.deadline))
        };
        tokio::select! {
            biased;
            changed = cancel.changed(), if grace.is_none() => { if changed.is_err() { break; } }
            frame = client.next() => {
                let received = frame_received();
                let frame = frame?;
                if let Some(method) = frame.get("method").and_then(Value::as_str) {
                    if method == "session/request_permission" && frame.get("id").is_some() && frame.get("params").and_then(|p| p.get("sessionId")).and_then(Value::as_str) == Some(session_id) {
                        received_permission = Some(received);
                    }
                    let requested = *cancel.borrow();
                    if grace.is_none() && (requested.is_some() || Instant::now() >= deadline) {
                        let started = requested.map_or(deadline, |at| at.min(deadline));
                        timed_out = requested.is_none_or(|at| at > deadline);
                        grace = Some(started + Duration::from_secs(5));
                        retry = Instant::now();
                        if let Some(p) = pending.take() { resolve(client, task, p, None, grace, Some(received), if timed_out { Reason::Expired } else { Reason::Cancelled }).await?; }
                    }
                    if let Some(id) = frame.get("id") {
                        if method != "session/request_permission" {
                            send(client, &json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Method not found"}}), grace).await?;
                        } else {
                            let permission_deadline = received + Duration::from_secs(60);
                            let mut request = frame.get("params").cloned().unwrap_or(Value::Null);
                            if request.get("sessionId").and_then(Value::as_str) != Some(session_id) {
                                send(client, &cancelled(id), grace).await?;
                                continue;
                            }
                            if grace.is_some() || cancel.borrow().is_some() || Instant::now() >= deadline {
                                received_permission = None; resolved(task, PermissionOutcome::Cancelled, if timed_out || (cancel.borrow().is_none() && Instant::now() >= deadline) { Reason::Expired } else { Reason::Cancelled }, received);
                                send(client, &cancelled(id), grace).await?;
                                continue;
                            }
                            if state.review_turn {
                                let option = rejection(&request);
                                received_permission = None; resolved(task, if option.is_some() { PermissionOutcome::Rejected } else { PermissionOutcome::Cancelled }, Reason::ReviewTurn, received);
                                state.rejected_without_reply = true;
                                let response = option.map_or_else(|| cancelled(id), |option| selected(id, &option));
                                send(client, &response, grace).await?;
                                continue;
                            }
                            if let Some(call) = request.get("toolCall") { tools.observe(call); }
                            let complete = tools.complete(&request);
                            let unsafe_call = tools.unsafe_call(&request);
                            let lost = tools.lost_call(&request);
                            let oversized = lost == Some(true);
                            if pending.as_ref().is_some_and(|p| tools.unclassifiable || p.action.get("toolCallId").and_then(Value::as_str).is_some_and(|id| tools.flagged.contains(id)))
                                && let Some(p) = pending.take() { resolve(client, task, p, Some(false), grace, Some(received), Reason::ActionChanged).await?; }
                            tools.merge(&mut request);
                            let call = request.get("toolCall");
                            let valid_id = call.and_then(|c| c.get("toolCallId")).and_then(Value::as_str).is_some_and(|id| !id.is_empty() && id.len() <= 256 && !id.chars().any(char::is_control));
                            let reason = if !valid_id { Some(Reason::UnknownTool) }
                                else if permissions::options(&request).is_err() { Some(Reason::InvalidOptions) }
                                else if permissions::allow_once(&request).is_none() { Some(Reason::NoAllowOption) }
                                else if tools.loss_overflow || lost == Some(false) || (!complete && (!oversized || !tools.consistent(&request))) { Some(Reason::MissingDetails) }
                                else if unsafe_call { Some(Reason::SandboxBypass) }
                                else if oversized || permissions::display_action(&request["toolCall"]).is_none_or(|(details, _)| details.len() > permissions::MAX_ACTION_BYTES) { Some(Reason::TooLarge) }
                                else { None };
                            if let Some(reason) = reason {
                                let option = rejection(&request);
                                received_permission = None; resolved(task, if option.is_some() { PermissionOutcome::Rejected } else { PermissionOutcome::Cancelled }, reason, received);
                                let response = option.map_or_else(|| cancelled(id), |option| selected(id, &option));
                                send(client, &response, grace).await?;
                                continue;
                            }
                            if !state.review {
                                received_permission = None; resolved(task, PermissionOutcome::Allowed, Reason::Automatic, received);
                                let response = permissions::allow_once(&request).map_or_else(|| cancelled(id), |option| selected(id, option));
                                send(client, &response, grace).await?;
                                continue;
                            }
                            let approval = permissions::prepare(&request).and_then(|approval| {
                                if pending.is_some() { Err(Reason::Busy) } else { Ok(approval) }
                            });
                            match approval {
                                Ok(approval) => match task.open_permission(approval.details, permission_deadline) {
                                    Ok((permission_id, receiver)) => {
                                        task.append_event_at("permission_waiting", json!({}), received.into_std());
                                        received_permission = None;
                                        pending = Some(Pending { rpc_id:id.clone(), id:permission_id, receiver, allow:approval.allow, reject:approval.reject, deadline:permission_deadline, action:request["toolCall"].clone() });
                                    }
                                    Err(reason) => {
                                        let cancelled_request = reason == Reason::Cancelled;
                                        received_permission = None; resolved(task, if cancelled_request { PermissionOutcome::Cancelled } else { PermissionOutcome::Rejected }, reason, received);
                                        let response = if cancelled_request { cancelled(id) } else { selected(id, &approval.reject) };
                                        send(client, &response, grace).await?;
                                    }
                                },
                                Err(reason) => {
                                    let option = rejection(&request);
                                    received_permission = None; resolved(task, if option.is_some() { PermissionOutcome::Rejected } else { PermissionOutcome::Cancelled }, reason, received);
                                    let response = option.map_or_else(|| cancelled(id), |option| selected(id, &option));
                                    send(client, &response, grace).await?;
                                }
                            }
                        }

                    } else if method == "session/update" {
                        let params = &frame["params"];
                        if params.get("sessionId").and_then(Value::as_str) != Some(session_id) { continue; }
                        let update = &params["update"];
                        match update.get("sessionUpdate").and_then(Value::as_str) {
                            Some("agent_message_chunk") => {
                                if update["content"]["type"] == "text"
                                    && let Some(text) = update["content"].get("text").and_then(Value::as_str) {
                                        if !text.is_empty() { state.rejected_without_reply = false; }
                                        let mut chunk = String::new();
                                        for ch in text.chars() {
                                            if chunk.len() + ch.len_utf8() > 8192 { task.append_event_at("agent_message_chunk", json!({"text":chunk}), received.into_std()); chunk = String::new(); }
                                            chunk.push(ch);
                                        }
                                        if !chunk.is_empty() { task.append_event_at("agent_message_chunk", json!({"text":chunk}), received.into_std()); }
                                    }
                            }
                            Some("tool_call" | "tool_call_update") => {
                                let mut reply = Ok(());
                                if pending.as_ref().is_some_and(|p| action_changed(&p.action, update))
                                    && let Some(p) = pending.take() { reply = resolve(client, task, p, Some(false), grace, Some(received), Reason::ActionChanged).await; }
                                if reply.is_ok() {
                                    tools.update(update);
                                    if pending.as_ref().is_some_and(|p| tools.loss_overflow || tools.lost_call(&json!({"toolCall":p.action})).is_some() || tools.unclassifiable || p.action.get("toolCallId").and_then(Value::as_str).is_some_and(|id| tools.flagged.contains(id)))
                                        && let Some(p) = pending.take() { reply = resolve(client, task, p, Some(false), grace, Some(received), Reason::ActionChanged).await; }
                                }
                                if let Some(id) = bounded(update.get("toolCallId"), 256) {
                                    let title = update.get("title").and_then(Value::as_str).filter(|text| !text.is_empty() && text.chars().count() <= 256).map(str::to_owned);
                                    let status = bounded(update.get("status"), 64);
                                    let kind = update.get("sessionUpdate").and_then(Value::as_str).unwrap_or("tool_call");
                                    task.append_event_at(kind, json!({"tool_call_id":id,"title":title,"status":status}), received.into_std());
                                }
                                reply?;
                            }
                            _ => {}
                        }
                    }
                    continue;
                }
                if frame.get("id").and_then(Value::as_u64) != Some(prompt_id) { continue; }
                if let Some(p) = pending.take() { let _ = resolve(client, task, p, None, grace, Some(received), Reason::Cancelled).await; }
                if let Some(error) = frame.get("error") {
                    return Err(acp::AcpError { id: prompt_id, code: error.get("code").and_then(Value::as_i64).unwrap_or(-32603) }.into());
                }
                let reason = bounded(frame.get("result").and_then(|r| r.get("stopReason")), 128).ok_or_else(|| anyhow!("invalid ACP prompt result"))?;
                let status = if reason == "cancelled" { if timed_out { "timed_out" } else { "cancelled" } } else { "completed" };
                return Ok(Outcome { status, stop_reason:Some(reason) });
            }
            decision = async { match pending.as_mut() { Some(p) => (&mut p.receiver).await.ok(), None => std::future::pending().await } }, if pending.is_some() => {
                if let Some(p) = pending.take() {
                    let requested = *cancel.borrow();
                    let (answer, reason) = if requested.is_some_and(|at| at <= deadline) { (None, Reason::Cancelled) } else if Instant::now() >= deadline { (None, Reason::Expired) } else if requested.is_some() { (None, Reason::Cancelled) } else if Instant::now() >= p.deadline { (Some(false), Reason::Expired) } else if !tools.classifiable(&json!({"toolCall":p.action})) { (Some(false), Reason::ActionChanged) } else if let Some(decision) = decision { (Some(decision), Reason::User) } else { (None, Reason::Cancelled) };
                    resolve(client, task, p, answer, grace, None, reason).await?;
                }
            }
            _ = tokio::time::sleep_until(wake) => {}
        }
    }
    Err(anyhow!("cancellation channel closed"))
    }.await;
    if let Some(received) = received_permission.take() {
        resolved(
            task,
            PermissionOutcome::Cancelled,
            Reason::Cancelled,
            received,
        );
    }
    if let Some(p) = pending.take() {
        task.clear_permission(p.id);
        resolved(
            task,
            PermissionOutcome::Cancelled,
            Reason::Cancelled,
            Instant::now(),
        );
    }
    result
}

#[cfg(test)]
#[path = "turn_cache_tests.rs"]
mod cache_tests;
#[cfg(test)]
#[path = "turn_clock_tests.rs"]
mod clock_tests;
#[cfg(test)]
#[path = "turn_reason_tests.rs"]
mod reason_tests;
#[cfg(test)]
#[path = "turn_review_tests.rs"]
mod review_tests;

#[cfg(test)]
#[path = "turn_tests.rs"]
mod tests;
