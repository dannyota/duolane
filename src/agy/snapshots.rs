use super::*;

impl Hub {
    pub(super) fn snapshot(&self, session: &Session) {
        let mut state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(pos) = state
            .snapshots
            .iter()
            .position(|(id, _)| id == &session.session_id)
        {
            state.snapshots.remove(pos);
        }
        if state.snapshots.len() >= 128 {
            let Some(pos) = state
                .snapshots
                .iter()
                .position(|(id, _)| !state.sessions.contains_key(id))
            else {
                return;
            };
            state.snapshots.remove(pos);
        }
        state
            .snapshots
            .push_back((session.session_id.clone(), session_json(session)));
    }

    pub(in crate::agy) fn remove_snapshot(&self, id: &str) {
        let mut state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
        state.snapshots.retain(|(key, _)| key != id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(id: &str, cwd: &std::path::Path, model: &str) -> Session {
        serde_json::from_value(json!({"session_id":id,"workspace":cwd,"title":null,"status":null,"last_activity":null,"model":model,"effort":"high","model_options":[model],"effort_options":["high"]})).unwrap()
    }

    #[tokio::test]
    async fn busy_lookup_uses_snapshot_and_missing_metadata_fails() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = std::fs::canonicalize(dir.path()).unwrap();
        let hub = Hub::new(
            dir.path().join("missing"),
            super::super::super::local::Workspace::resolve(&cwd).unwrap(),
            false,
        )
        .unwrap();
        let reservation = hub.reserve(Some("one")).unwrap();
        let request = || Request::GetSession {
            session_id: "one".into(),
        };
        assert_eq!(
            hub.request(request()).await.unwrap_err().to_string(),
            "session metadata not ready; try again"
        );
        hub.snapshot(&session("one", &cwd, "first"));
        let value = hub.request(request()).await.unwrap();
        assert_eq!(value["busy"], true);
        assert_eq!(value["model"], "first");
        hub.snapshot(&session("one", &cwd, "second"));
        assert_eq!(hub.request(request()).await.unwrap()["model"], "second");
        assert!(
            hub.request(Request::Resume {
                session_id: "one".into()
            })
            .await
            .unwrap_err()
            .to_string()
            .contains("session busy")
        );
        assert!(
            hub.request(Request::Send {
                session_id: "one".into(),
                message: "hello".into(),
                model: None,
                effort: None,
                timeout_secs: None
            })
            .await
            .unwrap_err()
            .to_string()
            .contains("session busy")
        );
        drop(reservation);
        hub.shutdown().await;
    }

    #[test]
    fn evicts_oldest_idle_snapshot_before_busy_snapshot() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = std::fs::canonicalize(dir.path()).unwrap();
        let hub = Hub::new(
            dir.path().join("missing"),
            super::super::super::local::Workspace::resolve(&cwd).unwrap(),
            false,
        )
        .unwrap();
        for i in 0..128 {
            hub.snapshot(&session(&i.to_string(), &cwd, "model"));
        }
        let reservation = hub.reserve(Some("0")).unwrap();
        hub.snapshot(&session("128", &cwd, "model"));
        let state = hub.inner.state.lock().unwrap();
        assert_eq!(state.snapshots.len(), 128);
        assert!(state.snapshots.iter().any(|(id, _)| id == "0"));
        assert!(!state.snapshots.iter().any(|(id, _)| id == "1"));
        drop(state);
        drop(reservation);
    }
}

#[cfg(test)]
mod integration_tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[tokio::test]
    async fn idle_get_session_resumes_with_confirmed_options() {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("peer");
        std::fs::write(&program, r##"#!/usr/bin/python3
import json, os, sys
for line in sys.stdin:
    request = json.loads(line)
    method = request.get('method')
    if method == 'initialize':
        result = {'protocolVersion': 1, 'agentCapabilities': {'sessionCapabilities': {'list': {}, 'resume': {}}}}
    elif method == 'session/list':
        result = {'sessions': [{'sessionId': 'one', 'cwd': os.getcwd()}]}
    elif method == 'session/resume':
        result = {'configOptions': [{'id':'model','category':'model','currentValue':'first','options':[{'value':'first'},{'value':'second'}]}]}
    else:
        result = {}
    if 'id' in request: print(json.dumps({'jsonrpc':'2.0','id':request['id'],'result':result}), flush=True)
"##).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
        let workspace = super::super::super::local::Workspace::resolve(dir.path()).unwrap();
        let hub = Hub::new(program, workspace, false).unwrap();
        let value = hub
            .request(Request::GetSession {
                session_id: "one".into(),
            })
            .await
            .unwrap();
        assert_eq!(value["busy"], false);
        assert_eq!(value["model"], "first");
        assert_eq!(value["model_options"], json!(["first", "second"]));
        hub.shutdown().await;
    }
}

