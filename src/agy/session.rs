#[path = "session_config.rs"]
mod config;

use super::acp;
use anyhow::{Result, anyhow, bail};
pub(super) use config::verify_turn;
use config::{
    apply_effort_response, apply_model_response, apply_review_mode_response, checked, optional,
    parse_config_options,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
pub(super) const DELETED_SESSION: &str = "session no longer exists in Antigravity; it may have been deleted. List sessions or create a new one.";

use std::{
    path::{Path, PathBuf},
    time::Duration,
};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Session {
    pub session_id: String,
    pub workspace: PathBuf,
    pub title: Option<String>,
    pub model: Option<String>,
    #[serde(default)]
    pub effort: Option<String>,
    pub status: Option<String>,
    pub last_activity: Option<String>,
    pub model_options: Vec<String>,
    #[serde(default)]
    pub effort_options: Vec<String>,
    #[serde(skip)]
    model_config_id: Option<String>,
    #[serde(skip)]
    effort_config_id: Option<String>,
    #[serde(skip)]
    mode_config_id: Option<String>,
    #[serde(skip)]
    mode_config_invalid: bool,
}

pub(super) fn session_json(s: &Session) -> Value {
    let title = s
        .title
        .as_ref()
        .filter(|title| !title.chars().any(char::is_control));
    json!({"session_id":s.session_id,"workspace":s.workspace,"model":s.model,"effort":s.effort,"title":title,"status":s.status,"last_activity":s.last_activity,"model_options":s.model_options,"effort_options":s.effort_options})
}

pub(super) struct Page {
    pub sessions: Vec<Session>,
    pub next_cursor: Option<String>,
    pub foreign_ids: Vec<String>,
}

pub(super) struct Connection {
    pub(super) client: acp::Client,
    cwd: PathBuf,
    list_supported: bool,
    resume_supported: bool,
    load_supported: bool,
    close_supported: bool,
}

fn capability(value: Option<&Value>) -> bool {
    value.is_some_and(|v| v.is_object())
}

fn session(id: String, cwd: &Path, value: &Value) -> Result<Session> {
    let mut result = Session {
        session_id: id,
        workspace: cwd.to_path_buf(),
        title: value
            .get("title")
            .and_then(Value::as_str)
            .filter(|v| !v.is_empty() && v.len() <= 1024)
            .map(str::to_owned),
        model: None,
        effort: None,
        status: None,
        last_activity: optional(value.get("updatedAt"), 128),
        model_options: Vec::new(),
        effort_options: Vec::new(),
        model_config_id: None,
        effort_config_id: None,
        mode_config_id: None,
        mode_config_invalid: false,
    };
    if let Some(parsed) = parse_config_options(value, None, None)? {
        result.model = parsed.model;
        result.model_options = parsed.model_options;
        result.model_config_id = parsed.model_config_id;
        result.effort = parsed.effort;
        result.effort_options = parsed.effort_options;
        result.effort_config_id = parsed.effort_config_id;
        result.mode_config_id = parsed.mode_config_id;
        result.mode_config_invalid = parsed.mode_config_invalid;
    }
    if result.model.is_none() {
        result.model = optional(value.pointer("/models/currentModelId"), 256);
    }
    Ok(result)
}

pub(super) type ResolutionValue = Option<Result<PathBuf, ()>>;
#[derive(Default)]
struct ResolverPool {
    paths: std::collections::HashMap<PathBuf, tokio::sync::watch::Receiver<ResolutionValue>>,
    other_jobs: usize,
}
impl ResolverPool {
    fn len(&self) -> usize {
        self.paths.len() + self.other_jobs
    }
}
fn in_flight() -> &'static std::sync::Mutex<ResolverPool> {
    static PATHS: std::sync::OnceLock<std::sync::Mutex<ResolverPool>> = std::sync::OnceLock::new();
    PATHS.get_or_init(Default::default)
}
struct Resolution(PathBuf);
impl Drop for Resolution {
    fn drop(&mut self) {
        in_flight()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .paths
            .remove(&self.0);
    }
}
struct OtherJob;
impl Drop for OtherJob {
    fn drop(&mut self) {
        let mut active = in_flight().lock().unwrap_or_else(|e| e.into_inner());
        active.other_jobs = active.other_jobs.saturating_sub(1);
    }
}
pub(super) fn start_path_resolution<F>(
    path: PathBuf,
    resolve: F,
) -> Option<tokio::sync::watch::Receiver<ResolutionValue>>
where
    F: FnOnce(PathBuf) -> std::io::Result<PathBuf> + Send + 'static,
{
    let mut active = in_flight().lock().unwrap_or_else(|e| e.into_inner());
    if let Some(existing) = active.paths.get(&path) {
        return Some(existing.clone());
    }
    if active.len() >= 1024 {
        return None;
    }
    let (sender, receiver) = tokio::sync::watch::channel(None);
    active.paths.insert(path.clone(), receiver.clone());
    let guard = Resolution(path.clone());
    tokio::task::spawn_blocking(move || {
        let _guard = guard;
        let result = resolve(path).map_err(|_| ());
        sender.send_replace(Some(result));
    });
    Some(receiver)
}
pub(super) fn spawn_resolver_job<T, F>(job: F) -> Option<tokio::sync::oneshot::Receiver<T>>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    let mut active = in_flight().lock().unwrap_or_else(|e| e.into_inner());
    if active.len() >= 1024 {
        return None;
    }
    active.other_jobs += 1;
    drop(active);
    let (sender, receiver) = tokio::sync::oneshot::channel();
    let guard = OtherJob;
    tokio::task::spawn_blocking(move || {
        let _guard = guard;
        let _ = sender.send(job());
    });
    Some(receiver)
}

