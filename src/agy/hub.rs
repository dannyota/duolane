pub(super) use super::task::Task;
#[path = "hub_fs.rs"]
mod fs;
#[path = "hub_screen.rs"]
mod screen;
use super::{
    session::{Connection, Session},
    turn,
};
use anyhow::{Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, VecDeque},
    path::PathBuf,
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::sync::{Notify, watch};
use uuid::Uuid;

tokio::task_local! {
    static FS_WAITING: std::cell::Cell<bool>;
}

pub(super) async fn tracked<T>(future: impl std::future::Future<Output = T>) -> T {
    let _ = FS_WAITING.try_with(|waiting| waiting.set(true));
    let result = future.await;
    let _ = FS_WAITING.try_with(|waiting| waiting.set(false));
    result
}

const TASK_LIMIT: usize = 32;
pub(super) const RECORD_LIMIT: usize = 1024;

#[derive(Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    List {
        cursor: Option<String>,
    },
    Create,
    Load {
        session_id: String,
    },
    Resume {
        session_id: String,
    },
    Send {
        session_id: String,
        message: String,
        model: Option<String>,
        timeout_secs: Option<u64>,
    },
    SendReview {
        session_id: String,
        message: String,
        model: Option<String>,
        timeout_secs: Option<u64>,
    },
    Status {
        task_id: String,
        cursor: Option<u64>,
        wait_secs: Option<u64>,
    },
    Cancel {
        task_id: String,
    },
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Activity {
    pub running: u64,
    pub pending_permissions: u64,
    pub completed: u64,
    pub failed: u64,
    pub cancelled: u64,
}

#[derive(Clone, Debug)]
pub struct PendingPermission {
    pub id: Uuid,
    pub details: String,
    pub workspace: PathBuf,
    pub session_id: String,
    pub deadline: std::time::Instant,
}

pub(super) struct State {
    stopping: bool,
    active: usize,
    sessions: HashMap<String, ()>,
    tasks: HashMap<String, Arc<Task>>,
    order: VecDeque<String>,
    titles: VecDeque<(String, String)>,
}
pub(super) struct Inner {
    program: PathBuf,
    pub(super) cwd: PathBuf,
    workspace: std::fs::File,
    workspace_dev: u64,
    workspace_ino: u64,
    pub(super) records: Arc<super::registry::RecordStore>,
    interactive: Arc<std::sync::atomic::AtomicBool>,
    review: bool,
    processes: Arc<AtomicUsize>,
    permissions: Arc<Mutex<super::task::PermissionQueue>>,
    children: Arc<super::children::Children>,
    pub(super) state: Mutex<State>,
    notify: Notify,
    #[cfg(test)]
    check_hook: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
    #[cfg(test)]
    spawn_hook: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
    #[cfg(test)]
    deadline_ms: AtomicUsize,
    pub(super) stopping: watch::Sender<bool>,
}
#[derive(Clone)]
pub struct Hub {
    pub(super) inner: Arc<Inner>,
}
#[path = "reservation.rs"]
mod reservation;
use reservation::{Reservation, ReservationLease};
fn valid(value: &str, max: usize) -> bool {
    !value.is_empty() && value.len() <= max && !value.chars().any(char::is_control)
}
fn session_json(s: &Session) -> Value {
    let title = s
        .title
        .as_ref()
        .filter(|title| !title.chars().any(char::is_control));
    json!({"session_id":s.session_id,"workspace":s.workspace,"model":s.model,"title":title,"status":s.status,"last_activity":s.last_activity,"model_options":s.model_options})
}

