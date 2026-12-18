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

impl Hub {
    pub(super) async fn run_task(
        &self,
        task: Arc<Task>,
        reservation: Reservation,
        turn: TurnInput,
        bridge: Option<super::super::Bridge>,
    ) {
        let result = async {
            if task.cancel.borrow().is_some() {
                return Ok(("cancelled", None, None));
            }
            let deadline = self.operation_deadline();
            let mut initial_cancel = task.cancel_receiver();
            tokio::select! {
                result = tokio::time::timeout_at(deadline, self.check_workspace()) => result.map_err(|_| anyhow!("project directory is not responding"))??,
                _ = initial_cancel.wait_for(Option::is_some) => bail!("project directory is not responding"),
            }
            let mut conn = tokio::select! {
                result = async {
                    if turn.review_turn {
                        self.start_review_connection(deadline, reservation.permit.clone(), Some(task.clone())).await
                    } else {
                        self.start_connection(deadline, reservation.permit.clone()).await
                    }
                } => result?,
                _ = initial_cancel.wait_for(Option::is_some) => bail!("project directory is not responding"),
            };
            let mut cancelled = task.cancel_receiver();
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
            let timed_out = std::cell::Cell::new(false);
            let setup_result = tokio::select! {
                result = tokio::time::timeout_at(deadline, setup) => match result { Ok(result) => result, Err(_) if FS_WAITING.try_with(std::cell::Cell::get).unwrap_or(false) => { timed_out.set(true); Err(anyhow!("project directory is not responding")) }, Err(_) => { timed_out.set(true); Err(anyhow!("session setup timed out")) } },
                _ = cancelled.wait_for(Option::is_some) => Err(anyhow!("session setup cancelled")),
            };
            let result = match setup_result {
                Err(_) if task.cancel.borrow().is_some() => Ok(("cancelled", None, None)),
                Err(error) => Err(error),
                Ok(_) if task.cancel.borrow().is_some() => { conn.close(&task.session_id).await; Ok(("cancelled", None, None)) },
                Ok((session, applied_effort)) => {
                    task.sync_session(&session, turn.effort.as_deref().filter(|requested| Some(*requested) != applied_effort.as_deref()));
                    match turn::run(&mut conn.client, &task, &task.session_id, &turn.message, turn.timeout, self.inner.review, turn.review_turn).await {
                        Ok(outcome) => {
                            if outcome.status != "cancellation_unconfirmed" && conn.client.violation().is_none() { conn.close(&task.session_id).await; }
                            Ok((outcome.status, outcome.stop_reason, outcome.quota_candidate.map(|(candidate, received, deadline)| (candidate, received, deadline, session.model.clone()))))
                        },
                        Err(error) => Err(error),
                    }
                }
            };
            let mut result = result;
            let completed = matches!(&result, Ok(("completed", _, _)));
            let cleanup = if matches!(&result, Ok(("cancellation_unconfirmed", _, _))) || conn.client.violation().is_some() {
                conn.client.stop_immediately().await
            } else if turn.review_turn {
                conn.client.stop_review(completed).await
            } else {
                conn.client.stop().await
            };
            if let Err(error) = cleanup {
                self.begin_shutdown();
                conn.client.reap().await;
                conn.client.finish_review().await;
                return Err(error);
            }
            if turn.review_turn
                && let Some(violation) = conn.client.violation()
            {
                let mut fields = json!({"tool_kind": violation.kind});
                if let Some(id) = &violation.id {
                    fields["tool_call_id"] = json!(id);
                }
                task.append_event_at("review_policy_violation", fields, std::time::Instant::now());
                let setup_failed = result.is_err() && task.cancel.borrow().is_none() && !timed_out.get();
                if completed || setup_failed {
                    result = Ok(("failed", Some("review_policy_violation".to_owned()), None));
                }
            }
            conn.client.finish_review().await;
            result
        }
        .await;
        let reservation = reservation.release();
        match result {
            Ok((_, _, Some((candidate, receipt, deadline, model)))) => {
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
            }
            Ok((status, reason, None)) => reservation.finish(&task, status, reason, None),
            Err(_) if task.cancel.borrow().is_some() => {
                reservation.finish(&task, "cancelled", None, None)
            }
            Err(error) => reservation.finish(&task, "failed", None, Some(Task::safe_error(&error))),
        }
    }
}
