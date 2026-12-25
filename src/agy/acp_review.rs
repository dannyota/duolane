use super::*;

const SETTLED_EXIT_TIMEOUT: Duration = Duration::from_secs(10);
const ABANDONED_EXIT_TIMEOUT: Duration = Duration::from_secs(2);

pub(super) struct ReplayGuard(std::sync::Arc<std::sync::atomic::AtomicBool>);

impl ReplayGuard {
    pub(super) fn start(flag: &std::sync::Arc<std::sync::atomic::AtomicBool>) -> Self {
        flag.store(true, std::sync::atomic::Ordering::SeqCst);
        Self(flag.clone())
    }
}

impl Drop for ReplayGuard {
    fn drop(&mut self) {
        self.0.store(false, std::sync::atomic::Ordering::SeqCst);
    }
}

impl Client {
    #[cfg(test)]
    pub(in crate::agy) fn tracked(mut self) -> Self {
        self.tracker = Some(ReviewTracker::default());
        self
    }

    pub(in crate::agy) fn review_initialize_error(&self, error: anyhow::Error) -> anyhow::Error {
        if self.review.is_some() && error.downcast_ref::<AcpError>().is_none() {
            anyhow!("review policy unavailable")
        } else {
            error
        }
    }

    pub(in crate::agy) fn bind_session(&mut self, id: &str) {
        self.session = Some(id.to_owned());
    }

    pub(in crate::agy) fn confirm_review_mode(&mut self, config: &str) {
        self.mode_config = Some(config.to_owned());
    }

    pub(in crate::agy) fn begin_prompt(&mut self) {
        if let Some(tracker) = self.tracker.as_mut() {
            tracker.begin_prompt();
        }
    }

    pub(in crate::agy) fn end_prompt(&mut self) {
        if let Some(tracker) = self.tracker.as_mut() {
            tracker.end_prompt();
        }
    }

    pub(in crate::agy) fn violation(&self) -> Option<Violation> {
        self.tracker.as_ref()?.violation().cloned()
    }

    pub(super) fn review_violated(&self) -> bool {
        self.tracker
            .as_ref()
            .is_some_and(|tracker| tracker.violation().is_some())
    }

    pub(in crate::agy) fn settled(&self) -> bool {
        self.tracker.as_ref().is_none_or(ReviewTracker::settled)
    }

    pub(in crate::agy) fn request_allowed(&mut self) -> bool {
        self.tracker.is_none() || std::mem::take(&mut self.request_allowed)
    }

    pub(in crate::agy) fn record_answer(&mut self, tool_call: Option<&Value>, answer: Answer) {
        let id = tool_call
            .and_then(|call| call.get("toolCallId"))
            .and_then(Value::as_str);
        if let (Some(tracker), Some(id)) = (self.tracker.as_mut(), id) {
            tracker.record_answer(id, answer);
        }
    }

    pub(super) fn record_cancelled(&mut self, message: &Value) {
        let Some(params) = message.get("params") else {
            return;
        };
        if self
            .session
            .as_deref()
            .is_none_or(|id| params.get("sessionId").and_then(Value::as_str) == Some(id))
        {
            self.record_answer(params.get("toolCall"), Answer::Cancelled);
        }
    }

    pub(super) fn fail_review_stream(&mut self) {
        if self.session.is_some()
            && let Some(tracker) = self.tracker.as_mut()
        {
            tracker.fail_stream();
        }
    }

    pub(super) fn observe_unanswerable(&mut self, message: &Value) {
        if self.replaying.load(std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        let known = self.session.clone();
        let Some(tracker) = self.tracker.as_mut() else {
            return;
        };
        let Some(params) = message.get("params") else {
            if known.is_none() {
                tracker.observe_unanswerable(&Value::Null);
            }
            return;
        };
        if known
            .as_deref()
            .is_none_or(|id| params.get("sessionId").and_then(Value::as_str) == Some(id))
        {
            let call = params.get("toolCall").unwrap_or(&Value::Null);
            tracker.observe_unanswerable(call);
        }
    }

    pub(super) fn observe_frame(&mut self, message: &Value) {
        if self.replaying.load(std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        let stdin_open = self.stdin.is_some();
        let known = self.session.clone();
        let mode_config = self.mode_config.clone();
        let Some(tracker) = self.tracker.as_mut() else {
            return;
        };
        let params = message.get("params").unwrap_or(&Value::Null);
        let related = |params: &Value| {
            known
                .as_deref()
                .is_none_or(|id| params.get("sessionId").and_then(Value::as_str) == Some(id))
        };
        match message.get("method").and_then(Value::as_str) {
            Some("session/update") if related(params) => {
                let update = &params["update"];
                match update.get("sessionUpdate").and_then(Value::as_str) {
                    Some("tool_call" | "tool_call_update") => {
                        if known.is_some() {
                            tracker.observe_update(update);
                        } else {
                            tracker.observe_setup_call(update);
                        }
                    }
                    Some("current_mode_update") if mode_config.is_some() => {
                        let mode = update
                            .get("currentModeId")
                            .and_then(Value::as_str)
                            .unwrap_or("unknown");
                        tracker.observe_mode(mode);
                    }
                    Some("config_option_update") if mode_config.is_some() => {
                        for option in update
                            .get("configOptions")
                            .and_then(Value::as_array)
                            .into_iter()
                            .flatten()
                            .filter(|option| {
                                option.get("category").and_then(Value::as_str) == Some("mode")
                                    || option.get("id").and_then(Value::as_str)
                                        == mode_config.as_deref()
                            })
                        {
                            let mode = option
                                .get("currentValue")
                                .and_then(Value::as_str)
                                .unwrap_or("unknown");
                            tracker.observe_mode(mode);
                        }
                    }
                    _ => {}
                }
            }
            Some("session/request_permission") if message.get("id").is_some() => {
                let call = params.get("toolCall").unwrap_or(&Value::Null);
                if known.is_none() {
                    tracker.observe_setup_call(call);
                    self.request_allowed = false;
                } else if !related(params) {
                    self.request_allowed = false;
                } else if !stdin_open {
                    tracker.observe_unanswerable(call);
                    self.request_allowed = false;
                } else {
                    self.request_allowed = tracker.observe_request(call);
                }
            }
            _ => {}
        }
    }

    pub(in crate::agy) async fn stop_review<F: std::future::Future<Output = ()>>(
        &mut self,
        require_settled: bool,
        interrupt: F,
    ) -> Result<()> {
        self.stdin.take();
        let limit = if require_settled {
            SETTLED_EXIT_TIMEOUT
        } else {
            ABANDONED_EXIT_TIMEOUT
        };
        let deadline = tokio::time::Instant::now() + limit;
        let mut ended = false;
        let mut interrupted = false;
        tokio::pin!(interrupt);
        loop {
            tokio::select! {
                biased;
                _ = &mut interrupt => {
                    interrupted = true;
                    break;
                }
                next = tokio::time::timeout_at(deadline, self.stdout.next()) => match next {
                    Ok(Ok(Some(frame))) if validate_envelope(&frame).is_ok() => {
                        self.observe_frame(&frame);
                        if self.review_violated() {
                            break;
                        }
                    }
                    Ok(Ok(None)) => {
                        ended = true;
                        break;
                    }
                    _ => break,
                },
            }
        }
        if let Some(tracker) = self.tracker.as_mut()
            && require_settled
            && !interrupted
        {
            if ended {
                tracker.finish();
            } else {
                tracker.fail_stream();
            }
        }
        self.kill_and_reap().await
    }
}
