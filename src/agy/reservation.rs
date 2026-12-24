use super::*;

type Completion = (Arc<Task>, &'static str, Option<String>, Option<String>);

pub(in crate::agy) struct Reservation {
    pub(super) permit: Arc<super::super::children::ProcessPermit>,
    pub(super) completion: Arc<Mutex<Option<Completion>>>,
    pub(super) lease: Arc<ReservationLease>,
}
pub(super) struct ReservationLease {
    pub(super) inner: Weak<Inner>,
    pub(super) session: Option<String>,
    pub(super) operation: Option<Arc<super::super::bridge::Operation>>,
    pub(super) completion: Arc<Mutex<Option<Completion>>>,
}
pub(super) struct PendingReservation {
    completion: Arc<Mutex<Option<Completion>>>,
    _lease: Arc<ReservationLease>,
}

impl PendingReservation {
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

impl Reservation {
    pub(super) fn release(self) -> PendingReservation {
        let Self {
            permit,
            completion,
            lease,
        } = self;
        drop(permit);
        PendingReservation {
            completion,
            _lease: lease,
        }
    }
    #[cfg(test)]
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
        let completion = self
            .completion
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some(inner) = self.inner.upgrade() {
            let mut state = inner.state.lock().unwrap_or_else(|e| e.into_inner());
            if let Some((task, status, reason, error)) = completion {
                task.finish(status, reason, error);
            }
            state.active -= 1;
            if let Some(id) = &self.session {
                state.sessions.remove(id);
            }
            drop(state);
            inner.notify.notify_waiters();
        } else if let Some((task, status, reason, error)) = completion {
            task.finish(status, reason, error);
        }
        let _ = &self.operation;
    }
}

use super::super::review_outcome::{ReviewFacts, ReviewRaw, expired_at, resolve_turn};

type QuotaCheck = (
    turn::quota_candidate::Candidate,
    (time::OffsetDateTime, tokio::time::Instant),
    Option<tokio::time::Instant>,
    Option<String>,
);

struct TaskOutcome {
    status: &'static str,
    stop_reason: Option<String>,
    error: Option<String>,
    quota: Option<QuotaCheck>,
}

impl TaskOutcome {
    fn plain(status: &'static str, stop_reason: Option<String>, error: Option<String>) -> Self {
        Self {
            status,
            stop_reason,
            error,
            quota: None,
        }
    }
}

fn fs_waiting() -> bool {
    FS_WAITING.try_with(std::cell::Cell::get).unwrap_or(false)
}

async fn wait_review_stop(
    cancelled: &mut watch::Receiver<Option<tokio::time::Instant>>,
    stopping: &mut watch::Receiver<bool>,
    deadline: Option<tokio::time::Instant>,
) {
    tokio::select! {
        biased;
        _ = cancelled.wait_for(Option::is_some) => {}
        _ = stopping.wait_for(|stopped| *stopped) => {}
        _ = async {
            match deadline {
                Some(end) => tokio::time::sleep_until(end).await,
                None => std::future::pending().await,
            }
        } => {}
    }
}

fn append_violation(task: &Task, violation: &super::super::review_tracker::Violation) {
    let mut fields = json!({"tool_kind": violation.kind});
    if let Some(id) = &violation.id {
        fields["tool_call_id"] = json!(id);
    }
    task.append_event_at("review_policy_violation", fields, std::time::Instant::now());
}

impl Hub {
    pub(super) async fn run_task(
        &self,
        task: Arc<Task>,
        reservation: Reservation,
        turn: TurnInput,
        bridge: Option<super::super::Bridge>,
    ) {
        let cancel_at = || {
            [
                *task.cancel.borrow(),
                bridge.as_ref().and_then(super::super::Bridge::shutdown_at),
                self.inner.shutdown_at.get().copied(),
            ]
            .into_iter()
            .flatten()
            .min()
        };
        let outcome = async {
            let pre_conn_error = |error: anyhow::Error, deadline| {
                if turn.review_turn {
                    let resolved = resolve_turn(
                        ReviewFacts {
                            cancelled: cancel_at(),
                            setup_timed_out: expired_at(Some(deadline)),
                            ..ReviewFacts::default()
                        },
                        ReviewRaw::Error(Task::safe_error(&error)),
                        "project directory is not responding",
                    );
                    TaskOutcome::plain(resolved.status, resolved.stop_reason, resolved.error)
                } else if task.cancel.borrow().is_some() {
                    TaskOutcome::plain("cancelled", None, None)
                } else {
                    TaskOutcome::plain("failed", None, Some(Task::safe_error(&error)))
                }
            };
            if task.cancel.borrow().is_some() || (turn.review_turn && cancel_at().is_some()) {
                return TaskOutcome::plain("cancelled", None, None);
            }
            let deadline = self.operation_deadline();
            let mut initial_cancel = task.cancel_receiver();
            let checked = tokio::select! {
                result = tokio::time::timeout_at(deadline, self.check_workspace()) => result.unwrap_or_else(|_| Err(anyhow!("project directory is not responding"))),
                _ = initial_cancel.wait_for(Option::is_some) => Err(anyhow!("project directory is not responding")),
            };
            if let Err(error) = checked {
                return pre_conn_error(error, deadline);
            }
            let started = tokio::select! {
                result = async {
                    if turn.review_turn {
                        self.start_review_connection(deadline, reservation.permit.clone(), Some(task.clone())).await
                    } else {
                        self.start_connection(deadline, reservation.permit.clone()).await
                    }
                } => result,
                _ = initial_cancel.wait_for(Option::is_some) => Err(anyhow!("project directory is not responding")),
            };
            let mut conn = match started {
                Ok(conn) => conn,
                Err(error) => return pre_conn_error(error, deadline),
            };
            let mut cancelled = task.cancel_receiver();
            let mut stopping = self.inner.stopping.subscribe();
            let setup = async {
                conn.initialize().await?;
                let remembered = self.verify(&mut conn, &task.session_id).await?;
                self.check_workspace().await?;
                let mut session = self
                    .restore_checked(&mut conn, &task.session_id, false, remembered, deadline)
                    .await?;
                self.check_workspace().await?;
                if session.session_id != task.session_id || session.workspace != self.inner.cwd {
                    bail!("invalid restored session");
                }
                self.record_title(&session);
                self.snapshot(&session);
                if let Some(model) = turn.model.as_deref() {
                    conn.set_model(&mut session, model).await?;
                    self.snapshot(&session);
                }
                let applied_effort = if let Some(effort) = turn.effort.as_deref() {
                    let applied = conn.set_effort(&mut session, effort).await?;
                    self.snapshot(&session);
                    Some(applied)
                } else {
                    None
                };
                if turn.review_turn {
                    conn.set_review_mode(&mut session).await.map_err(|_| anyhow!("review policy unavailable"))?;
                }
                verify_turn(&session, turn.model.as_deref(), applied_effort.as_deref())?;
                self.check_workspace().await?;
                self.snapshot(&session);
                Ok::<_, anyhow::Error>((session, applied_effort))
            };
            let setup_result = tokio::select! {
                result = tokio::time::timeout_at(deadline, setup) => result.unwrap_or_else(|_| Err(anyhow!(if fs_waiting() { "project directory is not responding" } else { "session setup timed out" }))),
                _ = cancelled.wait_for(Option::is_some) => Err(anyhow!("session setup cancelled")),
            };
            let setup_timeout_error = if fs_waiting() { "project directory is not responding" } else { "session setup timed out" };
            let setup_timed_out = expired_at(Some(deadline));
            if !turn.review_turn {
                let result = match setup_result {
                    Err(_) if task.cancel.borrow().is_some() => Ok(("cancelled", None, None)),
                    Err(error) => Err(error),
                    Ok(_) if task.cancel.borrow().is_some() => { conn.close(&task.session_id).await; Ok(("cancelled", None, None)) }
                    Ok((session, applied_effort)) => {
                        task.sync_session(&session, turn.effort.as_deref().filter(|requested| Some(*requested) != applied_effort.as_deref()));
                        match turn::run(&mut conn.client, &task, &task.session_id, &turn.message, turn.timeout, self.inner.review, false).await {
                            Ok(outcome) => {
                                if outcome.status != "cancellation_unconfirmed" { conn.close(&task.session_id).await; }
                                Ok((outcome.status, outcome.stop_reason, outcome.quota_candidate.map(|(c, r, d)| (c, r, d, session.model.clone()))))
                            }
                            Err(error) => Err(error),
                        }
                    }
                };
                let cleanup = if matches!(&result, Ok(("cancellation_unconfirmed", _, _))) { conn.client.stop_immediately().await } else { conn.client.stop().await };
                if let Err(error) = cleanup {
                    self.begin_shutdown();
                    conn.client.reap().await;
                    return pre_conn_error(error, deadline);
                }
                return match result {
                    Ok((status, stop_reason, quota)) => TaskOutcome { status, stop_reason, error: None, quota },
                    Err(_) if task.cancel.borrow().is_some() => TaskOutcome::plain("cancelled", None, None),
                    Err(error) => TaskOutcome::plain("failed", None, Some(Task::safe_error(&error))),
                };
            }
            let facts = |violation, turn_deadline| ReviewFacts {
                violation,
                cancelled: cancel_at(),
                turn_timed_out: expired_at(turn_deadline),
                setup_timed_out,
            };
            let (raw, turn_deadline, quota) = match setup_result {
                Err(error) => (ReviewRaw::Error(Task::safe_error(&error)), None, None),
                Ok(_) if facts(conn.client.violation().map(|v| v.at), None).earliest().is_some() => {
                    (ReviewRaw::Completed(None), None, None)
                }
                Ok((session, applied_effort)) => {
                    task.sync_session(&session, turn.effort.as_deref().filter(|requested| Some(*requested) != applied_effort.as_deref()));
                    match turn::run(&mut conn.client, &task, &task.session_id, &turn.message, turn.timeout, self.inner.review, true).await {
                        Ok(outcome) => (
                            outcome.raw,
                            outcome.deadline,
                            outcome.quota_candidate.map(|(c, r, d)| (c, r, d, session.model.clone())),
                        ),
                        Err(error) => (ReviewRaw::Error(Task::safe_error(&error)), None, None),
                    }
                }
            };
            let completed = matches!(raw, ReviewRaw::Completed(Some(_)));
            if completed && facts(conn.client.violation().map(|v| v.at), turn_deadline).earliest().is_none() {
                tokio::select! {
                    biased;
                    _ = wait_review_stop(&mut cancelled, &mut stopping, turn_deadline) => {}
                    _ = conn.close(&task.session_id) => {}
                }
            }
            let cleanup = if matches!(raw, ReviewRaw::Unconfirmed)
                || facts(conn.client.violation().map(|v| v.at), turn_deadline).earliest().is_some()
            {
                conn.client.stop_immediately().await
            } else {
                conn.client
                    .stop_review(completed, wait_review_stop(&mut cancelled, &mut stopping, turn_deadline))
                    .await
            };
            let (raw, final_facts) = if let Err(error) = cleanup {
                let before_shutdown = facts(conn.client.violation().map(|v| v.at), turn_deadline);
                self.begin_shutdown();
                conn.client.reap().await;
                conn.client.finish_review().await;
                let raw = if matches!(raw, ReviewRaw::Unconfirmed) {
                    raw
                } else {
                    ReviewRaw::Error(Task::safe_error(&error))
                };
                (raw, before_shutdown)
            } else {
                conn.client.finish_review().await;
                (raw, facts(conn.client.violation().map(|v| v.at), turn_deadline))
            };
            let violation = conn.client.violation();
            let resolved = resolve_turn(final_facts, raw, setup_timeout_error);
            if resolved.emit_violation
                && let Some(violation) = violation
            {
                append_violation(&task, &violation);
            }
            TaskOutcome {
                status: resolved.status,
                stop_reason: resolved.stop_reason,
                error: resolved.error,
                quota: resolved.keep_quota.then_some(quota).flatten(),
            }
        }
        .await;
        let reservation = reservation.release();
        if let Some((candidate, receipt, deadline, model)) = outcome.quota {
            let (status, reason, quota) = self
                .confirm_quota(bridge.clone(), &task, model, candidate, receipt, deadline)
                .await;
            {
                let mut state = task.state.lock().unwrap_or_else(|e| e.into_inner());
                state.quota = quota;
                state.confirmation_deadline = Some(deadline);
                state.confirmation_bridge = bridge.clone();
            }
            reservation.finish(&task, status, reason, None);
        } else {
            reservation.finish(&task, outcome.status, outcome.stop_reason, outcome.error);
        }
    }
}
