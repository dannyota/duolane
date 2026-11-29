pub(super) use super::task::Task;
use super::{
    registry::{read_records, write_records},
    session::{Connection, Session},
    turn,
};
use anyhow::{Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, VecDeque},
    path::PathBuf,
    sync::{Arc, Mutex, Weak},
    time::Duration,
};
use tokio::sync::{Notify, watch};
use uuid::Uuid;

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
    Status {
        task_id: String,
        cursor: Option<u64>,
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
}

struct State {
    stopping: bool,
    active: usize,
    sessions: HashMap<String, ()>,
    tasks: HashMap<String, Arc<Task>>,
    order: VecDeque<String>,
    records: VecDeque<String>,
}
struct Inner {
    program: PathBuf,
    cwd: PathBuf,
    workspace: std::fs::File,
    workspace_dev: u64,
    workspace_ino: u64,
    state_dir: Arc<std::fs::File>,
    interactive: bool,
    state: Mutex<State>,
    notify: Notify,
    registry_lock: Mutex<()>,
    loaded: tokio::sync::OnceCell<()>,
    stopping: watch::Sender<bool>,
}
#[derive(Clone)]
pub struct Hub {
    inner: Arc<Inner>,
}
struct Reservation {
    inner: Weak<Inner>,
    session: Option<String>,
}
impl Reservation {
    fn finish(mut self, task: &Task, status: &str, reason: Option<String>, error: Option<String>) {
        if let Some(inner) = self.inner.upgrade() {
            let mut state = inner.state.lock().unwrap_or_else(|e| e.into_inner());
            state.active -= 1;
            if let Some(id) = &self.session {
                state.sessions.remove(id);
            }
            task.finish(status, reason, error);
            self.inner = Weak::new();
            inner.notify.notify_waiters();
        }
    }
}
impl Drop for Reservation {
    fn drop(&mut self) {
        if let Some(inner) = self.inner.upgrade() {
            let mut state = inner.state.lock().unwrap_or_else(|e| e.into_inner());
            state.active -= 1;
            if let Some(id) = &self.session {
                state.sessions.remove(id);
            }
            inner.notify.notify_waiters();
        }
    }
}
fn valid(value: &str, max: usize) -> bool {
    !value.is_empty() && value.len() <= max && !value.chars().any(char::is_control)
}
fn session_json(s: &Session) -> Value {
    json!({"session_id":s.session_id,"workspace":s.workspace,"model":s.model,"title":s.title,"status":s.status,"last_activity":s.last_activity,"model_options":s.model_options})
}

