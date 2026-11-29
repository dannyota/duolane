use super::acp;
use anyhow::{Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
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
    pub status: Option<String>,
    pub last_activity: Option<String>,
    pub model_options: Vec<String>,
    #[serde(skip)]
    model_config_id: Option<String>,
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

fn checked(value: &Value, max: usize) -> Option<String> {
    let value = value.as_str()?;
    if value.is_empty() || value.len() > max || value.chars().any(char::is_control) {
        return None;
    }
    Some(value.to_owned())
}

fn optional(value: Option<&Value>, max: usize) -> Option<String> {
    value.and_then(|v| checked(v, max))
}

fn capability(value: Option<&Value>) -> bool {
    value.is_some_and(|v| v.is_object())
}

fn session(id: String, cwd: &Path, value: &Value) -> Result<Session> {
    let mut result = Session {
        session_id: id,
        workspace: cwd.to_path_buf(),
        title: optional(value.get("title"), 1024),
        model: None,
        status: None,
        last_activity: optional(value.get("updatedAt"), 128),
        model_options: Vec::new(),
        model_config_id: None,
    };
    if let Some(options) = value.get("configOptions").and_then(Value::as_array) {
        if options.len() > 128 {
            bail!("too many session options");
        }
        for option in options {
            if option.get("category").and_then(Value::as_str) != Some("model") {
                continue;
            }
            if result.model_config_id.is_some() {
                bail!("ambiguous model configuration");
            }
            result.model_config_id = Some(
                optional(option.get("id"), 256)
                    .ok_or_else(|| anyhow!("invalid model configuration"))?,
            );
            result.model = optional(option.get("currentValue"), 256);
            if let Some(choices) = option.get("options").and_then(Value::as_array) {
                if choices.len() > 256 {
                    bail!("too many model options");
                }
                for choice in choices {
                    if let Some(value) = optional(choice.get("value"), 256) {
                        result.model_options.push(value);
                    } else if let Some(group) = choice.get("options").and_then(Value::as_array) {
                        if result.model_options.len() + group.len() > 256 {
                            bail!("too many model options");
                        }
                        for item in group {
                            if let Some(value) = optional(item.get("value"), 256) {
                                result.model_options.push(value);
                            }
                        }
                    }
                }
            }
        }
    }
    if result.model.is_none() {
        result.model = optional(value.pointer("/models/currentModelId"), 256);
    }
    Ok(result)
}

impl Connection {
    pub(super) fn start(program: &Path, cwd: &Path, workspace: &std::fs::File) -> Result<Self> {
        if cwd.to_str().is_none() {
            bail!("workspace must be UTF-8");
        }
        let client = acp::Client::start(program, workspace)?;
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
        let canonical = tokio::fs::canonicalize(&self.cwd)
            .await
            .map_err(|_| anyhow!("invalid workspace"))?;
        if canonical != self.cwd {
            bail!("workspace changed; restart the service");
        }
        if self.cwd.to_str().is_none() {
            bail!("workspace must be UTF-8");
        }
        let initialized = self
            .client
            .call(
                "initialize",
                json!({"protocolVersion": 1, "clientCapabilities": {}}),
            )
            .await?;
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
            if !path.is_absolute() {
                foreign_ids.push(id);
                continue;
            }
            let Ok(workspace) = tokio::fs::canonicalize(path).await else {
                foreign_ids.push(id);
                continue;
            };
            if workspace != self.cwd {
                foreign_ids.push(id);
                continue;
            }
            sessions.push(session(id, &self.cwd, entry)?);
        }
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
        let response = self
            .client
            .call(
                method,
                json!({"sessionId": session_id, "cwd": self.cwd, "mcpServers": []}),
            )
            .await?;
        if response
            .get("sessionId")
            .is_some_and(|v| v.as_str() != Some(session_id))
        {
            bail!("session id mismatch");
        }
        session(session_id.to_owned(), &self.cwd, &response)
    }

    pub(super) async fn set_model(&mut self, session: &mut Session, model: &str) -> Result<()> {
        if session.workspace != self.cwd
            || !session.model_options.iter().any(|option| option == model)
        {
            bail!("model not advertised");
        }
        let config = session
            .model_config_id
            .as_deref()
            .ok_or_else(|| anyhow!("model configuration unavailable"))?;
        self.client
            .call(
                "session/set_config_option",
                json!({"sessionId": session.session_id, "configId": config, "value": model}),
            )
            .await?;
        session.model = Some(model.to_owned());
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[tokio::test]
    async fn connection_filters_workspaces_and_applies_advertised_model() {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("peer");
        std::fs::write(&program, r##"#!/usr/bin/python3
import json, os, sys
for line in sys.stdin:
    req = json.loads(line)
    method = req.get('method')
    params = req.get('params', {})
    if method == 'initialize':
        result = {'protocolVersion': 1, 'agentCapabilities': {'loadSession': True, 'sessionCapabilities': {'list': {}, 'resume': {}, 'close': {}}}}
    elif method == 'session/list':
        result = {'sessions': [{'sessionId': 'local', 'cwd': os.getcwd(), 'title': 'Notes'}, {'sessionId': 'other', 'cwd': '/'}], 'nextCursor': 'next'}
    elif method in ('session/new', 'session/resume', 'session/load'):
        result = {'sessionId': params.get('sessionId', 'new'), 'configOptions': [{'id': 'model', 'category': 'model', 'currentValue': 'small', 'options': [{'value': 'small', 'name': 'Small'}, {'value': 'large', 'name': 'Large'}]}]}
    elif method == 'session/set_config_option':
        if params != {'sessionId': 'new', 'configId': 'model', 'value': 'large'}:
            sys.exit(1)
        result = {}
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
            Connection::start(&program, &cwd, &std::fs::File::open(&cwd).unwrap()).unwrap();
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
        assert!(
            conn.set_model(&mut session, "not-advertised")
                .await
                .is_err()
        );
        conn.set_model(&mut session, "large").await.unwrap();
        assert_eq!(session.model.as_deref(), Some("large"));
        conn.close("new").await;
        conn.client.stop().await.unwrap();
    }
}
