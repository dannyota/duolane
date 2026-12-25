use super::{
    acp, hub, permissions,
    review_outcome::{ReviewEvent, ReviewFacts, ReviewRaw, expired_at, resolve_turn},
    review_roots,
    review_tracker::Answer,
};
#[path = "quota_notice.rs"]
pub(super) mod quota_candidate;
#[path = "tool_cache.rs"]
mod tool_cache;
use anyhow::{Result, anyhow};
use permissions::{Outcome as PermissionOutcome, Reason};
use serde_json::{Value, json};
use std::{path::PathBuf, time::Duration};
use tokio::{sync::oneshot, time::Instant};
use tool_cache::ToolCache;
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
    pub(super) quota_candidate: Option<(
        quota_candidate::Candidate,
        (time::OffsetDateTime, Instant),
        Option<Instant>,
    )>,
    pub(super) status: &'static str,
    pub(super) stop_reason: Option<String>,
    pub(super) deadline: Option<Instant>,
    pub(super) raw: ReviewRaw,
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

const REVIEW_RULES: &str = "This is a read-only review turn. Call only the native read_file tool, in the workspace and in verified linked worktrees. Use resolved absolute paths with no symbolic link components. Directory reads fail. Do not run commands, search the workspace or the web, edit files, ask questions, or use subagents, workflows, tasks, timers, or MCP tools: any other tool call is denied or ends the review without a result. Base your answer on the files you can read.";
const MAX_REVIEW_FOLLOWUPS: usize = 2;

fn review_prompt(message: &str) -> String {
    format!("{REVIEW_RULES}\n\n{message}")
}

fn review_continue() -> String {
    format!("The review policy rejected the previous request. {REVIEW_RULES}")
}

struct PromptState {
    review: bool,
    review_turn: bool,
    rejected_without_reply: bool,
    review_roots: Option<Vec<PathBuf>>,
    tools: ToolCache,
}

impl Outcome {
    fn with_raw(
        status: &'static str,
        stop_reason: Option<String>,
        raw: ReviewRaw,
        deadline: Option<Instant>,
    ) -> Self {
        Self {
            status,
            stop_reason,
            quota_candidate: None,
            deadline,
            raw,
        }
    }
}

async fn sleep_until_opt(deadline: Option<Instant>) {
    match deadline {
        Some(end) => tokio::time::sleep_until(end).await,
        None => std::future::pending().await,
    }
}

pub(super) async fn run(
    client: &mut acp::Client,
    task: &hub::Task,
    session_id: &str,
    message: &str,
    timeout: impl Into<Option<Duration>>,
    review: bool,
    review_turn: bool,
) -> Result<Outcome> {
    let cancel = task.cancel_receiver();
    let deadline = timeout
        .into()
        .map(|timeout| {
            Instant::now()
                .checked_add(timeout)
                .ok_or_else(|| anyhow!("turn timeout is too large"))
        })
        .transpose()?;
    let mut prompt = if review_turn {
        review_prompt(message)
    } else {
        message.to_owned()
    };
    let mut state = PromptState {
        review,
        review_turn,
        rejected_without_reply: false,
        review_roots: None,
        tools: ToolCache::default(),
    };
    let mut followups = 0;
    loop {
        let mut prompt_sent = false;
        let result = run_inner(
            client,
            task,
            session_id,
            &prompt,
            deadline,
            &mut state,
            &mut prompt_sent,
        )
        .await;
        client.end_prompt();
        if !review_turn {
            return match result {
                Err(_) if cancel.borrow().is_some() || expired_at(deadline).is_some() => {
                    Ok(Outcome::with_raw(
                        "cancellation_unconfirmed",
                        None,
                        ReviewRaw::Unconfirmed,
                        deadline,
                    ))
                }
                other => other,
            };
        }
        let facts = ReviewFacts {
            violation: client.violation().map(|v| v.at),
            cancelled: *cancel.borrow(),
            turn_timed_out: expired_at(deadline),
            setup_timed_out: None,
        };
        let (raw, mut quota_candidate) = match result {
            Ok(outcome) => (outcome.raw, outcome.quota_candidate),
            Err(_)
                if prompt_sent && (cancel.borrow().is_some() || expired_at(deadline).is_some()) =>
            {
                (ReviewRaw::Unconfirmed, None)
            }
            Err(error) => (ReviewRaw::Error(hub::Task::safe_error(&error)), None),
        };
        let resolved = resolve_turn(facts, raw.clone(), "");
        if !resolved.keep_quota {
            quota_candidate = None;
        }
        let outcome = Outcome {
            status: resolved.status,
            stop_reason: resolved.stop_reason,
            quota_candidate,
            deadline,
            raw,
        };
        if outcome.status != "completed"
            || outcome.stop_reason.as_deref() != Some("end_turn")
            || outcome.quota_candidate.is_some()
            || !state.rejected_without_reply
            || !client.settled()
            || followups >= MAX_REVIEW_FOLLOWUPS
        {
            return Ok(outcome);
        }
        followups += 1;
        task.append_event_at("review_continue", json!({}), Instant::now().into_std());
        prompt = review_continue();
    }
}