impl Hub {
    pub fn workspace(&self) -> (&std::path::Path, u64, u64) {
        (
            &self.inner.cwd,
            self.inner.workspace_dev,
            self.inner.workspace_ino,
        )
    }
    pub fn new(
        program: PathBuf,
        workspace: super::local::Workspace,
        state_dir: std::fs::File,
        interactive_permissions: bool,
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
                state_dir: Arc::new(state_dir),
                interactive: interactive_permissions,
                state: Mutex::new(State {
                    stopping: false,
                    active: 0,
                    sessions: HashMap::new(),
                    tasks: HashMap::new(),
                    order: VecDeque::new(),
                    records: VecDeque::new(),
                }),
                notify: Notify::new(),
                registry_lock: Mutex::new(()),
                loaded: tokio::sync::OnceCell::new(),
                stopping: watch::channel(false).0,
            }),
        })
    }
    async fn check_workspace(&self) -> Result<()> {
        use std::os::unix::fs::MetadataExt;
        let cwd = tokio::fs::canonicalize(&self.inner.cwd)
            .await
            .map_err(|_| anyhow!("workspace changed; restart the service"))?;
        let metadata = tokio::fs::metadata(&cwd)
            .await
            .map_err(|_| anyhow!("workspace changed; restart the service"))?;
        if cwd != self.inner.cwd
            || !metadata.is_dir()
            || metadata.dev() != self.inner.workspace_dev
            || metadata.ino() != self.inner.workspace_ino
        {
            bail!("workspace changed; restart the service");
        }
        Ok(())
    }
    fn reserve(&self, session: Option<&str>) -> Result<Reservation> {
        let mut state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.stopping {
            bail!("service stopping");
        }
        if state.active >= 4 {
            bail!("process limit reached");
        }
        if let Some(id) = session {
            if state.sessions.contains_key(id) {
                bail!("session busy");
            }
            state.sessions.insert(id.into(), ());
        }
        state.active += 1;
        Ok(Reservation {
            inner: Arc::downgrade(&self.inner),
            session: session.map(str::to_owned),
        })
    }
    pub async fn request(&self, request: Request) -> Result<Value> {
        match request {
            Request::Status { task_id, cursor } => {
                let task = self.find_task(&task_id)?;
                task.status(&task_id, cursor)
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
            } => {
                if !valid(&session_id, 256)
                    || message.is_empty()
                    || message.len() > 64 * 1024
                    || model.as_ref().is_some_and(|m| !valid(m, 256))
                    || timeout_secs.is_some_and(|n| n == 0 || n > 1800)
                {
                    bail!("invalid request");
                }
                let reservation = self.reserve(Some(&session_id))?;
                let task = Arc::new(Task::new(session_id.clone(), self.inner.interactive));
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
                    hub.run_task(
                        task,
                        reservation,
                        message,
                        model,
                        Duration::from_secs(timeout_secs.unwrap_or(600)),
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
                let reservation = self.reserve(session)?;
                let hub = self.clone();
                tokio::spawn(async move {
                    let _reservation = reservation;
                    hub.lifecycle(other).await
                })
                .await
                .map_err(|_| anyhow!("operation failed"))?
            }
        }
    }
    fn find_task(&self, id: &str) -> Result<Arc<Task>> {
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
    async fn load_records(&self) -> Result<()> {
        self.inner
            .loaded
            .get_or_try_init(|| async {
                let dir = self.inner.state_dir.clone();
                let cwd = self.inner.cwd.clone();
                let records = tokio::task::spawn_blocking(move || read_records(&dir, &cwd))
                    .await
                    .map_err(|_| anyhow!("cannot read sessions"))??;
                self.inner
                    .state
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .records = records;
                Ok::<(), anyhow::Error>(())
            })
            .await?;
        Ok(())
    }
    async fn verify(&self, conn: &mut Connection, id: &str) -> Result<()> {
        let remembered = self
            .inner
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .records
            .iter()
            .any(|r| r == id);
        let mut cursor = None;
        let mut found = false;
        for _ in 0..16 {
            self.check_workspace().await?;
            let page = conn.list(cursor.as_deref()).await?;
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
                    return if found || remembered {
                        Ok(())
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
        let mut ids = self
            .inner
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .records
            .clone();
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
    async fn lifecycle(&self, request: Request) -> Result<Value> {
        self.check_workspace().await?;
        let mut conn =
            Connection::start(&self.inner.program, &self.inner.cwd, &self.inner.workspace)?;
        let replay = matches!(&request, Request::Load { .. });
        let mut stopping = self.inner.stopping.subscribe();
        let operation = async {
            self.load_records().await?;
            conn.initialize().await?;
            match request {
                Request::List { cursor } => {
                    self.check_workspace().await?;
                    let page = conn.list(cursor.as_deref()).await?;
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
                        for id in &cached {
                            sessions.push(json!({"session_id":id,"title":null,"workspace":self.inner.cwd,"model":null,"status":null,"last_activity":null}));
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
                    self.remember(&session.session_id).await?;
                    conn.close(&session.session_id).await;
                    Ok(session_json(&session))
                }
                Request::Load { session_id } | Request::Resume { session_id } => {
                    self.verify(&mut conn, &session_id).await?;
                    self.check_workspace().await?;
                    let session = conn.restore(&session_id, replay).await?;
                    self.check_workspace().await?;
                    if session.session_id != session_id || session.workspace != self.inner.cwd {
                        bail!("invalid restored session");
                    }
                    conn.close(&session_id).await;
                    Ok(session_json(&session))
                }
                _ => bail!("invalid operation"),
            }
        };
        let result = tokio::select! {
            result = tokio::time::timeout(Duration::from_secs(30), operation) => match result { Ok(value) => value, Err(_) => Err(anyhow!("operation timed out")) },
            _ = stopping.wait_for(|stopped| *stopped) => Err(anyhow!("service stopping")),
        };
        if let Err(error) = conn.client.stop().await {
            self.begin_shutdown();
            conn.client.reap().await;
            return Err(error);
        }
        result
    }
    async fn remember(&self, id: &str) -> Result<()> {
        let inner = self.inner.clone();
        let id = id.to_owned();
        {
            inner.state.lock().unwrap_or_else(|e| e.into_inner()).active += 1;
        }
        let reservation = Reservation {
            inner: Arc::downgrade(&inner),
            session: None,
        };
        tokio::task::spawn_blocking(move || {
            let _reservation = reservation;
            let _guard = inner
                .registry_lock
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let mut records = {
                inner
                    .state
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .records
                    .clone()
            };
            records.retain(|r| r != &id);
            records.push_back(id);
            while records.len() > RECORD_LIMIT {
                records.pop_front();
            }
            write_records(&inner.state_dir, &inner.cwd, &records)?;
            inner
                .state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .records = records;
            Ok::<(), anyhow::Error>(())
        })
        .await
        .map_err(|_| anyhow!("cannot persist sessions"))?
    }
    async fn run_task(
        &self,
        task: Arc<Task>,
        reservation: Reservation,
        message: String,
        model: Option<String>,
        timeout: Duration,
    ) {
        let result = async {
            if task.cancel.borrow().is_some() {
                return Ok(("cancelled", None));
            }
            self.check_workspace().await?;
        let mut conn = Connection::start(&self.inner.program, &self.inner.cwd, &self.inner.workspace)?;
            let mut cancelled = task.cancel_receiver();
            let setup = async {
                self.load_records().await?;
                conn.initialize().await?;
                self.verify(&mut conn, &task.session_id).await?;
                self.check_workspace().await?;
                let mut session = conn.restore(&task.session_id, false).await?;
                self.check_workspace().await?;
                if session.session_id != task.session_id || session.workspace != self.inner.cwd { bail!("invalid restored session"); }
                if let Some(model) = model { conn.set_model(&mut session, &model).await?; }
                task.state.lock().unwrap_or_else(|e| e.into_inner()).model = session.model.clone();
                self.check_workspace().await
            };
            let setup_result = tokio::select! {
                result = tokio::time::timeout(Duration::from_secs(30), setup) => match result { Ok(result) => result, Err(_) => Err(anyhow!("session setup timed out")) },
                _ = cancelled.wait_for(Option::is_some) => Err(anyhow!("session setup cancelled")),
            };
            let result = match setup_result {
                Err(_) if task.cancel.borrow().is_some() => Ok(("cancelled", None)),
                Err(error) => Err(error),
                Ok(()) if task.cancel.borrow().is_some() => { conn.close(&task.session_id).await; Ok(("cancelled", None)) },
                Ok(()) => {
                    match turn::run(&mut conn.client, &task, &task.session_id, &message, timeout).await {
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
            Err(error) => {
                let detail = error.to_string();
                let safe = match detail.as_str() {
                    "session not found"
                    | "session setup timed out"
                    | "model not advertised"
                    | "model configuration unavailable"
                    | "session list unsupported"
                    | "session resume unsupported"
                    | "workspace changed; restart the service"
                    | "agy process cleanup could not be confirmed; restart the service"
                    | "unsupported ACP version" => detail,
                    _ => "operation failed".to_owned(),
                };
                reservation.finish(&task, "failed", None, Some(safe));
            }
        }
    }
    pub fn activity(&self) -> Activity {
        let state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
        let mut activity = Activity::default();
        for task in state.tasks.values() {
            let s = task.state.lock().unwrap_or_else(|e| e.into_inner());
            if s.permission.is_some() {
                activity.pending_permissions += 1;
            }
            match s.status.as_str() {
                "running" => activity.running += 1,
                "completed" => activity.completed += 1,
                "cancelled" => activity.cancelled += 1,
                _ => activity.failed += 1,
            }
        }
        activity
    }
    pub fn pending_permission(&self) -> Option<PendingPermission> {
        let state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
        for task in state.tasks.values() {
            let s = task.state.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(p) = &s.permission {
                return Some(PendingPermission {
                    id: p.id,
                    details: p.details.clone(),
                });
            }
        }
        None
    }
    pub fn decide_permission(&self, id: Uuid, allow: bool) -> bool {
        let state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
        state
            .tasks
            .values()
            .any(|task| task.decide_permission(id, allow))
    }
    pub fn begin_shutdown(&self) {
        self.inner.stopping.send_replace(true);
        let mut state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
        state.stopping = true;
        for task in state.tasks.values() {
            task.cancel();
        }
        self.inner.notify.notify_waiters();
    }
    pub async fn shutdown(&self) {
        self.begin_shutdown();
        self.closed().await;
    }
    pub async fn closed(&self) {
        loop {
            let notified = self.inner.notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            let done = {
                let state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
                state.stopping && state.active == 0
            };
            if done {
                break;
            }
            notified.await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_non_utf8_workspace_before_starting() {
        use std::os::unix::ffi::OsStringExt;
        let cwd = PathBuf::from(std::ffi::OsString::from_vec(vec![b'/', 0xff]));
        assert!(super::super::local::Workspace::resolve(&cwd).is_err());
    }
    #[test]
    fn registry_is_scoped_and_rejects_unsafe_file_modes() {
        use super::super::registry::registry_path;
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let first = dir.path().join("first");
        let second = dir.path().join("second");
        write_records(
            &std::fs::File::open(dir.path()).unwrap(),
            &first,
            &VecDeque::from(["one".into()]),
        )
        .unwrap();
        write_records(
            &std::fs::File::open(dir.path()).unwrap(),
            &second,
            &VecDeque::from(["two".into()]),
        )
        .unwrap();
        assert_eq!(
            read_records(&std::fs::File::open(dir.path()).unwrap(), &first).unwrap()[0],
            "one"
        );
        assert_eq!(
            read_records(&std::fs::File::open(dir.path()).unwrap(), &second).unwrap()[0],
            "two"
        );
        std::fs::set_permissions(
            registry_path(dir.path(), &first),
            std::fs::Permissions::from_mode(0o644),
        )
        .unwrap();
        assert!(read_records(&std::fs::File::open(dir.path()).unwrap(), &first).is_err());
    }
    #[tokio::test]
    async fn remembered_ids_cannot_override_foreign_inventory() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("peer");
        std::fs::write(&program, r##"#!/usr/bin/python3
import json, sys
for line in sys.stdin:
    req = json.loads(line)
    method = req.get('method')
    if method == 'initialize':
        result = {'protocolVersion': 1, 'agentCapabilities': {'sessionCapabilities': {'list': {}, 'resume': {}}}}
    elif method == 'session/list':
        result = {'sessions': [{'sessionId': 'collision', 'cwd': '/'}]}
    elif method == 'session/resume':
        result = {'sessionId': req['params']['sessionId']}
    else:
        break
    print(json.dumps({'jsonrpc':'2.0','id':req['id'],'result':result}), flush=True)
"##).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
        let cwd = std::fs::canonicalize(dir.path()).unwrap();
        write_records(
            &std::fs::File::open(dir.path()).unwrap(),
            &cwd,
            &VecDeque::from(["collision".into(), "empty".into()]),
        )
        .unwrap();
        let hub = Hub::new(
            program,
            super::super::local::Workspace::resolve(&cwd).unwrap(),
            std::fs::File::open(dir.path()).unwrap(),
            false,
        )
        .unwrap();
        let list = hub.request(Request::List { cursor: None }).await.unwrap();
        assert!(
            !list["sessions"]
                .as_array()
                .unwrap()
                .iter()
                .any(|s| s["session_id"] == "collision")
        );
        assert!(
            hub.request(Request::Resume {
                session_id: "collision".into()
            })
            .await
            .is_err()
        );
        assert!(
            hub.request(Request::Resume {
                session_id: "empty".into()
            })
            .await
            .is_ok()
        );
        hub.shutdown().await;
    }
    #[tokio::test]
    async fn workspace_replacement_is_rejected_before_spawn() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = dir.path().join("workspace");
        std::fs::create_dir(&workspace).unwrap();
        let hub = Hub::new(
            PathBuf::from("/bin/true"),
            super::super::local::Workspace::resolve(&workspace).unwrap(),
            std::fs::File::open(dir.path()).unwrap(),
            false,
        )
        .unwrap();
        assert!(hub.check_workspace().await.is_ok());
        std::fs::rename(&workspace, dir.path().join("original")).unwrap();
        std::fs::create_dir(&workspace).unwrap();
        assert!(hub.check_workspace().await.is_err());
    }
    #[tokio::test]
    async fn shutdown_cancels_tasks_and_rejects_new_reservations() {
        let dir = tempfile::tempdir().unwrap();
        let hub = Hub::new(
            dir.path().join("peer"),
            super::super::local::Workspace::resolve(dir.path()).unwrap(),
            std::fs::File::open(dir.path()).unwrap(),
            true,
        )
        .unwrap();
        let reservation = hub.reserve(Some("session")).unwrap();
        assert!(hub.reserve(Some("session")).is_err());
        hub.begin_shutdown();
        assert!(hub.reserve(None).is_err());
        drop(reservation);
        hub.shutdown().await;
    }
    #[tokio::test]
    async fn closed_waits_for_child_and_reservation() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("agy");
        std::fs::write(&program, r##"#!/usr/bin/python3
import json, os, sys
for line in sys.stdin:
    req = json.loads(line)
    method = req.get('method')
    if method == 'initialize':
        result = {'protocolVersion':1,'agentCapabilities':{'sessionCapabilities':{'list':{},'resume':{},'close':{}}}}
    elif method == 'session/list':
        result = {'sessions':[{'sessionId':'s','cwd':os.getcwd()}]}
    elif method == 'session/resume':
        result = {}
    elif method == 'session/prompt':
        with open('child-pid', 'w') as f: f.write(str(os.getpid()))
        continue
    elif method == 'session/cancel':
        continue
    elif method == 'session/close':
        result = {}
    else:
        continue
    print(json.dumps({'jsonrpc':'2.0','id':req['id'],'result':result}),flush=True)
"##).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
        let hub = Hub::new(
            program,
            super::super::local::Workspace::resolve(dir.path()).unwrap(),
            std::fs::File::open(dir.path()).unwrap(),
            false,
        )
        .unwrap();
        hub.request(Request::Send {
            session_id: "s".into(),
            message: "test".into(),
            model: None,
            timeout_secs: None,
        })
        .await
        .unwrap();
        let pid_path = dir.path().join("child-pid");
        let pid = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if let Some(pid) = std::fs::read_to_string(&pid_path)
                    .ok()
                    .and_then(|s| s.parse::<libc::pid_t>().ok())
                {
                    break pid;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        hub.begin_shutdown();
        assert!(
            tokio::time::timeout(Duration::from_millis(50), hub.closed())
                .await
                .is_err()
        );
        tokio::time::timeout(Duration::from_secs(12), hub.closed())
            .await
            .unwrap();
        assert_ne!(unsafe { libc::kill(pid, 0) }, 0);
    }
    #[test]
    fn event_window_reports_truncation_and_permission_decisions_are_single_use() {
        let task = Task::new("session".into(), true);
        for _ in 0..300 {
            task.append_event("agent_message_chunk", json!({"text":"a".repeat(1024)}));
        }
        let state = task.state.lock().unwrap();
        assert!(state.first_cursor > 0);
        drop(state);
        let (id, receiver) = task.open_permission("action".into()).unwrap();
        assert!(task.decide_permission(id, true));
        assert!(!task.decide_permission(id, true));
        assert_eq!(receiver.blocking_recv(), Ok(true));
    }
}
