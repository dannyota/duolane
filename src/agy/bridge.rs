use super::{
    hub::{Activity, Hub, PendingPermission, Request},
    local::Workspace,
};
use anyhow::{Result, anyhow, bail};
use serde_json::Value;
use std::{
    collections::{HashMap, VecDeque},
    fs::File,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};
use uuid::Uuid;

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
}
struct Inner {
    program: PathBuf,
    state_dir: Arc<File>,
    review: bool,
    interactive: bool,
    processes: Arc<AtomicUsize>,
    children: Arc<super::children::Children>,
    shutdown_begun: std::sync::atomic::AtomicBool,
    permissions: Arc<Mutex<VecDeque<PendingPermission>>>,
    state: Mutex<State>,
    limit: usize,
    stopping: tokio::sync::watch::Sender<bool>,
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
    pub(super) fn new(
        program: PathBuf,
        state_dir: Arc<File>,
        review: bool,
        interactive: bool,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                program,
                state_dir,
                review,
                interactive,
                processes: Arc::new(AtomicUsize::new(0)),
                children: Arc::new(super::children::Children::new()),
                shutdown_begun: std::sync::atomic::AtomicBool::new(false),
                permissions: Arc::new(Mutex::new(VecDeque::new())),
                state: Mutex::new(State {
                    stopping: false,
                    clock: 0,
                    projects: HashMap::new(),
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
            Some(Hub::new_shared(
                self.inner.program.clone(),
                workspace,
                self.inner.state_dir.try_clone()?,
                self.inner.interactive,
                self.inner.review,
                (self.inner.processes.clone(), self.inner.children.clone()),
                self.inner.permissions.clone(),
            )?)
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
            let Some(hub) = opened else {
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
        hub.request_with_operation(request, Some(_operation)).await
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
            .map(|p| {
                let _ = p.sequence;
                p.clone()
            })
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
    pub fn kill_children(&self) {
        self.inner.children.kill();
    }
    pub(super) fn shutdown_begun(&self) -> bool {
        self.inner.shutdown_begun.load(Ordering::Acquire)
    }
    pub fn begin_shutdown(&self) {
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
mod tests {
    use super::*;
    use crate::agy::local::Workspace;

    fn workspace(root: &Path, name: &str) -> Workspace {
        let path = root.join(name);
        std::fs::create_dir(&path).unwrap();
        Workspace::resolve(&path).unwrap()
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn stalled_open_does_not_block_other_projects_or_shutdown() {
        let dir = tempfile::tempdir().unwrap();
        let first = workspace(dir.path(), "first");
        let second = workspace(dir.path(), "second");
        let bridge = Bridge::new(
            "/unused".into(),
            Arc::new(File::open(dir.path()).unwrap()),
            false,
            false,
        );
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let other = bridge.clone();
        let opening = tokio::task::spawn_blocking(move || {
            other
                .project_with_open(&first.path, first.dev, first.ino, |path| {
                    started_tx.send(()).unwrap();
                    release_rx.recv().unwrap();
                    Workspace::resolve(path)
                })
                .err()
                .unwrap()
                .to_string()
        });
        started_rx.await.unwrap();
        let response = tokio::time::timeout(
            std::time::Duration::from_secs(1),
            bridge.request(
                &second.path,
                second.dev,
                second.ino,
                Request::Status {
                    task_id: "missing".into(),
                    cursor: None,
                    wait_secs: None,
                },
            ),
        )
        .await
        .unwrap();
        assert_eq!(response.unwrap_err().to_string(), "invalid task");
        bridge.begin_shutdown();
        tokio::time::timeout(std::time::Duration::from_secs(1), bridge.closed())
            .await
            .unwrap();
        release_tx.send(()).unwrap();
        assert_eq!(opening.await.unwrap(), "service stopping");
    }

    #[test]
    fn permissions_stay_in_registration_order_across_projects() {
        let dir = tempfile::tempdir().unwrap();
        let bridge = Bridge::new(
            "/unused".into(),
            Arc::new(File::open(dir.path()).unwrap()),
            true,
            true,
        );
        let first = super::super::task::Task::new_shared(
            "a".into(),
            true,
            bridge.inner.permissions.clone(),
            "/a".into(),
        );
        let second = super::super::task::Task::new_shared(
            "b".into(),
            true,
            bridge.inner.permissions.clone(),
            "/b".into(),
        );
        let (a, _a_rx) = first.open_permission("first".into()).unwrap();
        let (b, _b_rx) = second.open_permission("second".into()).unwrap();
        assert_eq!(bridge.pending_permission().unwrap().id, a);
        assert_eq!(bridge.pending_permission().unwrap().id, a);
        assert!(first.decide_permission(a, true));
        assert_eq!(bridge.pending_permission().unwrap().id, b);
        second.cancel();
        assert!(bridge.pending_permission().is_none());
    }

    #[tokio::test]
    async fn isolates_projects_and_replaces_only_when_idle() {
        let dir = tempfile::tempdir().unwrap();
        let first = workspace(dir.path(), "first");
        let second = workspace(dir.path(), "second");
        let bridge = Bridge::new(
            "/unused".into(),
            Arc::new(File::open(dir.path()).unwrap()),
            false,
            false,
        );
        let task = bridge
            .request(
                &first.path,
                first.dev,
                first.ino,
                Request::Send {
                    session_id: "s".into(),
                    message: "hello".into(),
                    model: None,
                    timeout_secs: None,
                },
            )
            .await
            .unwrap();
        let id = task["task_id"].as_str().unwrap().to_owned();
        assert!(
            bridge
                .request(
                    &second.path,
                    second.dev,
                    second.ino,
                    Request::Status {
                        task_id: id.clone(),
                        cursor: None,
                        wait_secs: None
                    }
                )
                .await
                .is_err()
        );
        let (_, operation) = bridge.project(&first.path, first.dev, first.ino).unwrap();
        std::fs::rename(&first.path, dir.path().join("old")).unwrap();
        std::fs::create_dir(&first.path).unwrap();
        let replacement = Workspace::resolve(&first.path).unwrap();
        assert_eq!(
            bridge
                .request(
                    &replacement.path,
                    replacement.dev,
                    replacement.ino,
                    Request::Status {
                        task_id: id.clone(),
                        cursor: None,
                        wait_secs: None
                    }
                )
                .await
                .unwrap_err()
                .to_string(),
            "project directory was replaced while tasks are running"
        );
        drop(operation);
        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            loop {
                if !bridge.inner.state.lock().unwrap().projects[&first.path]
                    .hub
                    .busy()
                {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert_eq!(
            bridge
                .request(
                    &replacement.path,
                    replacement.dev,
                    replacement.ino,
                    Request::Status {
                        task_id: id,
                        cursor: None,
                        wait_secs: None
                    }
                )
                .await
                .unwrap_err()
                .to_string(),
            "unknown task"
        );
        assert_eq!(bridge.projects().len(), 2);
        bridge.begin_shutdown();
        bridge.closed().await;
    }

    #[test]
    fn evicts_only_idle_projects_and_limits_processes_across_hubs() {
        let dir = tempfile::tempdir().unwrap();
        let first = workspace(dir.path(), "first");
        let second = workspace(dir.path(), "second");
        let third = workspace(dir.path(), "third");
        let mut bridge = Bridge::new(
            "/unused".into(),
            Arc::new(File::open(dir.path()).unwrap()),
            false,
            false,
        );
        Arc::get_mut(&mut bridge.inner).unwrap().limit = 2;
        let (one, one_op) = bridge.project(&first.path, first.dev, first.ino).unwrap();
        let (two, two_op) = bridge
            .project(&second.path, second.dev, second.ino)
            .unwrap();
        assert_eq!(
            bridge
                .project(&third.path, third.dev, third.ino)
                .err()
                .unwrap()
                .to_string(),
            "too many active projects"
        );
        drop(one_op);
        let (_, third_op) = bridge.project(&third.path, third.dev, third.ino).unwrap();
        assert!(!bridge.projects().iter().any(|p| p.workspace == first.path));
        drop(third_op);
        drop(two_op);
        let mut reservations = Vec::new();
        for n in 0..50 {
            reservations.push(if n % 2 == 0 {
                one.reserve(None).unwrap()
            } else {
                two.reserve(None).unwrap()
            });
        }
        assert_eq!(
            one.reserve(None).err().unwrap().to_string(),
            "process limit reached"
        );
        reservations.pop();
        assert!(one.reserve(None).is_ok());
    }

    #[tokio::test]
    async fn rejects_mismatched_directory_identity() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = Workspace::resolve(dir.path()).unwrap();
        let bridge = Bridge::new(
            "/unused".into(),
            Arc::new(File::open(dir.path()).unwrap()),
            false,
            false,
        );
        let result = bridge
            .request(
                &workspace.path,
                workspace.dev,
                workspace.ino.wrapping_add(1),
                Request::Status {
                    task_id: "invalid".into(),
                    cursor: None,
                    wait_secs: None,
                },
            )
            .await;
        assert_eq!(result.unwrap_err().to_string(), "workspace mismatch");
        assert!(bridge.projects().is_empty());
    }
}
