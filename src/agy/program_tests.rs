use super::{
    Bridge, Service, Workspace,
    hub::Request,
    limits::Limits,
    local::{BindConfig, request_at},
    program::{Program, StartError},
};
use serde_json::Value;
use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
};

const MISSING: &str = "agy executable not found in PATH";

const FAKE_AGY: &str = r##"#!/usr/bin/python3
import json, sys
if sys.argv[1] == 'usage':
    print(json.dumps({'status':'SUCCESS','num_turns':0,'command':{'data':{'groups':[{'name':'Gemini Models','buckets':[]}]}}}))
    sys.exit(0)
for line in sys.stdin:
    req = json.loads(line)
    method = req.get('method')
    if method == 'initialize': result = {'protocolVersion':1,'agentCapabilities':{}}
    elif method == 'session/new': result = {'sessionId':'created'}
    else: result = {}
    print(json.dumps({'jsonrpc':'2.0','id':req['id'],'result':result}), flush=True)
"##;

struct Rig {
    dir: tempfile::TempDir,
    workspace: Workspace,
    service: Service,
}

impl Rig {
    async fn start() -> Self {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("bin")).unwrap();
        fs::create_dir(dir.path().join("workspace")).unwrap();
        install(dir.path(), "a");
        symlink(dir.path().join("a/agy"), dir.path().join("bin/agy")).unwrap();
        let service = Service::bind(
            false,
            BindConfig {
                path: dir.path().join("bin").into_os_string(),
                state_dir: dir.path().join("state"),
            },
            Limits::default(),
        )
        .await
        .unwrap();
        let workspace = Workspace::resolve(&dir.path().join("workspace")).unwrap();
        Self {
            dir,
            workspace,
            service,
        }
    }

    async fn request(&self, request: Request) -> anyhow::Result<Value> {
        let socket = self.dir.path().join("state/agy/bridge.sock");
        tokio::time::timeout(
            crate::test_watchdog::TEST_WATCHDOG,
            request_at(&socket, &self.workspace, request),
        )
        .await
        .unwrap()
    }

    async fn error(&self, request: Request) -> String {
        self.request(request).await.unwrap_err().to_string()
    }
}

fn install(root: &Path, version: &str) -> PathBuf {
    let folder = root.join(version);
    fs::create_dir(&folder).unwrap();
    let program = folder.join("agy");
    fs::write(&program, FAKE_AGY).unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
    program
}

#[tokio::test]
async fn an_upgrade_that_removes_the_running_version_needs_no_restart() {
    let rig = Rig::start().await;
    let next = install(rig.dir.path(), "b");
    fs::remove_dir_all(rig.dir.path().join("a")).unwrap();
    fs::remove_file(rig.dir.path().join("bin/agy")).unwrap();
    symlink(next, rig.dir.path().join("bin/agy")).unwrap();
    let created = rig.request(Request::Create).await.unwrap();
    assert_eq!(created["session_id"], "created");
    let quota = rig.request(Request::Quota {}).await.unwrap();
    assert!(quota.to_string().contains("Gemini Models"), "{quota}");
    rig.service.stop().await;
}

#[tokio::test]
async fn a_missing_agy_is_named_and_releases_the_slot_and_session() {
    let rig = Rig::start().await;
    fs::remove_dir_all(rig.dir.path().join("a")).unwrap();
    assert_eq!(rig.error(Request::Create).await, MISSING);
    for _ in 0..2 {
        let resume = Request::Resume {
            session_id: "s".into(),
        };
        assert_eq!(rig.error(resume).await, MISSING);
    }
    assert_eq!(rig.error(Request::Quota {}).await, MISSING);
    let started = rig
        .request(Request::Send {
            session_id: "s".into(),
            message: "hello".into(),
            model: None,
            effort: None,
            timeout_secs: None,
        })
        .await
        .unwrap();
    let status = tokio::time::timeout(crate::test_watchdog::TEST_WATCHDOG, async {
        loop {
            let status = rig
                .request(Request::Status {
                    task_id: started["task_id"].as_str().unwrap().to_owned(),
                    cursor: None,
                    wait_secs: Some(1),
                    include_events: Some(false),
                    include_prompt: None,
                })
                .await
                .unwrap();
            if status["status"] != "running" {
                break status;
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(status["error"], MISSING, "{status}");
    assert_eq!(rig.service.bridge().screen(None).processes_in_use, 0);
    rig.service.stop().await;
}

#[tokio::test]
async fn a_missing_agy_removes_the_review_profile() {
    let dir = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(dir.path()).unwrap();
    let profiles = root.join("home/.gemini/antigravity-cli");
    for folder in [&profiles, &root.join("workspace")] {
        fs::create_dir_all(folder).unwrap();
    }
    for folder in ["home", "home/.gemini", "home/.gemini/antigravity-cli"] {
        fs::set_permissions(root.join(folder), fs::Permissions::from_mode(0o700)).unwrap();
    }
    let bridge = Bridge::new_with_home(root.join("agy"), false, false, Some(root.join("home")));
    let workspace = Workspace::resolve(&root.join("workspace")).unwrap();
    let error = bridge
        .request(
            &workspace.path,
            workspace.dev,
            workspace.ino,
            Request::CreateReview,
        )
        .await
        .unwrap_err();
    assert_eq!(error.to_string(), MISSING);
    assert_eq!(fs::read_dir(&profiles).unwrap().count(), 0);
    assert_eq!(bridge.screen(None).processes_in_use, 0);
}

#[test]
fn a_missing_interpreter_is_not_reported_as_a_missing_agy() {
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("agy");
    fs::write(&program, "#!/nonexistent-interpreter\n").unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
    let search = Program::Search(dir.path().as_os_str().to_owned());
    let started = search.start(&Default::default(), |_| {});
    assert_eq!(started.err(), Some(StartError::Failed));
}

#[tokio::test]
async fn serving_refuses_to_start_without_agy() {
    let dir = tempfile::tempdir().unwrap();
    let bound = Service::bind(
        false,
        BindConfig {
            path: dir.path().as_os_str().to_owned(),
            state_dir: dir.path().join("state"),
        },
        Limits::default(),
    )
    .await;
    assert_eq!(bound.err().unwrap().to_string(), MISSING);
}