async fn run_inner(
    client: &mut acp::Client,
    task: &hub::Task,
    session_id: &str,
    message: &str,
    deadline: Option<Instant>,
    state: &mut PromptState,
    prompt_sent: &mut bool,
) -> Result<Outcome> {
    let mut cancel = task.cancel_receiver();
    if cancel.borrow().is_some() {
        return Ok(Outcome::with_raw(
            "cancelled",
            None,
            ReviewRaw::Completed(None),
            deadline,
        ));
    }
    if expired_at(deadline).is_some() {
        return Ok(Outcome::with_raw(
            "timed_out",
            None,
            ReviewRaw::Completed(None),
            deadline,
        ));
    }
    if state.review_turn {
        tokio::select! {
            biased;
            _ = cancel.wait_for(Option::is_some) => {
                return Ok(Outcome::with_raw("cancelled", None, ReviewRaw::Completed(None), deadline));
            }
            _ = sleep_until_opt(deadline) => {
                return Ok(Outcome::with_raw("timed_out", None, ReviewRaw::Completed(None), deadline));
            }
            verified = client.verify_review() => verified?,
        }
        if cancel.borrow().is_some() || expired_at(deadline).is_some() {
            return Ok(Outcome::with_raw(
                "timed_out",
                None,
                ReviewRaw::Completed(None),
                deadline,
            ));
        }
    }
    let prompt_id = client.next_id();
    if state.review_turn {
        client.begin_prompt();
    }
    *prompt_sent = true;
    let frame = json!({"jsonrpc":"2.0","id":prompt_id,"method":"session/prompt","params":{"sessionId":session_id,"prompt":[{"type":"text","text":message}]}});
    tokio::select! {
        result = async { match deadline { Some(end) => tokio::time::timeout_at(end, client.send(&frame)).await.map_err(|_| anyhow!("prompt write timed out"))?, None => client.send(&frame).await } } => result?,
        _ = cancel.wait_for(Option::is_some) => return Ok(Outcome::with_raw("cancellation_unconfirmed", None, ReviewRaw::Unconfirmed, deadline)),
    }
    {
        let mut state = task.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.prompt.is_none() {
            state.prompt = Some(message.to_owned());
        }
    }
    let mut grace = None;
    let mut retry = Instant::now();
    let mut timed_out = false;
    let mut pending: Option<Pending> = None;
    let mut received_permission: Option<Instant> = None;
    let mut quota_tail = quota_candidate::Tail::default();
    let result: Result<Outcome> = async {
    loop {
        let now = Instant::now();
        let requested = *cancel.borrow();
        if grace.is_none() && (requested.is_some() || deadline.is_some_and(|end| now >= end)) {
            let started = requested.map_or_else(|| deadline.expect("turn deadline"), |at| deadline.map_or(at, |end| at.min(end)));
            timed_out = deadline.is_some_and(|end| requested.is_none_or(|at| at > end));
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
                return Ok(Outcome::with_raw(
                    "cancellation_unconfirmed",
                    None,
                    ReviewRaw::Unconfirmed,
                    deadline,
                ));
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
            Some(end.min(retry))
        } else {
            match (deadline, pending.as_ref()) {
                (Some(end), Some(p)) => Some(end.min(p.deadline)),
                (Some(end), None) => Some(end),
                (None, Some(p)) => Some(p.deadline),
                (None, None) => None,
            }
        };
        tokio::select! {
            biased;
            changed = cancel.changed(), if grace.is_none() => { if changed.is_err() { break; } }
            frame = client.next() => {
                let received = frame_received();
                let received_wall = time::OffsetDateTime::now_utc();
                let frame = frame?;
                if state.review_turn
                    && (ReviewFacts {
                        violation: client.violation().map(|v| v.at),
                        cancelled: *cancel.borrow(),
                        turn_timed_out: expired_at(deadline),
                        setup_timed_out: None,
                    })
                    .earliest()
                        == Some(ReviewEvent::Violation)
                {
                    return Ok(Outcome::with_raw(
                        "failed",
                        Some("review_policy_violation".to_owned()),
                        ReviewRaw::Completed(None),
                        deadline,
                    ));
                }
                if let Some(method) = frame.get("method").and_then(Value::as_str) {
                    if method == "session/request_permission" && frame.get("id").is_some() && frame.get("params").and_then(|p| p.get("sessionId")).and_then(Value::as_str) == Some(session_id) {
                        received_permission = Some(received);
                    }
                    let requested = *cancel.borrow();
                    if grace.is_none() && (requested.is_some() || expired_at(deadline).is_some()) {
                        let started = requested.map_or_else(|| deadline.expect("turn deadline"), |at| deadline.map_or(at, |end| at.min(end)));
                        timed_out = deadline.is_some_and(|end| requested.is_none_or(|at| at > end));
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
                            if grace.is_some() || cancel.borrow().is_some() || expired_at(deadline).is_some() {
                                received_permission = None; resolved(task, PermissionOutcome::Cancelled, if timed_out || (cancel.borrow().is_none() && expired_at(deadline).is_some()) { Reason::Expired } else { Reason::Cancelled }, received);
                                send(client, &cancelled(id), grace).await?;
                                client.record_answer(request.get("toolCall"), Answer::Cancelled);
                                continue;
                            }
                            if state.review_turn {
                                let verdict = client.request_allowed();
                                let allow = state.tools.review_read_candidate(&mut request).filter(|_| verdict);
                                let decision = if allow.is_some() {
                                    review_roots::evaluate_review_read(&request["toolCall"], &task.workspace, &mut state.review_roots, deadline, &mut cancel).await
                                } else {
                                    review_roots::ReadDecision::Reject
                                };
                                let requested = *cancel.borrow();
                                if matches!(decision, review_roots::ReadDecision::Interrupted) || grace.is_some() || requested.is_some() || expired_at(deadline).is_some() {
                                    if grace.is_none() {
                                        let started = requested.map_or_else(|| deadline.expect("turn deadline"), |at| deadline.map_or(at, |end| at.min(end)));
                                        timed_out = deadline.is_some_and(|end| requested.is_none_or(|at| at > end));
                                        grace = Some(started + Duration::from_secs(5));
                                        retry = Instant::now();
                                    }
                                    received_permission = None; resolved(task, PermissionOutcome::Cancelled, if timed_out || (requested.is_none() && expired_at(deadline).is_some()) { Reason::Expired } else { Reason::Cancelled }, received);
                                    send(client, &cancelled(id), grace).await?;
                                    client.record_answer(request.get("toolCall"), Answer::Cancelled);
                                    continue;
                                }
                                if matches!(decision, review_roots::ReadDecision::Allow) && let Some(option) = allow {
                                    received_permission = None; resolved(task, PermissionOutcome::Allowed, Reason::ReviewRead, received);
                                    send(client, &selected(id, &option), grace).await?;
                                    client.record_answer(request.get("toolCall"), Answer::Grant);
                                    continue;
                                }
                                let option = rejection(&request);
                                received_permission = None; resolved(task, if option.is_some() { PermissionOutcome::Rejected } else { PermissionOutcome::Cancelled }, Reason::ReviewTurn, received);
                                state.rejected_without_reply = true;
                                let answer = if option.is_some() { Answer::Reject } else { Answer::Cancelled };
                                let response = option.map_or_else(|| cancelled(id), |option| selected(id, &option));
                                send(client, &response, grace).await?;
                                client.record_answer(request.get("toolCall"), answer);
                                continue;
                            }
                            if let Some(call) = request.get("toolCall") { state.tools.observe(call); }
                            let complete = state.tools.complete(&request);
                            let unsafe_call = state.tools.unsafe_call(&request);
                            let lost = state.tools.lost_call(&request);
                            let oversized = lost == Some(true);
                            if pending.as_ref().is_some_and(|p| state.tools.unclassifiable || p.action.get("toolCallId").and_then(Value::as_str).is_some_and(|id| state.tools.flagged.contains(id)))
                                && let Some(p) = pending.take() { resolve(client, task, p, Some(false), grace, Some(received), Reason::ActionChanged).await?; }
                            state.tools.merge(&mut request);
                            let call = request.get("toolCall");
                            let valid_id = call.and_then(|c| c.get("toolCallId")).and_then(Value::as_str).is_some_and(|id| !id.is_empty() && id.len() <= 256 && !id.chars().any(char::is_control));
                            let reason = if !valid_id { Some(Reason::UnknownTool) }
                                else if permissions::options(&request).is_err() { Some(Reason::InvalidOptions) }
                                else if permissions::allow_once(&request).is_none() { Some(Reason::NoAllowOption) }
                                else if state.tools.loss_overflow || lost == Some(false) || (!complete && (!oversized || !state.tools.consistent(&request))) { Some(Reason::MissingDetails) }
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
                                        quota_tail.push(text);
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
                                    state.tools.update(update);
                                    if pending.as_ref().is_some_and(|p| state.tools.loss_overflow || state.tools.lost_call(&json!({"toolCall":p.action})).is_some() || state.tools.unclassifiable || p.action.get("toolCallId").and_then(Value::as_str).is_some_and(|id| state.tools.flagged.contains(id)))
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
                            Some("current_mode_update" | "config_option_update" | "available_commands_update" | "usage_update" | "session_info_update") => {}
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
                let raw = if reason == "cancelled" { ReviewRaw::PromptCancelled } else { ReviewRaw::Completed(Some(reason.clone())) };
                let quota_candidate = if reason == "end_turn" && grace.is_none() && cancel.borrow().is_none() && expired_at(deadline).is_none() { quota_tail.candidate().map(|candidate| (candidate, (received_wall, received), deadline)) } else { None };
                return Ok(Outcome { status, stop_reason:Some(reason), quota_candidate, deadline, raw });
            }
            decision = async { match pending.as_mut() { Some(p) => (&mut p.receiver).await.ok(), None => std::future::pending().await } }, if pending.is_some() => {
                if let Some(p) = pending.take() {
                    let requested = *cancel.borrow();
                    let (answer, reason) = if requested.is_some_and(|at| deadline.is_none_or(|end| at <= end)) { (None, Reason::Cancelled) } else if expired_at(deadline).is_some() { (None, Reason::Expired) } else if requested.is_some() { (None, Reason::Cancelled) } else if Instant::now() >= p.deadline { (Some(false), Reason::Expired) } else if !state.tools.classifiable(&json!({"toolCall":p.action})) { (Some(false), Reason::ActionChanged) } else if let Some(decision) = decision { (Some(decision), Reason::User) } else { (None, Reason::Cancelled) };
                    resolve(client, task, p, answer, grace, None, reason).await?;
                }
            }
            _ = sleep_until_opt(wake) => {}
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
#[path = "turn_quota_tests.rs"]
mod quota_tests;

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
#[path = "turn_review_read_tests.rs"]
mod review_read_tests;
#[cfg(test)]
#[path = "turn_review_read_timing_tests.rs"]
mod review_read_timing_tests;
#[cfg(test)]
#[path = "turn_review_tests.rs"]
mod review_tests;
#[cfg(test)]
#[path = "turn_review_tracker_tests.rs"]
mod review_tracker_tests;

#[cfg(test)]
#[path = "turn_tests.rs"]
mod tests;
