use super::*;

impl Hub {
    pub(super) async fn lifecycle(
        &self,
        request: Request,
        permit: Arc<super::super::children::ProcessPermit>,
    ) -> Result<Value> {
        let deadline = self.operation_deadline();
        tokio::time::timeout_at(deadline, self.check_workspace())
            .await
            .map_err(|_| anyhow!("project directory is not responding"))??;
        let review = matches!(
            &request,
            Request::CreateReview | Request::ResumeReview { .. }
        );
        let mut conn = if review {
            self.start_review_connection(deadline, permit, None).await?
        } else {
            self.start_connection(deadline, permit).await?
        };
        let replay = matches!(&request, Request::Load { .. });
        let get_session = matches!(
            &request,
            Request::GetSession { .. } | Request::ResumeReview { .. }
        );
        let mut stopping = self.inner.stopping.subscribe();
        let operation = async {
            conn.initialize().await?;
            match request {
                Request::List { cursor } => {
                    self.check_workspace().await?;
                    let page = conn.list(cursor.as_deref()).await?;
                    self.observe_page(&page);
                    let cached = if cursor.is_none() {
                        self.cached_sessions(&mut conn, &page).await?
                    } else {
                        VecDeque::new()
                    };
                    self.check_workspace().await?;
                    let mut sessions: Vec<Value> = page
                        .sessions
                        .iter()
                        .filter(|s| s.workspace == self.inner.cwd)
                        .map(session_json)
                        .collect();
                    {
                        let state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
                        let remembered = self.records();
                        for id in &cached {
                            if remembered.contains(id) {
                                sessions.push(json!({"session_id":id,"title":null,"workspace":self.inner.cwd,"model":null,"effort":null,"status":null,"last_activity":null,"model_options":[],"effort_options":[]}));
                            }
                        }
                        for session in &mut sessions {
                            if let Some(id) = session.get("session_id").and_then(Value::as_str) {
                                if let Some(task) = state
                                    .order
                                    .iter()
                                    .rev()
                                    .filter_map(|key| state.tasks.get(key))
                                    .find(|task| task.session_id == id)
                                {
                                    let task = task.state.lock().unwrap_or_else(|e| e.into_inner());
                                    session["status"] = json!(task.status);
                                    if let Some(model) = &task.model {
                                        session["model"] = json!(model);
                                    }
                                    if task.model.is_some() || task.effort.is_some() {
                                        session["effort"] = json!(task.effort);
                                    }
                                } else if state.sessions.contains_key(id) {
                                    session["status"] = json!("running");
                                }
                            }
                        }
                    }
                    let value = json!({"sessions":sessions,"next_cursor":page.next_cursor});
                    if serde_json::to_vec(&value)?.len() > 900 * 1024 {
                        bail!("session list exceeds limit");
                    }
                    Ok(value)
                }
                Request::Create | Request::CreateReview => {
                    self.check_workspace().await?;
                    let mut session = conn.create().await?;
                    if review {
                        conn.set_review_mode(&mut session)
                            .await
                            .map_err(|_| anyhow!("review policy unavailable"))?;
                    }
                    self.check_workspace().await?;
                    if !valid(&session.session_id, 256) || session.workspace != self.inner.cwd {
                        bail!("invalid session");
                    }
                    self.record_title(&session);
                    self.snapshot(&session);
                    self.remember(&session.session_id);
                    conn.close(&session.session_id).await;
                    Ok(session_json(&session))
                }
                Request::Load { session_id }
                | Request::Resume { session_id }
                | Request::ResumeReview { session_id }
                | Request::GetSession { session_id } => {
                    let remembered = self.verify(&mut conn, &session_id).await?;
                    self.check_workspace().await?;
                    let mut session = self
                        .restore_checked(&mut conn, &session_id, replay, remembered, deadline)
                        .await?;
                    self.check_workspace().await?;
                    if session.session_id != session_id || session.workspace != self.inner.cwd {
                        bail!("invalid restored session");
                    }
                    if review {
                        conn.set_review_mode(&mut session)
                            .await
                            .map_err(|_| anyhow!("review policy unavailable"))?;
                    }
                    self.record_title(&session);
                    self.snapshot(&session);
                    conn.close(&session_id).await;
                    let mut value = session_json(&session);
                    if get_session {
                        value["busy"] = json!(false);
                    }
                    Ok(value)
                }
                _ => bail!("invalid operation"),
            }
        };
        let result = tokio::select! {
            biased;
            result = tokio::time::timeout_at(deadline, operation) => match result { Ok(value) => value, Err(_) if FS_WAITING.try_with(std::cell::Cell::get).unwrap_or(false) => Err(anyhow!("project directory is not responding")), Err(_) => Err(anyhow!("operation timed out")) },
            _ = stopping.wait_for(|stopped| *stopped) => Err(anyhow!(if FS_WAITING.try_with(std::cell::Cell::get).unwrap_or(false) { "project directory is not responding" } else { "service stopping" })),
        };
        let cleanup = if review {
            conn.client.stop_review(true).await
        } else {
            conn.client.stop().await
        };
        if let Err(error) = cleanup {
            self.begin_shutdown();
            conn.client.reap().await;
            conn.client.finish_review().await;
            return Err(error);
        }
        let cleaned = conn.client.finish_review().await;
        if review && result.is_ok() && conn.client.violation().is_some() {
            bail!("review policy unavailable");
        }
        if !cleaned && result.is_ok() {
            bail!("review profile cleanup failed");
        }
        result
    }
}