#[cfg(test)]
mod turn_tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[tokio::test]
    async fn running_turn_exposes_confirmed_model_without_new_process() {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("peer");
        std::fs::write(&program, r##"#!/usr/bin/python3
import json, os, sys
with open('starts', 'a') as f: f.write('start\n')
for line in sys.stdin:
    request = json.loads(line)
    method = request.get('method')
    if method == 'initialize':
        result = {'protocolVersion': 1, 'agentCapabilities': {'sessionCapabilities': {'list': {}, 'resume': {}}}}
    elif method == 'session/list':
        result = {'sessions': [{'sessionId': 'one', 'cwd': os.getcwd()}]}
    elif method == 'session/resume':
        result = {'configOptions': [{'id':'model','category':'model','currentValue':'first','options':[{'value':'first'},{'value':'second'}]}]}
    elif method == 'session/set_config_option':
        result = {'configOptions': [{'id':'model','category':'model','currentValue':'second','options':[{'value':'first'},{'value':'second'}]}]}
    elif method == 'session/prompt':
        prompt_id = request['id']
        print(json.dumps({'jsonrpc':'2.0','method':'session/update','params':{'sessionId':'one','update':{'sessionUpdate':'agent_message_chunk','content':{'type':'text','text':'ready'}}}}), flush=True)
        continue
    elif method == 'session/cancel':
        print(json.dumps({'jsonrpc':'2.0','id':prompt_id,'result':{'stopReason':'cancelled'}}), flush=True)
        continue
    else:
        result = {}
    if 'id' in request: print(json.dumps({'jsonrpc':'2.0','id':request['id'],'result':result}), flush=True)
"##).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
        let workspace = super::super::super::local::Workspace::resolve(dir.path()).unwrap();
        let hub = Hub::new(program, workspace, false).unwrap();
        let task = hub
            .request(Request::Send {
                session_id: "one".into(),
                message: "hello".into(),
                model: Some("second".into()),
                effort: None,
                timeout_secs: None,
            })
            .await
            .unwrap();
        let id = task["task_id"].as_str().unwrap().to_owned();
        let status = hub
            .request(Request::Status {
                task_id: id.clone(),
                cursor: None,
                wait_secs: Some(30),
                include_events: None,
                include_prompt: None,
            })
            .await
            .unwrap();
        assert_eq!(status["status"], "running");
        assert!(!status["events"].as_array().unwrap().is_empty());
        let starts = std::fs::read_to_string(dir.path().join("starts")).unwrap();
        let value = hub
            .request(Request::GetSession {
                session_id: "one".into(),
            })
            .await
            .unwrap();
        assert_eq!(value["busy"], true);
        assert_eq!(value["model"], "second");
        assert_eq!(
            std::fs::read_to_string(dir.path().join("starts")).unwrap(),
            starts
        );
        hub.request(Request::Cancel { task_id: id }).await.unwrap();
        hub.shutdown().await;
    }
}

#[cfg(test)]
mod review_snapshot_tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::time::Duration;

    #[tokio::test]
    async fn review_mode_effort_is_visible_while_prompt_is_running() {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("peer");
        std::fs::write(&program, r##"#!/usr/bin/python3
import json, os, sys
for line in sys.stdin:
    request = json.loads(line)
    method = request.get('method')
    if method == 'initialize': result = {'protocolVersion':1,'agentCapabilities':{'sessionCapabilities':{'list':{},'resume':{}}}}
    elif method == 'session/list': result = {'sessions':[{'sessionId':'one','cwd':os.getcwd()}]}
    elif method == 'session/resume': result = {'configOptions':[{'id':'mode','category':'mode','currentValue':'other','options':[{'value':'other'},{'value':'default'}]},{'id':'effort','category':'thought_level','currentValue':'low','options':[{'value':'low'},{'value':'high'}]}]}
    elif method == 'session/set_config_option': result = {'configOptions':[{'id':'mode','category':'mode','currentValue':'default','options':[{'value':'other'},{'value':'default'}]},{'id':'effort','category':'thought_level','currentValue':'high','options':[{'value':'low'},{'value':'high'}]}]}
    elif method == 'session/prompt':
        prompt_id = request['id']
        print(json.dumps({'jsonrpc':'2.0','method':'session/update','params':{'sessionId':'one','update':{'sessionUpdate':'agent_message_chunk','content':{'type':'text','text':'ready'}}}}),flush=True)
        continue
    elif method == 'session/cancel':
        print(json.dumps({'jsonrpc':'2.0','id':prompt_id,'result':{'stopReason':'cancelled'}}),flush=True)
        continue
    else: result = {}
    if 'id' in request: print(json.dumps({'jsonrpc':'2.0','id':request['id'],'result':result}),flush=True)
"##).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
        let workspace = super::super::super::local::Workspace::resolve(dir.path()).unwrap();
        let (_home, home) = crate::agy::review_launch::tests::temp_home();
        let hub = Hub::new(program, workspace, false)
            .unwrap()
            .with_review_home(home);
        let task = hub
            .request(Request::SendReview {
                session_id: "one".into(),
                message: "hello".into(),
                model: None,
                effort: None,
                timeout_secs: None,
                review_policy: None,
            })
            .await
            .unwrap();
        let id = task["task_id"].as_str().unwrap().to_owned();
        let status = tokio::time::timeout(
            Duration::from_secs(20),
            hub.request(Request::Status {
                task_id: id.clone(),
                cursor: None,
                wait_secs: Some(30),
                include_events: None,
                include_prompt: None,
            }),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(status["status"], "running");
        let value = hub
            .request(Request::GetSession {
                session_id: "one".into(),
            })
            .await
            .unwrap();
        assert_eq!(value["effort"], "high");
        hub.request(Request::Cancel { task_id: id }).await.unwrap();
        hub.shutdown().await;
    }
}