async fn inventory_entries<F>(
    entries: &[Value],
    cwd: &Path,
    resolve: F,
) -> Result<(Vec<Session>, Vec<String>)>
where
    F: Fn(PathBuf) -> std::io::Result<PathBuf> + Clone + Send + 'static,
{
    let mut paths = std::collections::HashSet::new();
    for entry in entries {
        if let Some(path) = optional(entry.get("cwd"), 4096).map(PathBuf::from)
            && path.is_absolute()
            && path.as_os_str() != cwd.as_os_str()
        {
            paths.insert(path);
        }
    }
    let mut jobs = tokio::task::JoinSet::new();
    for path in paths {
        let Some(mut receiver) = start_path_resolution(path.clone(), resolve.clone()) else {
            continue;
        };
        jobs.spawn(async move {
            let result = receiver
                .wait_for(Option::is_some)
                .await
                .ok()
                .and_then(|value| value.clone());
            (path, result)
        });
    }
    let mut resolved = std::collections::HashMap::new();
    super::hub::tracked(async {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(1);
        while !jobs.is_empty() {
            match tokio::time::timeout_at(deadline, jobs.join_next()).await {
                Ok(Some(Ok((path, Some(Ok(actual)))))) => {
                    resolved.insert(path, actual);
                }
                Ok(Some(_)) => (),
                _ => break,
            }
        }
    })
    .await;
    let mut sessions = Vec::new();
    let mut foreign_ids = Vec::new();
    for entry in entries {
        let Some(id) = optional(entry.get("sessionId"), 256) else {
            continue;
        };
        let Some(workspace) = optional(entry.get("cwd"), 4096) else {
            foreign_ids.push(id);
            continue;
        };
        let path = Path::new(&workspace);
        if path.as_os_str() != cwd.as_os_str()
            && resolved.get(path).is_none_or(|actual| actual != cwd)
        {
            foreign_ids.push(id);
            continue;
        }
        sessions.push(session(id, cwd, entry)?);
    }
    Ok((sessions, foreign_ids))
}

impl Connection {
    #[cfg(test)]
    pub(super) fn start(
        program: &Path,
        cwd: &Path,
        workspace: &std::fs::File,
        review: bool,
    ) -> Result<Self> {
        Self::start_shared(
            &super::program::Program::Fixed(program.to_owned()),
            cwd,
            workspace,
            acp::Launch::normal(review),
            std::sync::Arc::new(super::children::Children::new()),
            None,
        )
    }
    pub(super) fn start_shared(
        program: &super::program::Program,
        cwd: &Path,
        workspace: &std::fs::File,
        launch: acp::Launch,
        children: std::sync::Arc<super::children::Children>,
        permit: Option<std::sync::Arc<super::children::ProcessPermit>>,
    ) -> Result<Self> {
        if cwd.to_str().is_none() {
            bail!("workspace must be UTF-8");
        }
        let client = acp::Client::start_shared(program, workspace, launch, children, permit)?;
        Ok(Self {
            client,
            cwd: cwd.to_path_buf(),
            list_supported: false,
            resume_supported: false,
            load_supported: false,
            close_supported: false,
        })
    }

