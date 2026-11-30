use super::{acp, hub, permissions};
use anyhow::{Result, anyhow};
use serde_json::{Value, json};
use std::{
    collections::{HashSet, VecDeque},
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
}

fn bypass_input(input: &Value) -> bool {
    let mut pending = vec![input];
    while let Some(value) = pending.pop() {
        match value {
            Value::Object(object) => {
                if object
                    .get("BypassSandbox")
                    .is_some_and(|value| value != &Value::Bool(false))
                {
                    return true;
                }
                pending.extend(object.values());
            }
            Value::Array(values) => pending.extend(values),
            _ => (),
        }
    }
    false
}

impl ToolCache {
    fn observe(&mut self, call: &Value) {
        if !call.get("rawInput").is_some_and(bypass_input) {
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

    fn classifiable(&mut self, request: &Value) -> bool {
        let Some(call) = request.get("toolCall").filter(|call| call.is_object()) else {
            return false;
        };
        self.observe(call);
        let Some(id) = call
            .get("toolCallId")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty() && id.len() <= 256 && !id.chars().any(char::is_control))
        else {
            return false;
        };
        if self.unclassifiable
            || self.flagged.contains(id)
            || request
                .get("toolCallId")
                .is_some_and(|outer| outer.as_str() != Some(id))
        {
            return false;
        }
        let own = call.get("rawInput");
        let cached = self
            .entries
            .iter()
            .find(|item| item["toolCallId"] == id)
            .and_then(|item| item.get("rawInput"));
        if own.is_some_and(|v| !v.is_object())
            || cached.is_some_and(|v| !v.is_object())
            || own.zip(cached).is_some_and(|(a, b)| a != b)
        {
            return false;
        }
        own.or(cached).is_some()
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
        for key in ["title", "kind", "rawInput", "locations"] {
            if let Some(field) = value.get(key) {
                action[key] = field.clone();
            }
        }
        self.entries.retain(|item| item["toolCallId"] != id);
        if serde_json::to_string(&action).map_or(true, |s| s.chars().count() > 512) {
            return;
        }
        if self.entries.len() == 32 {
            self.entries.pop_front();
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
        && ["rawInput", "locations", "title", "kind"]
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
    permissions::options(request)?.reject.map(str::to_owned)
}

async fn resolve(
    client: &mut acp::Client,
    task: &hub::Task,
    pending: Pending,
    decision: Option<bool>,
    grace: Option<Instant>,
    received: Option<Instant>,
) -> Result<()> {
    task.clear_permission(pending.id);
    task.append_event_at(
        "permission_resolved",
        json!({}),
        received.unwrap_or_else(Instant::now).into_std(),
    );
    let response = match decision {
        Some(true) => selected(&pending.rpc_id, &pending.allow),
        Some(false) => selected(&pending.rpc_id, &pending.reject),
        None => cancelled(&pending.rpc_id),
    };
    send(client, &response, grace).await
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
    let start = Instant::now();
    match run_inner(
        client,
        task,
        session_id,
        message,
        timeout,
        review,
        review_turn,
    )
    .await
    {
        Err(_) if cancel.borrow().is_some() || Instant::now().duration_since(start) >= timeout => {
            Ok(Outcome {
                status: "cancellation_unconfirmed",
                stop_reason: None,
            })
        }
        result => result,
    }
}

async fn run_inner(
    client: &mut acp::Client,
    task: &hub::Task,
    session_id: &str,
    message: &str,
    timeout: Duration,
    review: bool,
    review_turn: bool,
) -> Result<Outcome> {
    let mut cancel = task.cancel_receiver();
    if cancel.borrow().is_some() {
        return Ok(Outcome {
            status: "cancelled",
            stop_reason: None,
        });
    }
    let prompt_id = client.next_id();
    client.send(&json!({"jsonrpc":"2.0","id":prompt_id,"method":"session/prompt","params":{"sessionId":session_id,"prompt":[{"type":"text","text":message}]}})).await?;
    let deadline = Instant::now() + timeout;
    let mut grace = None;
    let mut retry = Instant::now();
    let mut timed_out = false;
    let mut pending: Option<Pending> = None;
    let mut tools = ToolCache::default();
    loop {
        let now = Instant::now();
        let requested = *cancel.borrow();
        if grace.is_none() && (requested.is_some() || now >= deadline) {
            let started = requested.map_or(deadline, |at| at.min(deadline));
            timed_out = requested.is_none_or(|at| at > deadline);
            grace = Some(started + Duration::from_secs(5));
            retry = now;
            if let Some(p) = pending.take() {
                resolve(client, task, p, None, grace, None).await?;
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
            resolve(client, task, p, Some(false), None, None).await?;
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
                    let requested = *cancel.borrow();
                    if grace.is_none() && (requested.is_some() || Instant::now() >= deadline) {
                        let started = requested.map_or(deadline, |at| at.min(deadline));
                        timed_out = requested.is_none_or(|at| at > deadline);
                        grace = Some(started + Duration::from_secs(5));
                        retry = Instant::now();
                        if let Some(p) = pending.take() { resolve(client, task, p, None, grace, Some(received)).await?; }
                    }
                    if let Some(id) = frame.get("id") {
                        if method != "session/request_permission" {
                            send(client, &json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Method not found"}}), grace).await?;
                        } else if grace.is_some() || cancel.borrow().is_some() || Instant::now() >= deadline {
                            send(client, &cancelled(id), grace).await?;
                        } else {
                            let permission_deadline = received + Duration::from_secs(60);
                            let mut request = frame.get("params").cloned().unwrap_or(Value::Null);
                            if request.get("sessionId").and_then(Value::as_str) != Some(session_id) {
                                send(client, &cancelled(id), grace).await?;
                                continue;
                            }
                            if review_turn {
                                task.append_event_at("permission_resolved", json!({}), received.into_std());
                                let response = rejection(&request).map_or_else(|| cancelled(id), |option| selected(id, &option));
                                send(client, &response, grace).await?;
                                continue;
                            }
                            let classifiable = tools.classifiable(&request);
                            if pending.as_ref().is_some_and(|p| tools.unclassifiable || p.action.get("toolCallId").and_then(Value::as_str).is_some_and(|id| tools.flagged.contains(id)))
                                && let Some(p) = pending.take() { resolve(client, task, p, Some(false), grace, Some(received)).await?; }
                            tools.merge(&mut request);
                            if !classifiable || permissions::allow_once(&request).is_none() {
                                task.append_event_at("permission_resolved", json!({}), received.into_std());
                                let response = rejection(&request).map_or_else(|| cancelled(id), |option| selected(id, &option));
                                send(client, &response, grace).await?;
                                continue;
                            }
                            if !review {
                                task.append_event_at("permission_resolved", json!({}), received.into_std());
                                let response = permissions::allow_once(&request).map_or_else(|| cancelled(id), |option| selected(id, option));
                                send(client, &response, grace).await?;
                                continue;
                            }
                            if let Some(approval) = permissions::prepare(&request).filter(|_| pending.is_none() && rejection(&request).is_some()) {
                                if let Some((permission_id, receiver)) = task.open_permission(approval.details, permission_deadline) {
                                    task.append_event_at("permission_waiting", json!({}), received.into_std());
                                    pending = Some(Pending { rpc_id:id.clone(), id:permission_id, receiver, allow:approval.allow, reject:approval.reject, deadline:permission_deadline, action:request["toolCall"].clone() });
                                } else {
                                    task.append_event_at("permission_resolved", json!({}), received.into_std());
                                    send(client, &selected(id, &approval.reject), grace).await?;
                                }
                            } else if let Some(option) = rejection(&request) {
                                task.append_event_at("permission_resolved", json!({}), received.into_std());
                                send(client, &selected(id, &option), grace).await?;
                            } else {
                                task.append_event_at("permission_resolved", json!({}), received.into_std());
                                send(client, &cancelled(id), grace).await?;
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
                                        let mut chunk = String::new();
                                        for ch in text.chars() {
                                            if chunk.len() + ch.len_utf8() > 8192 { task.append_event_at("agent_message_chunk", json!({"text":chunk}), received.into_std()); chunk = String::new(); }
                                            chunk.push(ch);
                                        }
                                        if !chunk.is_empty() { task.append_event_at("agent_message_chunk", json!({"text":chunk}), received.into_std()); }
                                    }
                            }
                            Some("tool_call" | "tool_call_update") => {
                                if pending.as_ref().is_some_and(|p| action_changed(&p.action, update))
                                    && let Some(p) = pending.take() { resolve(client, task, p, Some(false), grace, Some(received)).await?; }
                                tools.update(update);
                                if pending.as_ref().is_some_and(|p| tools.unclassifiable || p.action.get("toolCallId").and_then(Value::as_str).is_some_and(|id| tools.flagged.contains(id)))
                                    && let Some(p) = pending.take() { resolve(client, task, p, Some(false), grace, Some(received)).await?; }
                                if let Some(id) = bounded(update.get("toolCallId"), 256) {
                                    let title = update.get("title").and_then(Value::as_str).filter(|text| !text.is_empty() && text.chars().count() <= 256).map(str::to_owned);
                                    let status = bounded(update.get("status"), 64);
                                    let kind = update.get("sessionUpdate").and_then(Value::as_str).unwrap_or("tool_call");
                                    task.append_event_at(kind, json!({"tool_call_id":id,"title":title,"status":status}), received.into_std());
                                }
                            }
                            _ => {}
                        }
                    }
                    continue;
                }
                if frame.get("id").and_then(Value::as_u64) != Some(prompt_id) { continue; }
                if let Some(p) = pending.take() { let _ = resolve(client, task, p, None, grace, Some(received)).await; }
                if let Some(error) = frame.get("error") {
                    return Err(acp::AcpError { id: prompt_id, code: error.get("code").and_then(Value::as_i64).unwrap_or(-32603) }.into());
                }
                let reason = bounded(frame.get("result").and_then(|r| r.get("stopReason")), 128).ok_or_else(|| anyhow!("invalid ACP prompt result"))?;
                let status = if reason == "cancelled" { if timed_out { "timed_out" } else { "cancelled" } } else { "completed" };
                return Ok(Outcome { status, stop_reason:Some(reason) });
            }
            decision = async { match pending.as_mut() { Some(p) => (&mut p.receiver).await.ok(), None => std::future::pending().await } }, if pending.is_some() => {
                if let Some(p) = pending.take() { let answer = if cancel.borrow().is_some() || Instant::now() >= deadline { None } else if Instant::now() >= p.deadline || !tools.classifiable(&json!({"toolCall":p.action})) { Some(false) } else { Some(decision.unwrap_or(false)) }; resolve(client, task, p, answer, grace, None).await?; }
            }
            _ = tokio::time::sleep_until(wake) => {}
        }
    }
    Err(anyhow!("cancellation channel closed"))
}

#[cfg(test)]
#[path = "turn_clock_tests.rs"]
mod clock_tests;
#[cfg(test)]
#[path = "turn_review_tests.rs"]
mod review_tests;

#[cfg(test)]
#[path = "turn_tests.rs"]
mod tests;