impl Hub {
    pub(super) fn new_task(&self, session_id: String) -> Task {
        Task::new_shared_controlled(
            session_id,
            self.inner.interactive.clone(),
            self.inner.permissions.clone(),
            self.inner.cwd.clone(),
        )
    }
    pub fn workspace(&self) -> (&std::path::Path, u64, u64) {
        (
            &self.inner.cwd,
            self.inner.workspace_dev,
            self.inner.workspace_ino,
        )
    }
    #[cfg(test)]
    pub fn new(
        program: PathBuf,
        workspace: super::local::Workspace,
        interactive_permissions: bool,
    ) -> Result<Self> {
        let records = Arc::new(super::registry::RecordStore::default());
        Self::new_shared(
            program,
            workspace,
            records,
            Arc::new(std::sync::atomic::AtomicBool::new(interactive_permissions)),
            true,
            (
                Arc::new(AtomicUsize::new(0)),
                Arc::new(super::children::Children::new()),
            ),
            Arc::new(Mutex::new(super::task::PermissionQueue::default())),
        )
    }
    pub(super) fn new_shared(
        program: PathBuf,
        workspace: super::local::Workspace,
        records: Arc<super::registry::RecordStore>,
        interactive_permissions: Arc<std::sync::atomic::AtomicBool>,
        review: bool,
        process_state: (Arc<AtomicUsize>, Arc<super::children::Children>),
        permissions: Arc<Mutex<super::task::PermissionQueue>>,
    ) -> Result<Self> {
        if workspace.path.to_str().is_none() {
            bail!("workspace must be UTF-8");
        }
        let super::local::Workspace {
            path: cwd,
            directory: workspace,
            dev: workspace_dev,
            ino: workspace_ino,
        } = workspace;
        Ok(Self {
            inner: Arc::new(Inner {
                program,
                cwd,
                workspace,
                workspace_dev,
                workspace_ino,
                records,
                interactive: interactive_permissions,
                review,
                processes: process_state.0,
                permissions,
                children: process_state.1,
                state: Mutex::new(State {
                    stopping: false,
                    active: 0,
                    sessions: HashMap::new(),
                    tasks: HashMap::new(),
                    order: VecDeque::new(),
                    titles: VecDeque::new(),
                }),
                notify: Notify::new(),
                #[cfg(test)]
                check_hook: Mutex::new(None),
                #[cfg(test)]
                spawn_hook: Mutex::new(None),
                #[cfg(test)]
                deadline_ms: AtomicUsize::new(30_000),
                stopping: watch::channel(false).0,
            }),
        })
    }
    #[cfg(test)]
    pub(super) fn reserve(&self, session: Option<&str>) -> Result<Reservation> {
        self.reserve_with_operation(session, None)
    }
    fn reserve_with_operation(
        &self,
        session: Option<&str>,
        operation: Option<Arc<super::bridge::Operation>>,
    ) -> Result<Reservation> {
        let mut state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.stopping {
            bail!("service stopping");
        }
        if let Some(id) = session
            && state.sessions.contains_key(id)
        {
            bail!("session busy");
        }
        self.inner
            .processes
            .try_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                (n < 50).then_some(n + 1)
            })
            .map_err(|_| anyhow!("process limit reached"))?;
        if let Some(id) = session {
            state.sessions.insert(id.into(), ());
        }
        state.active += 1;
        let completion = Arc::new(Mutex::new(None));
        Ok(Reservation {
            completion: completion.clone(),
            permit: Arc::new(super::children::ProcessPermit {
                processes: self.inner.processes.clone(),
                lease: Box::new(ReservationLease {
                    inner: Arc::downgrade(&self.inner),
                    session: session.map(str::to_owned),
                    operation,
                    completion,
                }),
            }),
        })
    }
    #[cfg(test)]
    pub async fn request(&self, request: Request) -> Result<Value> {
        self.request_with_operation(request, None).await
    }
    pub(super) async fn request_with_operation(
        &self,
        request: Request,
        operation: Option<Arc<super::bridge::Operation>>,
    ) -> Result<Value> {
        let review_turn = matches!(&request, Request::SendReview { .. });
        match request {
            Request::Status {
                task_id,
                cursor,
                wait_secs,
            } => {
                let wait = wait_secs.unwrap_or(0);
                if wait > 60 {
                    bail!("invalid request");
                }
                let task = self.find_task(&task_id)?;
                let mut changed = task.changed.subscribe();
                let mut stopping = self.inner.stopping.subscribe();
                let deadline = tokio::time::Instant::now() + Duration::from_secs(wait);
                loop {
                    let status = task.status(&task_id, cursor)?;
                    if wait == 0
                        || status["status"] != "running"
                        || status["next_cursor"]
                            .as_u64()
                            .is_some_and(|next| next > cursor.unwrap_or(0))
                        || *stopping.borrow()
                    {
                        return Ok(status);
                    }
                    tokio::select! {
                        _ = changed.changed() => (),
                        _ = stopping.wait_for(|value| *value) => return task.status(&task_id, cursor),
                        _ = tokio::time::sleep_until(deadline) => return task.status(&task_id, cursor),
                    }
                }
            }
            Request::Cancel { task_id } => {
                let task = self.find_task(&task_id)?;
                task.cancel();
                let status = task
                    .state
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .status
                    .clone();
                Ok(json!({"task_id":task_id,"status":status}))
            }
            Request::Send {
                session_id,
                message,
                model,
                timeout_secs,
            }
            | Request::SendReview {
                session_id,
                message,
                model,
                timeout_secs,
            } => {
                if !valid(&session_id, 256)
                    || message.is_empty()
                    || message.len() > 64 * 1024
                    || model.as_ref().is_some_and(|m| !valid(m, 256))
                    || timeout_secs.is_some_and(|n| n == 0 || n > 1800)
                {
                    bail!("invalid request");
                }
                let reservation = self.reserve_with_operation(Some(&session_id), operation)?;
                let task = Arc::new(self.new_task(session_id.clone()));
                let id = Uuid::new_v4().to_string();
                {
                    let mut state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
                    if state.stopping {
                        bail!("service stopping");
                    }
                    while state.tasks.len() >= TASK_LIMIT {
                        let Some(pos) = state.order.iter().position(|id| {
                            state.tasks.get(id).is_some_and(|t| {
                                t.state.lock().unwrap_or_else(|e| e.into_inner()).status
                                    != "running"
                            })
                        }) else {
                            bail!("task limit reached");
                        };
                        if let Some(old) = state.order.remove(pos) {
                            state.tasks.remove(&old);
                        }
                    }
                    state.order.push_back(id.clone());
                    state.tasks.insert(id.clone(), task.clone());
                }
                let hub = self.clone();
                tokio::spawn(async move {
                    FS_WAITING
                        .scope(
                            std::cell::Cell::new(false),
                            hub.run_task(
                                task,
                                reservation,
                                message,
                                model,
                                Duration::from_secs(timeout_secs.unwrap_or(600)),
                                review_turn,
                            ),
                        )
                        .await;
                });
                Ok(json!({"task_id":id,"session_id":session_id,"status":"running"}))
            }
            other => {
                let session = match &other {
                    Request::Load { session_id } | Request::Resume { session_id } => {
                        if !valid(session_id, 256) {
                            bail!("invalid session");
                        }
                        Some(session_id.as_str())
                    }
                    Request::List { cursor: Some(c) } => {
                        if !valid(c, 1024) {
                            bail!("invalid cursor");
                        }
                        None
                    }
                    _ => None,
                };
                let reservation = self.reserve_with_operation(session, operation)?;
                let hub = self.clone();
                tokio::spawn(async move {
                    let _reservation = reservation;
                    FS_WAITING
                        .scope(
                            std::cell::Cell::new(false),
                            hub.lifecycle(other, _reservation.permit.clone()),
                        )
                        .await
                })
                .await
                .map_err(|_| anyhow!("operation failed"))?
            }
        }
    }
    pub(super) fn find_task(&self, id: &str) -> Result<Arc<Task>> {
        if Uuid::parse_str(id).is_err() {
            bail!("invalid task");
        }
        self.inner
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .tasks
            .get(id)
            .cloned()
            .ok_or_else(|| anyhow!("unknown task"))
    }
    async fn verify(&self, conn: &mut Connection, id: &str) -> Result<bool> {
        let mut cursor = None;
        let mut found = false;
        for _ in 0..16 {
            self.check_workspace().await?;
            let page = conn.list(cursor.as_deref()).await?;
            self.observe_page(&page);
            if page.foreign_ids.iter().any(|foreign| foreign == id) {
                bail!("session not found");
            }
            found |= page
                .sessions
                .iter()
                .any(|s| s.session_id == id && s.workspace == self.inner.cwd);
            match page.next_cursor {
                Some(next) if valid(&next, 1024) && Some(&next) != cursor.as_ref() => {
                    cursor = Some(next)
                }
                Some(_) => bail!("invalid inventory cursor"),
                None => {
                    return if found {
                        Ok(false)
                    } else if self.is_remembered(id) {
                        Ok(true)
                    } else {
                        Err(anyhow!("session not found"))
                    };
                }
            }
        }
        bail!("session inventory exceeds limit")
    }
    async fn cached_sessions(
        &self,
        conn: &mut Connection,
        first: &super::session::Page,
    ) -> Result<VecDeque<String>> {
        let mut ids = self.records();
        let remove_reported = |ids: &mut VecDeque<String>, page: &super::session::Page| {
            ids.retain(|id| {
                !page.foreign_ids.contains(id)
                    && !page.sessions.iter().any(|row| row.session_id == *id)
            });
        };
        remove_reported(&mut ids, first);
        let mut cursor = first.next_cursor.clone();
        for _ in 1..16 {
            let Some(next) = cursor.as_deref() else { break };
            if ids.is_empty() {
                return Ok(ids);
            }
            self.check_workspace().await?;
            let page = conn.list(Some(next)).await?;
            self.observe_page(&page);
            remove_reported(&mut ids, &page);
            if page.next_cursor.as_deref() == Some(next) {
                return Ok(VecDeque::new());
            }
            cursor = page.next_cursor;
        }
        if cursor.is_some() {
            ids.clear();
        }
        Ok(ids)
    }
    async fn lifecycle(
        &self,
        request: Request,
        permit: Arc<super::children::ProcessPermit>,
    ) -> Result<Value> {
        let deadline = self.operation_deadline();
        tokio::time::timeout_at(deadline, self.check_workspace())
            .await
            .map_err(|_| anyhow!("project directory is not responding"))??;
        let mut conn = self.start_connection(deadline, permit).await?;
        let replay = matches!(&request, Request::Load { .. });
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
                                sessions.push(json!({"session_id":id,"title":null,"workspace":self.inner.cwd,"model":null,"status":null,"last_activity":null}));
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
                Request::Create => {
                    self.check_workspace().await?;
                    let session = conn.create().await?;
                    self.check_workspace().await?;
                    if !valid(&session.session_id, 256) || session.workspace != self.inner.cwd {
                        bail!("invalid session");
                    }
                    self.record_title(&session);
                    self.remember(&session.session_id);
                    conn.close(&session.session_id).await;
                    Ok(session_json(&session))
                }
                Request::Load { session_id } | Request::Resume { session_id } => {
                    let remembered = self.verify(&mut conn, &session_id).await?;
                    self.check_workspace().await?;
                    let session = self
                        .restore_checked(&mut conn, &session_id, replay, remembered, deadline)
                        .await?;
                    self.check_workspace().await?;
                    if session.session_id != session_id || session.workspace != self.inner.cwd {
                        bail!("invalid restored session");
                    }
                    self.record_title(&session);
                    conn.close(&session_id).await;
                    Ok(session_json(&session))
                }
                _ => bail!("invalid operation"),
            }
        };
        let result = tokio::select! {
            biased;
            result = tokio::time::timeout_at(deadline, operation) => match result { Ok(value) => value, Err(_) if FS_WAITING.try_with(std::cell::Cell::get).unwrap_or(false) => Err(anyhow!("project directory is not responding")), Err(_) => Err(anyhow!("operation timed out")) },
            _ = stopping.wait_for(|stopped| *stopped) => Err(anyhow!(if FS_WAITING.try_with(std::cell::Cell::get).unwrap_or(false) { "project directory is not responding" } else { "service stopping" })),
        };
        if let Err(error) = conn.client.stop().await {
            self.begin_shutdown();
            conn.client.reap().await;
            return Err(error);
        }
        result
    }
    async fn run_task(
        &self,
        task: Arc<Task>,
        reservation: Reservation,
        message: String,
        model: Option<String>,
        timeout: Duration,
        review_turn: bool,
    ) {
        let result = async {
            if task.cancel.borrow().is_some() {
                return Ok(("cancelled", None));
            }
            let deadline = self.operation_deadline();
            let mut initial_cancel = task.cancel_receiver();
            tokio::select! {
                result = tokio::time::timeout_at(deadline, self.check_workspace()) => result.map_err(|_| anyhow!("project directory is not responding"))??,
                _ = initial_cancel.wait_for(Option::is_some) => bail!("project directory is not responding"),
            }
        let mut conn = tokio::select! {
            result = self.start_connection_review(deadline, reservation.permit.clone(), review_turn) => result?,
            _ = initial_cancel.wait_for(Option::is_some) => bail!("project directory is not responding"),
        };
            let mut cancelled = task.cancel_receiver();
                let setup = async {
                        conn.initialize().await?;
                let remembered = self.verify(&mut conn, &task.session_id).await?;
                self.check_workspace().await?;
                let mut session = self.restore_checked(&mut conn, &task.session_id, false, remembered, deadline).await?;
                self.check_workspace().await?;
                if session.session_id != task.session_id || session.workspace != self.inner.cwd { bail!("invalid restored session"); }
                self.record_title(&session);
                task.state.lock().unwrap_or_else(|e| e.into_inner()).model = session.model.clone();
                if let Some(model) = model { conn.set_model(&mut session, &model).await?; }
                task.state.lock().unwrap_or_else(|e| e.into_inner()).model = session.model.clone();
                if review_turn { conn.set_review_mode(&session).await?; }
                self.check_workspace().await
            };
            let setup_result = tokio::select! {
                result = tokio::time::timeout_at(deadline, setup) => match result { Ok(result) => result, Err(_) if FS_WAITING.try_with(std::cell::Cell::get).unwrap_or(false) => Err(anyhow!("project directory is not responding")), Err(_) => Err(anyhow!("session setup timed out")) },
                _ = cancelled.wait_for(Option::is_some) => Err(anyhow!("session setup cancelled")),
            };
            let result = match setup_result {
                Err(_) if task.cancel.borrow().is_some() => Ok(("cancelled", None)),
                Err(error) => Err(error),
                Ok(()) if task.cancel.borrow().is_some() => { conn.close(&task.session_id).await; Ok(("cancelled", None)) },
                Ok(()) => {
                    match turn::run(&mut conn.client, &task, &task.session_id, &message, timeout, self.inner.review, review_turn).await {
                        Ok(outcome) => {
                            if outcome.status != "cancellation_unconfirmed" { conn.close(&task.session_id).await; }
                            Ok((outcome.status, outcome.stop_reason))
                        },
                        Err(error) => Err(error),
                    }
                }
            };
            let cleanup = if matches!(&result, Ok(("cancellation_unconfirmed", _))) {
                conn.client.stop_immediately().await
            } else {
                conn.client.stop().await
            };
            if let Err(error) = cleanup {
                self.begin_shutdown();
                conn.client.reap().await;
                return Err(error);
            }
            result
        }
        .await;
        match result {
            Ok((status, reason)) => reservation.finish(&task, status, reason, None),
            Err(_) if task.cancel.borrow().is_some() => {
                reservation.finish(&task, "cancelled", None, None)
            }
            Err(error) => {
                let detail = error.to_string();
                let safe = match detail.as_str() {
                    "session not found"
                    | super::session::DELETED_SESSION
                    | "session setup timed out"
                    | "model not advertised"
                    | "model configuration unavailable"
                    | "session list unsupported"
                    | "session resume unsupported"
                    | "workspace changed; restart the service"
                    | "project directory is not responding"
                    | "agy process cleanup could not be confirmed; restart the service"
                    | "unsupported ACP version" => detail,
                    _ => "operation failed".to_owned(),
                };
                reservation.finish(&task, "failed", None, Some(safe));
            }
        }
    }
}

#[cfg(test)]
#[path = "hub_inventory_tests.rs"]
mod inventory_tests;
#[cfg(test)]
#[path = "hub_tests.rs"]
mod tests;