    pub(super) async fn initialize(&mut self) -> Result<()> {
        let canonical = super::hub::tracked(tokio::fs::canonicalize(&self.cwd))
            .await
            .map_err(|_| anyhow!("invalid workspace"))?;
        if canonical != self.cwd {
            bail!("workspace changed; restart the service");
        }
        if self.cwd.to_str().is_none() {
            bail!("workspace must be UTF-8");
        }
        let initialized = match self
            .client
            .call(
                "initialize",
                json!({"protocolVersion": 1, "clientCapabilities": {}}),
            )
            .await
        {
            Ok(initialized) => initialized,
            Err(error) => return Err(self.client.review_initialize_error(error)),
        };
        if initialized.get("protocolVersion").and_then(Value::as_u64) != Some(1) {
            bail!("unsupported ACP version");
        }
        let capabilities = initialized.get("agentCapabilities").unwrap_or(&Value::Null);
        let sessions = capabilities.get("sessionCapabilities");
        self.list_supported = capability(sessions.and_then(|v| v.get("list")));
        self.resume_supported = capability(sessions.and_then(|v| v.get("resume")));
        self.load_supported =
            capabilities.get("loadSession").and_then(Value::as_bool) == Some(true);
        self.close_supported = capability(sessions.and_then(|v| v.get("close")));
        Ok(())
    }

    pub(super) async fn list(&mut self, cursor: Option<&str>) -> Result<Page> {
        if !self.list_supported {
            bail!("session list unsupported");
        }
        if cursor.is_some_and(|s| checked(&json!(s), 1024).is_none()) {
            bail!("invalid cursor");
        }
        let mut params = json!({"cwd": self.cwd});
        if let Some(cursor) = cursor {
            params["cursor"] = json!(cursor);
        }
        let response = self.client.call("session/list", params).await?;
        let entries = response
            .get("sessions")
            .and_then(Value::as_array)
            .ok_or_else(|| anyhow!("invalid session list"))?;
        if entries.len() > 1024 {
            bail!("session list exceeds limit");
        }
        let (sessions, foreign_ids) =
            inventory_entries(entries, &self.cwd, std::fs::canonicalize).await?;
        let next_cursor = match response.get("nextCursor") {
            None | Some(Value::Null) => None,
            Some(value) => {
                Some(checked(value, 1024).ok_or_else(|| anyhow!("invalid session cursor"))?)
            }
        };
        Ok(Page {
            sessions,
            next_cursor,
            foreign_ids,
        })
    }

    pub(super) async fn create(&mut self) -> Result<Session> {
        let response = self
            .client
            .call("session/new", json!({"cwd": self.cwd, "mcpServers": []}))
            .await?;
        let id = optional(response.get("sessionId"), 256)
            .ok_or_else(|| anyhow!("invalid session id"))?;
        self.client.bind_session(&id);
        session(id, &self.cwd, &response)
    }

    pub(super) async fn restore(&mut self, session_id: &str, replay: bool) -> Result<Session> {
        if checked(&json!(session_id), 256).is_none() {
            bail!("invalid session id");
        }
        let method = if replay {
            if !self.load_supported {
                bail!("session load unsupported");
            }
            "session/load"
        } else {
            if !self.resume_supported {
                bail!("session resume unsupported");
            }
            "session/resume"
        };
        self.client.bind_session(session_id);
        let response = self
            .client
            .call(
                method,
                json!({"sessionId": session_id, "cwd": self.cwd, "mcpServers": []}),
            )
            .await
            .map_err(|error| {
                if replay
                    && error
                        .downcast_ref::<acp::AcpError>()
                        .is_some_and(|e| e.code == -32002)
                {
                    anyhow!(DELETED_SESSION)
                } else {
                    error
                }
            })?;
        if response
            .get("sessionId")
            .is_some_and(|v| v.as_str() != Some(session_id))
        {
            bail!("session id mismatch");
        }
        session(session_id.to_owned(), &self.cwd, &response)
    }

    pub(super) fn can_load(&self) -> bool {
        self.load_supported
    }

    pub(super) async fn set_model(&mut self, session: &mut Session, model: &str) -> Result<()> {
        if session.workspace != self.cwd
            || !session.model_options.iter().any(|option| option == model)
        {
            bail!("model not advertised");
        }
        let config = session
            .model_config_id
            .clone()
            .ok_or_else(|| anyhow!("model configuration unavailable"))?;
        let response = self
            .client
            .call(
                "session/set_config_option",
                json!({"sessionId": session.session_id, "configId": config, "value": model}),
            )
            .await?;
        apply_model_response(session, &config, model, &response)
    }

    pub(super) async fn set_effort(
        &mut self,
        session: &mut Session,
        requested: &str,
    ) -> Result<String> {
        if session.workspace != self.cwd {
            bail!("effort not offered");
        }
        let levels = ["low", "medium", "high", "xhigh", "max"];
        let effort = if session
            .effort_options
            .iter()
            .any(|option| option == requested)
        {
            requested.to_owned()
        } else {
            let rank = levels
                .iter()
                .position(|level| *level == requested)
                .ok_or_else(|| anyhow!("effort not offered"))?;
            levels[..=rank]
                .iter()
                .rev()
                .find(|level| {
                    session
                        .effort_options
                        .iter()
                        .any(|option| option == **level)
                })
                .ok_or_else(|| anyhow!("effort not offered"))?
                .to_string()
        };
        let Some(config) = session.effort_config_id.clone() else {
            bail!("effort not offered");
        };
        let response = self
            .client
            .call(
                "session/set_config_option",
                json!({"sessionId": session.session_id, "configId": config, "value": effort}),
            )
            .await?;
        apply_effort_response(session, &config, &effort, &response)?;
        Ok(effort)
    }

