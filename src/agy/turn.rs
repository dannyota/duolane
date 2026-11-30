use super::{acp, hub, permissions};
use anyhow::{Result, anyhow};
use serde_json::{Value, json};
use std::{collections::VecDeque, time::Duration};
use tokio::{sync::oneshot, time::Instant};
use uuid::Uuid;

pub(super) struct Outcome {
    pub(super) status: &'static str,
    pub(super) stop_reason: Option<String>,
}

#[derive(Default)]
struct ToolCache(VecDeque<Value>);

impl ToolCache {
    fn update(&mut self, value: &Value) {
        let Some(id) = value.get("toolCallId").and_then(Value::as_str) else {
            return;
        };
        if id.is_empty() || id.len() > 256 || id.chars().any(char::is_control) {
            return;
        }
        let mut action = self
            .0
            .iter()
            .find(|item| item["toolCallId"] == id)
            .cloned()
            .unwrap_or_else(|| json!({"toolCallId":id}));
        for key in ["title", "kind", "rawInput", "locations"] {
            if let Some(field) = value.get(key) {
                action[key] = field.clone();
            }
        }
        self.0.retain(|item| item["toolCallId"] != id);
        if serde_json::to_string(&action).map_or(true, |s| s.chars().count() > 512) {
            return;
        }
        if self.0.len() == 32 {
            self.0.pop_front();
        }
        self.0.push_back(action);
    }

