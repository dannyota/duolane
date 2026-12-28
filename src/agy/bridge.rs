use super::{
    hub::{Activity, Hub, PendingPermission, Request},
    local::Workspace,
    program::Program,
};
use anyhow::{Result, anyhow, bail};
use serde_json::Value;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
};
use uuid::Uuid;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CancelOutcome {
    Requested,
    AlreadyFinished,
    NotFound,
}

pub struct ProjectActivity {
    pub workspace: PathBuf,
    pub activity: Activity,
}

struct Project {
    hub: Hub,
    operations: Arc<AtomicUsize>,
    used: u64,
}
struct State {
    stopping: bool,
    clock: u64,
    projects: HashMap<PathBuf, Project>,
    records: HashMap<PathBuf, Arc<super::registry::RecordStore>>,
    records_clock: Arc<AtomicU64>,
}
struct Inner {
    program: Program,
    review: bool,
    review_home: Option<PathBuf>,
    limits: super::limits::Limits,
    interactive: Arc<std::sync::atomic::AtomicBool>,
    processes: Arc<AtomicUsize>,
    children: Arc<super::children::Children>,
    shutdown_begun: Arc<std::sync::atomic::AtomicBool>,
    shutdown_at: std::sync::OnceLock<tokio::time::Instant>,
    quota: super::quota::Coordinator,
    permissions: Arc<Mutex<super::task::PermissionQueue>>,
    state: Mutex<State>,
    limit: usize,
    stopping: tokio::sync::watch::Sender<bool>,
    started: std::time::Instant,
    started_wall: std::time::SystemTime,
}
#[derive(Clone)]
pub struct Bridge {
    inner: Arc<Inner>,
}
struct Abandon(Arc<Mutex<bool>>);
impl Drop for Abandon {
    fn drop(&mut self) {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = true;
    }
}
pub(super) struct Operation(Arc<AtomicUsize>);
#[cfg(test)]
impl Operation {
    pub(super) fn for_test(count: Arc<AtomicUsize>) -> Self {
        Self(count)
    }
}
impl Drop for Operation {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}
impl Bridge {
    #[cfg(test)]
    pub(super) fn interactive(&self) -> bool {
        self.inner.interactive.load(Ordering::Acquire)
    }
    pub(super) fn set_interactive(&self, value: bool) {
        self.inner.interactive.store(value, Ordering::Release);
    }
    #[cfg(test)]
    pub(crate) fn new(program: PathBuf, review: bool, interactive: bool) -> Self {
        Self::with_limits(
            Program::Fixed(program),
            review,
            interactive,
            super::limits::Limits::default(),
        )
    }
    #[cfg(test)]
    pub(crate) fn new_with_home(
        program: PathBuf,
        review: bool,
        interactive: bool,
        home: Option<PathBuf>,
    ) -> Self {
        Self::with_home(
            Program::Fixed(program),
            review,
            interactive,
            super::limits::Limits::default(),
            home,
        )
    }
    pub(super) fn with_limits(
        program: Program,
        review: bool,
        interactive: bool,
        limits: super::limits::Limits,
    ) -> Self {
        Self::with_home(
            program,
            review,
            interactive,
            limits,
            std::env::var_os("HOME").map(PathBuf::from),
        )
    }
    fn with_home(
        program: Program,
        review: bool,
        interactive: bool,
        limits: super::limits::Limits,
        review_home: Option<PathBuf>,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                program,
                started: std::time::Instant::now(),
                started_wall: std::time::SystemTime::now(),
                review,
                review_home,
                limits,
                interactive: Arc::new(std::sync::atomic::AtomicBool::new(interactive)),
                processes: Arc::new(AtomicUsize::new(0)),
                children: Arc::new(super::children::Children::new()),
                shutdown_begun: Arc::new(std::sync::atomic::AtomicBool::new(false)),
                shutdown_at: std::sync::OnceLock::new(),
                quota: super::quota::Coordinator::default(),
                permissions: Arc::new(Mutex::new(super::task::PermissionQueue::default())),
                state: Mutex::new(State {
                    stopping: false,
                    clock: 0,
                    projects: HashMap::new(),
                    records: HashMap::new(),
                    records_clock: Arc::new(AtomicU64::new(1)),
                }),
                limit: 64,
                stopping: tokio::sync::watch::channel(false).0,
            }),
        }
    }
    #[cfg(test)]
    fn project(&self, path: &Path, dev: u64, ino: u64) -> Result<(Hub, Arc<Operation>)> {
        self.project_with_open(path, dev, ino, Workspace::resolve)
    }
    #[cfg(test)]
    fn project_with_open(
        &self,
        path: &Path,
        dev: u64,
        ino: u64,
        open: impl FnOnce(&Path) -> Result<Workspace>,
    ) -> Result<(Hub, Arc<Operation>)> {
        self.project_controlled(path, dev, ino, open, None)
    }
    fn project_controlled(
        &self,
        path: &Path,
        dev: u64,
        ino: u64,
        open: impl FnOnce(&Path) -> Result<Workspace>,
        control: Option<Arc<Mutex<bool>>>,
    ) -> Result<(Hub, Arc<Operation>)> {
        let needs_open = {
            let state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
            if state.stopping {
                bail!("service stopping");
            }
            !state.projects.get(path).is_some_and(|project| {
                let (_, d, i) = project.hub.workspace();
                (dev, ino) == (d, i)
            })
        };
        let opened = if needs_open {
            let result = open(path);
            if self
                .inner
                .state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .stopping
            {
                bail!("service stopping");
            }
            let workspace = result.map_err(|_| anyhow!("workspace mismatch"))?;
            if workspace.path != path || (workspace.dev, workspace.ino) != (dev, ino) {
                bail!("workspace mismatch");
            }
            Some(workspace)
        } else {
            None
        };
        let permit = control
            .as_ref()
            .map(|control| control.lock().unwrap_or_else(|e| e.into_inner()));
        if permit.as_deref().is_some_and(|abandoned| *abandoned) {
            bail!("project directory is not responding");
        }
        let mut state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.stopping {
            bail!("service stopping");
        }
        let matches = state.projects.get(path).is_some_and(|project| {
            let (_, d, i) = project.hub.workspace();
            (dev, ino) == (d, i)
        });
        if !matches {
            if let Some(project) = state.projects.get(path)
                && (project.hub.busy() || project.operations.load(Ordering::Acquire) != 0)
            {
                bail!("project directory was replaced while tasks are running");
            }
            let Some(workspace) = opened else {
                drop(state);
                drop(permit);
                return self.project_controlled(path, dev, ino, Workspace::resolve, control);
            };
            if !state.projects.contains_key(path) && state.projects.len() >= self.inner.limit {
                let oldest = state
                    .projects
                    .iter()
                    .filter(|(_, p)| !p.hub.busy() && p.operations.load(Ordering::Acquire) == 0)
                    .min_by_key(|(_, p)| p.used)
                    .map(|(path, _)| path.clone())
                    .ok_or_else(|| anyhow!("too many active projects"))?;
                state.projects.remove(&oldest);
            }
            if !state.records.contains_key(path) && state.records.len() >= 256 {
                let oldest = state
                    .records
                    .iter()
                    .filter(|(path, _)| !state.projects.contains_key(*path))
                    .min_by_key(|(_, records)| records.used())
                    .map(|(path, _)| path.clone());
                if let Some(oldest) = oldest {
                    state.records.remove(&oldest);
                }
            }
            let clock = state.records_clock.clone();
            let records = state
                .records
                .entry(path.to_path_buf())
                .or_insert_with(|| Arc::new(super::registry::RecordStore::new(clock)))
                .clone();
            records.touch();
            let hub = Hub::new_shared(
                self.inner.program.clone(),
                workspace,
                records,
                self.inner.interactive.clone(),
                self.inner.review,
                (
                    self.inner.processes.clone(),
                    self.inner.children.clone(),
                    self.inner.permissions.clone(),
                    self.inner.review_home.clone(),
                ),
                self.inner.limits,
            )?;
            state.projects.insert(
                path.to_path_buf(),
                Project {
                    hub,
                    operations: Arc::new(AtomicUsize::new(0)),
                    used: 0,
                },
            );
        }
        state.clock = state.clock.saturating_add(1);
        let used = state.clock;
        let project = state
            .projects
            .get_mut(path)
            .ok_or_else(|| anyhow!("workspace mismatch"))?;
        project.used = used;
        project.operations.fetch_add(1, Ordering::AcqRel);
        Ok((
            project.hub.clone(),
            Arc::new(Operation(project.operations.clone())),
        ))
    }
    pub(super) async fn request(
        &self,
        workspace: &Path,
        dev: u64,
        ino: u64,
        request: Request,
    ) -> Result<Value> {
        let path = workspace.to_path_buf();
        let bridge = self.clone();
        let control = Arc::new(Mutex::new(false));
        let worker_control = control.clone();
        let _abandon = Abandon(control.clone());
        let mut stopping = self.inner.stopping.subscribe();
        let worker = tokio::task::spawn_blocking(move || {
            bridge.project_controlled(&path, dev, ino, Workspace::resolve, Some(worker_control))
        });
        let result = tokio::select! {
            result = tokio::time::timeout(std::time::Duration::from_secs(30), worker) => result.ok().and_then(|r| r.ok()),
            _ = stopping.wait_for(|stopped| *stopped) => None,
        };
        let (hub, _operation) = match result {
            Some(result) => result?,
            None => {
                bail!("project directory is not responding");
            }
        };
        if matches!(request, Request::Quota {}) {
            let models = hub.quota_models();
            let waiter = self
                .quota_start(
                    std::time::Instant::now(),
                    super::quota::Reuse::Snapshot,
                    super::children::PROCESS_LIMIT,
                )
                .map_err(|error| anyhow!(error.reason()))?;
            let snapshot = waiter
                .wait_async()
                .await
                .map_err(|error| anyhow!(error.reason()))?;
            return super::quota::response(&snapshot, &models);
        }
        hub.request_with_operation(request, Some(_operation), Some(self.clone()))
            .await
    }
    pub fn screen(&self, selected: Option<Uuid>) -> super::Screen {
        let (pending_count, pending, pending_generation) = {
            let queue = self
                .inner
                .permissions
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            (queue.len(), queue.front().cloned(), queue.generation)
        };
        let state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
        let mut projects = Vec::new();
        let mut tasks = Vec::new();
        let mut selected_events = None;
        for project in state.projects.values() {
            let (row, mut rows, events) = project.hub.screen(selected);
            projects.push(row);
            tasks.append(&mut rows);
            if events.is_some() {
                selected_events = events;
            }
        }
        super::Screen {
            started: self.inner.started,
            started_wall: self.inner.started_wall,
            processes_in_use: self.inner.processes.load(Ordering::Acquire),
            process_limit: super::children::PROCESS_LIMIT,
            projects,
            tasks,
            selected_events,
            pending_count,
            pending_generation,
            pending,
        }
    }
    pub fn cancel_task(&self, id: Uuid) -> CancelOutcome {
        let state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
        let id = id.to_string();
        for project in state.projects.values() {
            if let Ok(task) = project.hub.find_task(&id) {
                return if task.cancel_running() {
                    CancelOutcome::Requested
                } else {
                    CancelOutcome::AlreadyFinished
                };
            }
        }
        CancelOutcome::NotFound
    }
    pub(super) fn program(&self) -> &Program {
        &self.inner.program
    }
    pub(crate) fn children(&self) -> Arc<super::children::Children> {
        self.inner.children.clone()
    }
    pub(crate) fn shutdown_flag(&self) -> Arc<std::sync::atomic::AtomicBool> {
        self.inner.shutdown_begun.clone()
    }
    pub(crate) fn quota_start(
        &self,
        now: std::time::Instant,
        reuse: super::quota::Reuse,
        limit: usize,
    ) -> Result<super::quota::QuotaWaiter, super::live_usage::LiveAgyFailure> {
        self.inner.quota.start(self.clone(), now, reuse, limit)
    }
    pub(crate) fn wait_for_quota_shutdown(&self) {
        if self.shutdown_begun() {
            self.inner.quota.wait_for_shutdown();
        }
    }
    #[cfg(test)]
    pub(crate) fn usage_permit(&self) -> Option<super::ProcessPermit> {
        self.usage_permit_below(super::children::PROCESS_LIMIT)
    }
    pub(crate) fn usage_permit_below(&self, limit: usize) -> Option<super::ProcessPermit> {
        let state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.stopping || self.inner.shutdown_begun.load(Ordering::Acquire) {
            return None;
        }
        if !super::children::try_acquire_below(&self.inner.processes, limit) {
            return None;
        }
        Some(super::ProcessPermit {
            processes: self.inner.processes.clone(),
            lease: Box::new(()),
        })
    }
    pub fn review(&self) -> bool {
        self.inner.review
    }
    pub fn projects(&self) -> Vec<ProjectActivity> {
        let state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
        let mut projects: Vec<_> = state
            .projects
            .iter()
            .map(|(path, project)| {
                (
                    project.used,
                    ProjectActivity {
                        workspace: path.clone(),
                        activity: project.hub.activity(),
                    },
                )
            })
            .collect();
        projects.sort_by_key(|(used, _)| std::cmp::Reverse(*used));
        projects.into_iter().map(|(_, project)| project).collect()
    }
    pub fn activity(&self) -> Activity {
        let mut total = Activity::default();
        for project in self.projects() {
            let a = project.activity;
            total.running += a.running;
            total.pending_permissions += a.pending_permissions;
            total.completed += a.completed;
            total.failed += a.failed;
            total.cancelled += a.cancelled;
        }
        total
    }
    pub fn pending_permission(&self) -> Option<PendingPermission> {
        self.inner
            .permissions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .front()
            .cloned()
    }
    pub fn decide_permission(&self, id: Uuid, allow: bool) -> bool {
        let entry = self
            .inner
            .permissions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .find(|p| p.id == id)
            .cloned();
        let Some(entry) = entry else {
            return false;
        };
        let hub = self
            .inner
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .projects
            .get(&entry.workspace)
            .map(|p| p.hub.clone());
        hub.is_some_and(|hub| hub.decide_permission(id, allow))
    }
    pub fn decide_permission_at(&self, id: Uuid, generation: u64) -> bool {
        let Some(entry) = self.pending_permission().filter(|entry| entry.id == id) else {
            return false;
        };
        let hub = self
            .inner
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .projects
            .get(&entry.workspace)
            .map(|project| project.hub.clone());
        hub.is_some_and(|hub| hub.decide_permission_at(id, generation))
    }
    pub fn kill_children(&self) {
        self.inner.children.kill();
    }
    pub(super) fn shutdown_begun(&self) -> bool {
        self.inner.shutdown_begun.load(Ordering::Acquire)
    }
    pub(super) fn shutdown_at(&self) -> Option<tokio::time::Instant> {
        self.inner.shutdown_at.get().copied()
    }
    pub fn begin_shutdown(&self) {
        self.inner
            .shutdown_at
            .get_or_init(tokio::time::Instant::now);
        self.inner.shutdown_begun.store(true, Ordering::Release);
        self.inner.stopping.send_replace(true);
        let mut state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
        state.stopping = true;
        for project in state.projects.values() {
            project.hub.begin_shutdown();
        }
    }
    pub async fn closed(&self) {
        loop {
            let hubs = {
                let state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
                if !state.stopping {
                    None
                } else {
                    Some(
                        state
                            .projects
                            .values()
                            .map(|p| p.hub.clone())
                            .collect::<Vec<_>>(),
                    )
                }
            };
            if let Some(hubs) = hubs {
                for hub in hubs {
                    hub.closed().await;
                }
                while self.inner.processes.load(Ordering::Acquire) != 0 {
                    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                }
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    }
}

#[cfg(test)]
#[path = "bridge_screen_tests.rs"]
mod screen_tests;

#[cfg(test)]
#[path = "bridge_registry_tests.rs"]
mod registry_tests;

#[cfg(test)]
#[path = "bridge_tests.rs"]
mod tests;