    pub(super) async fn set_review_mode(&mut self, session: &mut Session) -> Result<()> {
        if session.mode_config_invalid {
            bail!("invalid mode configuration");
        }
        let Some(config) = session.mode_config_id.clone() else {
            bail!("review mode unavailable");
        };
        let response = self
            .client
            .call(
                "session/set_config_option",
                json!({"sessionId":session.session_id,"configId":config,"value":"default"}),
            )
            .await?;
        apply_review_mode_response(session, &config, &response)?;
        self.client.confirm_review_mode(&config);
        Ok(())
    }

    pub(super) async fn close(&mut self, session_id: &str) {
        if self.close_supported && checked(&json!(session_id), 256).is_some() {
            let _ = tokio::time::timeout(
                Duration::from_secs(2),
                self.client
                    .call("session/close", json!({"sessionId": session_id})),
            )
            .await;
        }
    }
}

impl super::hub::Hub {
    pub(super) async fn restore_checked(
        &self,
        conn: &mut Connection,
        id: &str,
        replay: bool,
        remembered: bool,
        deadline: tokio::time::Instant,
    ) -> Result<Session> {
        if remembered && !self.is_remembered(id) {
            bail!("session not found");
        }
        let result = conn.restore(id, replay).await;
        let result = match result {
            Err(error) if remembered && conn.can_load() && error.to_string() != DELETED_SESSION => {
                if tokio::time::Instant::now() >= deadline {
                    return Err(error);
                }
                let probe = tokio::time::timeout_at(deadline, async {
                    self.check_workspace().await?;
                    if !self.is_remembered(id) || tokio::time::Instant::now() >= deadline {
                        return Ok::<_, anyhow::Error>(None);
                    }
                    Ok(Some(conn.restore(id, true).await))
                })
                .await;
                match probe {
                    Ok(Ok(Some(Err(probe)))) if probe.to_string() == DELETED_SESSION => Err(probe),
                    _ => Err(error),
                }
            }
            other => other,
        };
        if result
            .as_ref()
            .is_err_and(|e| e.to_string() == DELETED_SESSION)
        {
            self.forget(id);
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn malformed_mode_does_not_break_regular_session_parsing() {
        let data = json!({"configOptions":[{"category":"mode","options":[{"value":"default"}]}]});
        let session = session("s".into(), Path::new("/project"), &data).unwrap();
        assert!(session.mode_config_invalid);
    }

    #[test]
    fn effort_option_parses_and_rejects_ambiguous_configuration() {
        let data = json!({"configOptions":[{"id":"thought_level","type":"select","currentValue":"high","options":[{"value":"low"},{"value":"medium"},{"value":"high"},{"value":"xhigh"}]}]});
        let parsed = session("s".into(), Path::new("/project"), &data).unwrap();
        assert_eq!(parsed.effort.as_deref(), Some("high"));
        assert_eq!(parsed.effort_options, ["low", "medium", "high", "xhigh"]);
        assert_eq!(parsed.effort_config_id.as_deref(), Some("thought_level"));
        let duplicate = json!({"configOptions":[{"id":"thought_level","category":"thought_level","options":[{"value":"high"}]},{"id":"effort2","category":"thought_level","options":[{"value":"low"}]}]});
        assert_eq!(
            session("s".into(), Path::new("/project"), &duplicate)
                .unwrap_err()
                .to_string(),
            "ambiguous effort configuration"
        );
    }

    #[tokio::test]
    async fn inventory_fast_path_and_stalled_foreign_path() {
        let cwd = Path::new("/healthy");
        let exact = vec![json!({"sessionId":"exact", "cwd":"/healthy"})];
        assert_eq!(
            inventory_entries(&exact, cwd, |_| panic!("must not resolve exact path"))
                .await
                .unwrap()
                .0
                .len(),
            1
        );
        let (tx, rx) = std::sync::mpsc::channel();
        let rx = std::sync::Arc::new(std::sync::Mutex::new(rx));
        let started = tokio::time::Instant::now();
        let entries = vec![
            json!({"sessionId":"foreign", "cwd":"/stalled"}),
            json!({"sessionId":"local", "cwd":"/healthy"}),
        ];
        let (sessions, foreign) = inventory_entries(&entries, cwd, move |_| {
            let _ = rx.lock().unwrap().recv();
            Ok("/healthy".into())
        })
        .await
        .unwrap();
        assert!(started.elapsed() < Duration::from_secs(2));
        assert_eq!(foreign, ["foreign"]);
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].session_id, "local");
        tx.send(()).unwrap();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn repeated_stalled_paths_share_one_bounded_resolution() {
        use std::sync::{
            Arc, Mutex,
            atomic::{AtomicUsize, Ordering},
        };
        let cwd = Path::new("/healthy");
        let mut entries = (0..20)
            .map(|n| json!({"sessionId":format!("foreign{n}"), "cwd":"/stall-round4"}))
            .collect::<Vec<_>>();
        entries.push(json!({"sessionId":"local", "cwd":"/healthy"}));
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        let release_rx = Arc::new(Mutex::new(release_rx));
        let calls = Arc::new(AtomicUsize::new(0));
        let resolver = {
            let calls = calls.clone();
            let release_rx = release_rx.clone();
            move |_| {
                calls.fetch_add(1, Ordering::AcqRel);
                let _ = release_rx.lock().unwrap().recv();
                Ok("/healthy".into())
            }
        };
        let first = tokio::time::timeout(
            Duration::from_millis(1500),
            inventory_entries(&entries, cwd, resolver.clone()),
        )
        .await;
        if first.is_err() {
            drop(release_tx);
        } else {
            let (sessions, foreign) = first.unwrap().unwrap();
            assert_eq!(sessions.len(), 1);
            assert_eq!(foreign.len(), 20);
            let (_, foreign) = inventory_entries(&entries, cwd, resolver).await.unwrap();
            assert_eq!(foreign.len(), 20);
            assert_eq!(calls.load(Ordering::Acquire), 1);
            drop(release_tx);
            return;
        }
        panic!("inventory exceeded deadline");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn concurrent_inventory_waits_for_shared_resolution() {
        use std::sync::{
            Arc, Mutex,
            atomic::{AtomicUsize, Ordering},
        };
        let entries = vec![json!({"sessionId":"local", "cwd":"/shared-resolver-round5"})];
        let calls = Arc::new(AtomicUsize::new(0));
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        let release_rx = Arc::new(Mutex::new(release_rx));
        let resolver = {
            let calls = calls.clone();
            move |_| {
                calls.fetch_add(1, Ordering::AcqRel);
                let _ = started_tx.send(());
                let _ = release_rx.lock().unwrap().recv();
                Ok("/healthy".into())
            }
        };
        let first_entries = entries.clone();
        let first_resolver = resolver.clone();
        let first = tokio::spawn(async move {
            inventory_entries(&first_entries, Path::new("/healthy"), first_resolver)
                .await
                .unwrap()
        });
        tokio::task::spawn_blocking(move || started_rx.recv().unwrap())
            .await
            .unwrap();
        let second = tokio::spawn(async move {
            inventory_entries(&entries, Path::new("/healthy"), resolver)
                .await
                .unwrap()
        });
        tokio::time::sleep(Duration::from_millis(50)).await;
        release_tx.send(()).unwrap();
        let first = first.await.unwrap();
        let second = second.await.unwrap();
        assert_eq!(calls.load(Ordering::Acquire), 1);
        assert_eq!(first.0.len(), 1);
        assert_eq!(second.0.len(), 1);
    }

    #[tokio::test]
    async fn connection_filters_workspaces_and_applies_advertised_model() {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("peer");
        std::fs::write(&program, r##"#!/usr/bin/python3
import json, os, sys
model = 'small'
effort = 'high'
def config_options():
    levels = ['low', 'medium', 'high', 'xhigh'] if model == 'small' else ['low', 'medium', 'high']
    return [
        {'id': 'model', 'category': 'model', 'currentValue': model, 'options': [{'value': 'small', 'name': 'Small'}, {'value': 'large', 'name': 'Large'}]},
        {'id': 'thought_level', 'category': 'thought_level', 'type': 'select', 'currentValue': effort, 'options': [{'value': v} for v in levels]},
    ]
for line in sys.stdin:
    req = json.loads(line)
    method = req.get('method')
    params = req.get('params', {})
    if method == 'initialize':
        result = {'protocolVersion': 1, 'agentCapabilities': {'loadSession': True, 'sessionCapabilities': {'list': {}, 'resume': {}, 'close': {}}}}
    elif method == 'session/list':
        result = {'sessions': [{'sessionId': 'local', 'cwd': os.getcwd(), 'title': 'Notes'}, {'sessionId': 'other', 'cwd': '/'}], 'nextCursor': 'next'}
    elif method in ('session/new', 'session/resume', 'session/load'):
        model = 'small'
        effort = 'high'
        result = {'sessionId': params.get('sessionId', 'new'), 'configOptions': config_options()}
    elif method == 'session/set_config_option':
        if params.get('sessionId') != 'new':
            sys.exit(1)
        if params.get('configId') == 'model':
            if params.get('value') not in ('small', 'large'):
                sys.exit(1)
            model = params['value']
            result = {'configOptions': config_options()}
        elif params.get('configId') == 'thought_level':
            if params.get('value') == 'low':
                result = {'configOptions': [{'id': 'thought_level', 'category': 'thought_level', 'currentValue': 'high', 'options': [{'value': 'low'}, {'value': 'medium'}, {'value': 'high'}]}]}
            else:
                effort = params['value']
                result = {'configOptions': config_options()}
        else:
            sys.exit(1)
    elif method == 'session/close':
        result = {}
    else:
        sys.exit(1)
    if 'id' in req:
        print(json.dumps({'jsonrpc': '2.0', 'id': req['id'], 'result': result}), flush=True)
"##).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
        let cwd = std::fs::canonicalize(dir.path()).unwrap();
        let mut conn =
            Connection::start(&program, &cwd, &std::fs::File::open(&cwd).unwrap(), true).unwrap();
        conn.initialize().await.unwrap();
        let page = conn.list(None).await.unwrap();
        assert_eq!(page.sessions.len(), 1);
        assert_eq!(page.sessions[0].session_id, "local");
        assert_eq!(page.foreign_ids, ["other"]);
        assert_eq!(page.next_cursor.as_deref(), Some("next"));
        let restored = conn.restore("local", false).await.unwrap();
        assert_eq!(restored.session_id, "local");
        assert_eq!(
            conn.restore("local", true).await.unwrap().session_id,
            "local"
        );
        let mut session = conn.create().await.unwrap();
        assert_eq!(session.model.as_deref(), Some("small"));
        assert_eq!(session.effort.as_deref(), Some("high"));
        assert_eq!(session.effort_options, ["low", "medium", "high", "xhigh"]);
        assert!(
            conn.set_model(&mut session, "not-advertised")
                .await
                .is_err()
        );
        conn.set_model(&mut session, "large").await.unwrap();
        assert_eq!(session.model.as_deref(), Some("large"));
        assert_eq!(session.effort.as_deref(), Some("high"));
        assert_eq!(session.effort_options, ["low", "medium", "high"]);
        conn.set_effort(&mut session, "xhigh").await.unwrap();
        assert_eq!(session.effort.as_deref(), Some("high"));
        assert_eq!(
            conn.set_effort(&mut session, "unknown")
                .await
                .unwrap_err()
                .to_string(),
            "effort not offered"
        );
        let options = session.effort_options.clone();
        session.effort_options = vec!["high".into()];
        assert_eq!(
            conn.set_effort(&mut session, "low")
                .await
                .unwrap_err()
                .to_string(),
            "effort not offered"
        );
        session.effort_options = vec!["low".into()];
        assert_eq!(
            conn.set_effort(&mut session, "medium")
                .await
                .unwrap_err()
                .to_string(),
            "effort confirmation failed"
        );
        session.effort_options = options;
        conn.set_effort(&mut session, "medium").await.unwrap();
        assert_eq!(session.effort.as_deref(), Some("medium"));
        assert_eq!(
            conn.set_effort(&mut session, "low")
                .await
                .unwrap_err()
                .to_string(),
            "effort confirmation failed"
        );
        assert_eq!(session.effort.as_deref(), Some("medium"));
        conn.close("new").await;
        conn.client.stop().await.unwrap();
    }

    #[tokio::test]
    async fn set_effort_propagates_mode_config_updates() {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("peer");
        std::fs::write(&program, r##"#!/usr/bin/python3
import json, sys
for line in sys.stdin:
    req = json.loads(line)
    method = req.get('method')
    params = req.get('params', {})
    if method == 'initialize':
        result = {'protocolVersion': 1, 'agentCapabilities': {'sessionCapabilities': {}}}
    elif method == 'session/new':
        result = {'sessionId': 'new', 'configOptions': [
            {'id': 'thought_level', 'category': 'thought_level', 'currentValue': 'high', 'options': [{'value': 'medium'}, {'value': 'high'}]},
            {'id': 'mode-v1', 'category': 'mode', 'options': [{'value': 'default'}]},
        ]}
    elif method == 'session/set_config_option':
        if params == {'sessionId': 'new', 'configId': 'thought_level', 'value': 'medium'}:
            result = {'configOptions': [
                {'id': 'thought_level', 'category': 'thought_level', 'currentValue': 'medium', 'options': [{'value': 'medium'}, {'value': 'high'}]},
                {'id': 'mode-v2', 'category': 'mode', 'options': [{'value': 'default'}]},
            ]}
        elif params == {'sessionId': 'new', 'configId': 'mode-v2', 'value': 'default'}:
            result = {'configOptions': [{'id': 'mode-v2', 'currentValue': 'default'}]}
        elif params == {'sessionId': 'new', 'configId': 'thought_level', 'value': 'high'}:
            result = {'configOptions': [
                {'id': 'thought_level', 'category': 'thought_level', 'currentValue': 'high', 'options': [{'value': 'medium'}, {'value': 'high'}]},
                {'category': 'mode', 'options': [{'value': 'default'}]},
            ]}
        else:
            sys.exit(1)
    else:
        sys.exit(1)
    if 'id' in req:
        print(json.dumps({'jsonrpc': '2.0', 'id': req['id'], 'result': result}), flush=True)
"##).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
        let cwd = std::fs::canonicalize(dir.path()).unwrap();
        let mut conn =
            Connection::start(&program, &cwd, &std::fs::File::open(&cwd).unwrap(), true).unwrap();
        conn.initialize().await.unwrap();
        let mut session = conn.create().await.unwrap();
        conn.set_effort(&mut session, "medium").await.unwrap();
        conn.set_review_mode(&mut session).await.unwrap();
        conn.set_effort(&mut session, "high").await.unwrap();
        assert_eq!(
            conn.set_review_mode(&mut session)
                .await
                .unwrap_err()
                .to_string(),
            "invalid mode configuration"
        );
        conn.client.stop().await.unwrap();
    }

    #[tokio::test]
    async fn set_model_requires_matching_config_id_and_current_value() {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("peer");
        std::fs::write(&program, r##"#!/usr/bin/python3
import json, sys
for line in sys.stdin:
    req = json.loads(line)
    method = req.get('method')
    params = req.get('params', {})
    if method == 'initialize':
        result = {'protocolVersion': 1, 'agentCapabilities': {'sessionCapabilities': {}}}
    elif method == 'session/new':
        result = {'sessionId': 'new', 'configOptions': [
            {'id': 'model', 'category': 'model', 'currentValue': 'small', 'options': [{'value': 'small'}, {'value': 'mismatch'}, {'value': 'empty'}, {'value': 'wrong-id'}, {'value': 'duplicate-id'}, {'value': 'confirmed'}]},
            {'id': 'thought_level', 'category': 'thought_level', 'currentValue': 'high', 'options': [{'value': 'high'}, {'value': 'xhigh'}]},
            {'id': 'mode-v1', 'category': 'mode', 'options': [{'value': 'default'}]},
        ]}
    elif method == 'session/set_config_option':
        value = params.get('value')
        if params.get('configId') == 'mode-v2':
            result = {'configOptions': [{'id': 'mode-v2', 'currentValue': 'default'}]}
        elif value == 'mismatch':
            result = {'configOptions': [{'id': 'model', 'category': 'model', 'currentValue': 'small', 'options': [{'value': 'small'}, {'value': 'mismatch'}]}]}
        elif value == 'empty':
            result = {}
        elif value == 'wrong-id':
            result = {'configOptions': [{'id': 'other-model', 'category': 'model', 'currentValue': 'wrong-id', 'options': [{'value': 'wrong-id'}]}]}
        elif value == 'duplicate-id':
            result = {'configOptions': [
                {'id': 'model', 'category': 'model', 'currentValue': 'duplicate-id', 'options': [{'value': 'duplicate-id'}]},
                {'id': 'model', 'currentValue': 'small'},
            ]}
        elif value == 'confirmed':
            result = {'configOptions': [
                {'id': 'model', 'category': 'model', 'currentValue': 'confirmed', 'options': [{'value': 'small'}, {'value': 'confirmed'}]},
                {'id': 'thought_level', 'category': 'thought_level', 'currentValue': 'medium', 'options': [{'value': 'low'}, {'value': 'medium'}]},
                {'id': 'mode-v2', 'category': 'mode', 'options': [{'value': 'default'}]},
            ]}
        else:
            sys.exit(1)
    else:
        sys.exit(1)
    if 'id' in req:
        print(json.dumps({'jsonrpc': '2.0', 'id': req['id'], 'result': result}), flush=True)
"##).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
        let cwd = std::fs::canonicalize(dir.path()).unwrap();
        let mut conn =
            Connection::start(&program, &cwd, &std::fs::File::open(&cwd).unwrap(), true).unwrap();
        conn.initialize().await.unwrap();
        let mut session = conn.create().await.unwrap();
        for rejected in ["mismatch", "empty", "wrong-id", "duplicate-id"] {
            assert_eq!(
                conn.set_model(&mut session, rejected)
                    .await
                    .unwrap_err()
                    .to_string(),
                "model confirmation failed"
            );
            assert_eq!(session.model.as_deref(), Some("small"));
            assert_eq!(session.effort.as_deref(), Some("high"));
            assert_eq!(session.effort_options, ["high", "xhigh"]);
        }
        conn.set_model(&mut session, "confirmed").await.unwrap();
        assert_eq!(session.model.as_deref(), Some("confirmed"));
        assert_eq!(session.effort.as_deref(), Some("medium"));
        assert_eq!(session.effort_options, ["low", "medium"]);
        conn.set_review_mode(&mut session).await.unwrap();
        conn.client.stop().await.unwrap();
    }

    #[tokio::test]
    async fn effort_and_review_mode_track_model_effort_and_reject_duplicate_ids() {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("peer");
        std::fs::write(&program, r##"#!/usr/bin/python3
import json, sys
mode_step = 0
for line in sys.stdin:
    req = json.loads(line)
    method = req.get('method')
    params = req.get('params', {})
    if method == 'initialize':
        result = {'protocolVersion': 1, 'agentCapabilities': {'sessionCapabilities': {}}}
    elif method == 'session/new':
        result = {'sessionId': 'new', 'configOptions': [
            {'id': 'model-cfg', 'category': 'model', 'currentValue': 'large', 'options': [{'value': 'small'}, {'value': 'large'}]},
            {'id': 'effort-cfg', 'category': 'thought_level', 'currentValue': 'high', 'options': [{'value': 'dup'}, {'value': 'delta'}, {'value': 'drift'}]},
            {'id': 'mode-cfg', 'category': 'mode', 'options': [{'value': 'default'}]},
        ]}
    elif method == 'session/set_config_option':
        if params.get('configId') == 'effort-cfg':
            value = params.get('value')
            if value == 'dup':
                result = {'configOptions': [
                    {'id': 'effort-cfg', 'category': 'thought_level', 'currentValue': 'dup'},
                    {'id': 'effort-cfg', 'currentValue': 'high'},
                ]}
            elif value == 'delta':
                result = {'configOptions': [
                    {'id': 'effort-cfg', 'category': 'thought_level', 'currentValue': 'delta'},
                ]}
            elif value == 'drift':
                result = {'configOptions': [
                    {'id': 'model-cfg', 'currentValue': 'small'},
                    {'id': 'effort-cfg', 'category': 'thought_level', 'currentValue': 'drift'},
                ]}
            else:
                sys.exit(1)
        elif params.get('configId') == 'mode-cfg':
            mode_step += 1
            if mode_step == 1:
                result = {'configOptions': [{'id': 'mode-cfg', 'currentValue': 'default'}]}
            elif mode_step == 2:
                result = {'configOptions': [
                    {'id': 'mode-cfg', 'currentValue': 'default'},
                    {'id': 'model-cfg', 'currentValue': 'small'},
                    {'id': 'effort-cfg', 'currentValue': 'high'},
                ]}
            else:
                sys.exit(1)
        else:
            sys.exit(1)
    else:
        sys.exit(1)
    if 'id' in req:
        print(json.dumps({'jsonrpc': '2.0', 'id': req['id'], 'result': result}), flush=True)
"##).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
        let cwd = std::fs::canonicalize(dir.path()).unwrap();
        let mut conn =
            Connection::start(&program, &cwd, &std::fs::File::open(&cwd).unwrap(), true).unwrap();
        conn.initialize().await.unwrap();
        let mut session = conn.create().await.unwrap();
        assert_eq!(
            conn.set_effort(&mut session, "dup")
                .await
                .unwrap_err()
                .to_string(),
            "effort confirmation failed"
        );
        conn.set_effort(&mut session, "delta").await.unwrap();
        assert_eq!(session.model.as_deref(), Some("large"));
        assert_eq!(session.effort.as_deref(), Some("delta"));
        conn.set_review_mode(&mut session).await.unwrap();
        assert_eq!(session.model.as_deref(), Some("large"));
        assert_eq!(session.effort.as_deref(), Some("delta"));
        assert!(verify_turn(&session, Some("large"), Some("delta")).is_ok());

        conn.set_review_mode(&mut session).await.unwrap();
        assert_eq!(session.model.as_deref(), Some("small"));
        assert_eq!(session.effort.as_deref(), Some("high"));
        assert_eq!(
            verify_turn(&session, Some("large"), Some("delta"))
                .unwrap_err()
                .to_string(),
            "model confirmation failed"
        );
        assert_eq!(
            verify_turn(&session, Some("small"), Some("delta"))
                .unwrap_err()
                .to_string(),
            "effort confirmation failed"
        );

        session.model = Some("large".into());
        conn.set_effort(&mut session, "drift").await.unwrap();
        assert_eq!(session.model.as_deref(), Some("small"));
        assert_eq!(
            verify_turn(&session, Some("large"), Some("drift"))
                .unwrap_err()
                .to_string(),
            "model confirmation failed"
        );
        conn.client.stop().await.unwrap();
    }
}