    fn merge(&self, request: &mut Value) {
        let Some(call) = request.get_mut("toolCall").and_then(Value::as_object_mut) else {
            return;
        };
        let Some(id) = call.get("toolCallId").and_then(Value::as_str) else {
            return;
        };
        let Some(cached) = self
            .0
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
    let options = request.get("options")?.as_array()?;
    let mut found = None;
    let mut ids = std::collections::HashSet::new();
    for option in options {
        let id = bounded(option.get("optionId"), 256)?;
        if !ids.insert(id.clone()) {
            return None;
        }
        if option.get("kind").and_then(Value::as_str) == Some("reject_once")
            && found.replace(id).is_some()
        {
            return None;
        }
    }
    found
}

async fn resolve(
    client: &mut acp::Client,
    task: &hub::Task,
    pending: Pending,
    decision: Option<bool>,
    grace: Option<Instant>,
) -> Result<()> {
    task.clear_permission(pending.id);
    task.append_event("permission_resolved", json!({}));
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
) -> Result<Outcome> {
    let cancel = task.cancel_receiver();
    let start = Instant::now();
    match run_inner(client, task, session_id, message, timeout, review).await {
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
                resolve(client, task, p, None, grace).await?;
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
            resolve(client, task, p, Some(false), None).await?;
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
                let frame = frame?;
                if let Some(method) = frame.get("method").and_then(Value::as_str) {
                    let requested = *cancel.borrow();
                    if grace.is_none() && (requested.is_some() || Instant::now() >= deadline) {
                        let started = requested.map_or(deadline, |at| at.min(deadline));
                        timed_out = requested.is_none_or(|at| at > deadline);
                        grace = Some(started + Duration::from_secs(5));
                        retry = Instant::now();
                        if let Some(p) = pending.take() { resolve(client, task, p, None, grace).await?; }
                    }
                    if let Some(id) = frame.get("id") {
                        if method != "session/request_permission" {
                            send(client, &json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Method not found"}}), grace).await?;
                        } else if grace.is_some() || cancel.borrow().is_some() || Instant::now() >= deadline {
                            send(client, &cancelled(id), grace).await?;
                        } else {
                            let mut request = frame.get("params").cloned().unwrap_or(Value::Null);
                            if request.get("sessionId").and_then(Value::as_str) != Some(session_id) {
                                send(client, &cancelled(id), grace).await?;
                                continue;
                            }
                            if !review {
                                task.append_event("permission_resolved", json!({}));
                                let response = permissions::allow_once(&request).map_or_else(|| cancelled(id), |option| selected(id, option));
                                send(client, &response, grace).await?;
                                continue;
                            }
                            tools.merge(&mut request);
                            if let Some(approval) = permissions::prepare(&request).filter(|_| pending.is_none() && rejection(&request).is_some()) {
                                if let Some((permission_id, receiver)) = task.open_permission(approval.details) {
                                    task.append_event("permission_waiting", json!({}));
                                    pending = Some(Pending { rpc_id:id.clone(), id:permission_id, receiver, allow:approval.allow, reject:approval.reject, deadline:Instant::now()+Duration::from_secs(60), action:request["toolCall"].clone() });
                                } else {
                                    task.append_event("permission_resolved", json!({}));
                                    send(client, &selected(id, &approval.reject), grace).await?;
                                }
                            } else if let Some(option) = rejection(&request) {
                                task.append_event("permission_resolved", json!({}));
                                send(client, &selected(id, &option), grace).await?;
                            } else {
                                task.append_event("permission_resolved", json!({}));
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
                                            if chunk.len() + ch.len_utf8() > 8192 { task.append_event("agent_message_chunk", json!({"text":chunk})); chunk = String::new(); }
                                            chunk.push(ch);
                                        }
                                        if !chunk.is_empty() { task.append_event("agent_message_chunk", json!({"text":chunk})); }
                                    }
                            }
                            Some("tool_call" | "tool_call_update") => {
                                if pending.as_ref().is_some_and(|p| action_changed(&p.action, update))
                                    && let Some(p) = pending.take() { resolve(client, task, p, Some(false), grace).await?; }
                                tools.update(update);
                                if let Some(id) = bounded(update.get("toolCallId"), 256) {
                                    let title = bounded(update.get("title"), 256);
                                    let status = bounded(update.get("status"), 64);
                                    let kind = update.get("sessionUpdate").and_then(Value::as_str).unwrap_or("tool_call");
                                    task.append_event(kind, json!({"tool_call_id":id,"title":title,"status":status}));
                                }
                            }
                            _ => {}
                        }
                    }
                    continue;
                }
                if frame.get("id").and_then(Value::as_u64) != Some(prompt_id) { continue; }
                if let Some(p) = pending.take() { let _ = resolve(client, task, p, None, grace).await; }
                if let Some(error) = frame.get("error") {
                    return Err(acp::AcpError { id: prompt_id, code: error.get("code").and_then(Value::as_i64).unwrap_or(-32603) }.into());
                }
                let reason = bounded(frame.get("result").and_then(|r| r.get("stopReason")), 128).ok_or_else(|| anyhow!("invalid ACP prompt result"))?;
                let status = if reason == "cancelled" { if timed_out { "timed_out" } else { "cancelled" } } else { "completed" };
                return Ok(Outcome { status, stop_reason:Some(reason) });
            }
            decision = async { match pending.as_mut() { Some(p) => (&mut p.receiver).await.ok(), None => std::future::pending().await } }, if pending.is_some() => {
                if let Some(p) = pending.take() { let answer = if cancel.borrow().is_some() || Instant::now() >= deadline { None } else if Instant::now() >= p.deadline { Some(false) } else { Some(decision.unwrap_or(false)) }; resolve(client, task, p, answer, grace).await?; }
            }
            _ = tokio::time::sleep_until(wake) => {}
        }
    }
    Err(anyhow!("cancellation channel closed"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn permission_modes_select_once_or_cancel() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("agy");
        std::fs::write(&program, r##"#!/usr/bin/python3
import json, sys
prompt = json.loads(sys.stdin.readline())
print(json.dumps({'jsonrpc':'2.0','id':42,'method':'session/request_permission','params':{'sessionId':'s','toolCall':{'toolCallId':'c','rawInput':{}},'options':[{'kind':'allow_once','optionId':'yes'},{'kind':'reject_once','optionId':'no'}]}}),flush=True)
answer = json.loads(sys.stdin.readline())['result']['outcome']
print(json.dumps({'jsonrpc':'2.0','id':prompt['id'],'result':{'stopReason':answer.get('optionId',answer['outcome'])}}),flush=True)
"##).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
        for (review, expected) in [(false, "yes"), (true, "no")] {
            let mut client =
                acp::Client::start(&program, &std::fs::File::open(dir.path()).unwrap(), review)
                    .unwrap();
            let task = hub::Task::new("s".into(), false);
            let result = run(
                &mut client,
                &task,
                "s",
                "hello",
                Duration::from_secs(5),
                review,
            )
            .await
            .unwrap();
            assert_eq!(result.stop_reason.as_deref(), Some(expected));
            assert!(
                task.status("id", None).unwrap()["events"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|e| e["kind"] == "permission_resolved")
            );
            client.stop().await.unwrap();
        }
    }

    #[test]
    fn changed_action_invalidates_only_matching_permission() {
        let action = json!({"toolCallId":"one","title":"Read","rawInput":{"path":"a"}});
        assert!(action_changed(
            &action,
            &json!({"toolCallId":"one","rawInput":{"path":"b"}})
        ));
        assert!(!action_changed(
            &action,
            &json!({"toolCallId":"one","status":"completed"})
        ));
        assert!(!action_changed(
            &action,
            &json!({"toolCallId":"other","title":"Write"})
        ));
    }

    #[test]
    fn merges_only_matching_bounded_tool_action() {
        let mut tools = ToolCache::default();
        tools.update(&json!({"toolCallId":"one","title":"Read","rawInput":{"path":"notes.txt"}}));
        let mut request = json!({"toolCall":{"toolCallId":"one"}});
        tools.merge(&mut request);
        assert_eq!(request["toolCall"]["rawInput"]["path"], "notes.txt");
        let mut other = json!({"toolCall":{"toolCallId":"other"}});
        tools.merge(&mut other);
        assert!(other["toolCall"].get("rawInput").is_none());
    }
}
