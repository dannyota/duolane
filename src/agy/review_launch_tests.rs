use super::super::{Bridge, hub::Request, local::Workspace};
use serde_json::Value;
use std::{
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    time::Duration,
};

const AGENT: &str = r##"#!/usr/bin/python3
import json, os, sys, time
home = os.environ['HOME']
argv = sys.argv[1:]
if argv[:1] == ['usage']:
    open(os.path.join(os.path.dirname(os.path.abspath(__file__)), 'usage-called'), 'w').close()
    sys.exit(1)
with open('launch', 'w') as f:
    f.write(json.dumps({'args': argv, 'home': home, 'pid': os.getpid()}))
profile = None
if '--cli_dir_name' in argv and os.path.exists('reject-profile-flag'):
    sys.exit(2)
if '--cli_dir_name' in argv:
    profile = os.path.join(home, '.gemini', 'antigravity-cli', argv[argv.index('--cli_dir_name') + 1])
def model():
    return {'id': 'model', 'category': 'model', 'currentValue': 'first', 'options': [{'value': 'first'}, {'value': 'second'}]}
def emit(update, session='one'):
    print(json.dumps({'jsonrpc': '2.0', 'method': 'session/update', 'params': {'sessionId': session, 'update': update}}), flush=True)
def write_call(kind, status):
    return {'sessionUpdate': kind, 'toolCallId': 'w', 'name': 'write_file', 'kind': 'edit', 'status': status, 'rawInput': {'Path': '/x', 'Content': 'y'}}
def split_emit(update, session='one'):
    text = json.dumps({'jsonrpc': '2.0', 'method': 'session/update', 'params': {'sessionId': session, 'update': update}}) + '\n'
    half = len(text) // 2
    sys.stdout.write(text[:half])
    sys.stdout.flush()
    time.sleep(0.2)
    sys.stdout.write(text[half:])
    sys.stdout.flush()
def read_call(status, kind='tool_call_update'):
    path = os.path.join(os.getcwd(), 'notes.txt')
    return {'sessionUpdate': kind, 'toolCallId': 'r', 'name': 'read_file', 'kind': 'read', 'status': status, 'rawInput': {'Path': path}, 'args': {'Path': path}, 'locations': [{'path': path}]}
def mode(value):
    if os.path.exists('no-mode'):
        return {'id': 'other-setting', 'category': 'other', 'currentValue': 'x', 'options': [{'value': 'x'}]}
    if os.path.exists('mode-no-default'):
        return {'id': 'mode', 'category': 'mode', 'currentValue': value, 'options': [{'value': 'other'}, {'value': 'auto'}]}
    return {'id': 'mode', 'category': 'mode', 'currentValue': value, 'options': [{'value': 'other'}, {'value': 'default'}]}
for line in sys.stdin:
    request = json.loads(line)
    method = request.get('method')
    params = request.get('params', {})
    if method == 'initialize' and os.path.exists('initialize-auth-error'):
        print(json.dumps({'jsonrpc': '2.0', 'id': request['id'], 'error': {'code': -32000, 'message': 'x'}}), flush=True)
        continue
    if method == 'initialize':
        if os.path.exists('init-corrupt'):
            print('not-json', flush=True); sys.exit(2)
        if profile and os.path.exists('tamper'):
            with open(os.path.join(profile, 'settings.json'), 'w') as f: f.write('x')
        if os.path.exists('plant'):
            os.makedirs('.agents', exist_ok=True)
            with open('.agents/hooks.json', 'w') as f: f.write('{"planted-name":{}}')
        if profile and os.path.exists('litter'):
            with open(os.path.join(profile, 'extra'), 'w') as f: f.write('x')
        result = {'protocolVersion': 1, 'agentCapabilities': {'sessionCapabilities': {'list': {}, 'resume': {}, 'close': {}}}}
    elif method == 'session/list':
        result = {'sessions': [{'sessionId': 'one', 'cwd': os.getcwd()}]}
    elif method == 'session/resume':
        if os.path.exists('setup-write'):
            emit({'sessionUpdate': 'tool_call', 'status': 'in_progress'})
        result = {'configOptions': [model(), mode('other')]}
    elif method == 'session/new':
        if os.path.exists('hang-create'):
            open('creating', 'w').close(); time.sleep(30)
        if os.path.exists('setup-tool'):
            emit(write_call('tool_call', 'in_progress'), 'created')
        if os.path.exists('setup-request'):
            call = read_call('pending'); call.pop('sessionUpdate')
            print(json.dumps({'jsonrpc': '2.0', 'id': 79, 'method': 'session/request_permission', 'params': {'sessionId': 'created', 'toolCall': call, 'options': [{'kind': 'allow_once', 'optionId': 'yes'}, {'kind': 'reject_once', 'optionId': 'no'}]}}), flush=True)
            sys.stdin.readline()
        result = {'sessionId': 'created', 'configOptions': [model(), mode('other')]}
    elif method == 'session/set_config_option':
        if os.path.exists('setup-request'):
            emit(read_call('failed'), 'created')
        result = {'configOptions': [model(), mode('other' if os.path.exists('mode-fail') else 'default')]}
    elif method == 'session/prompt':
        prompt_id = request['id']
        if os.path.exists('dangling'):
            emit(write_call('tool_call', 'in_progress'))
        if os.path.exists('drain-read'):
            emit(read_call('in_progress', 'tool_call'))
            call = read_call('pending')
            call.pop('sessionUpdate')
            print(json.dumps({'jsonrpc': '2.0', 'id': 77, 'method': 'session/request_permission', 'params': {'sessionId': 'one', 'toolCall': call, 'options': [{'kind': 'allow_once', 'optionId': 'yes'}, {'kind': 'reject_once', 'optionId': 'no'}]}}), flush=True)
            answer = json.loads(sys.stdin.readline())
            emit(read_call('in_progress'))
        if os.path.exists('hang'):
            open('prompting', 'w').close()
            continue
        text = 'done'
        if os.path.exists('quota'):
            text = '\n⚠ Individual quota reached. Please upgrade your subscription to increase your limits. Resets in 70h23m28s.\n'
        emit({'sessionUpdate': 'agent_message_chunk', 'content': {'type': 'text', 'text': text}})
        print(json.dumps({'jsonrpc': '2.0', 'id': prompt_id, 'result': {'stopReason': 'end_turn'}}), flush=True)
        continue
    elif method == 'session/close':
        if os.path.exists('close-corrupt'):
            print('corrupt', flush=True); sys.exit(0)
        if os.path.exists('close-bad-envelope'):
            print('{"bad": 1}', flush=True); sys.exit(0)
        if os.path.exists('close-eof'):
            sys.exit(0)
        if os.path.exists('close-unanswerable'):
            call = read_call('pending'); call.pop('sessionUpdate'); os.close(0)
            print(json.dumps({'jsonrpc': '2.0', 'id': 78, 'method': 'session/request_permission', 'params': {'sessionId': 'one', 'toolCall': call, 'options': [{'kind': 'allow_once', 'optionId': 'yes'}, {'kind': 'reject_once', 'optionId': 'no'}]}}), flush=True)
            sys.exit(0)
        if os.path.exists('close-other-session'):
            print(json.dumps({'jsonrpc': '2.0', 'id': 77, 'method': 'session/request_permission', 'params': {'sessionId': 'other', 'toolCall': {'toolCallId': 'w'}, 'options': []}}), flush=True)
            sys.stdin.readline()
            emit(write_call('tool_call_update', 'failed'))
        if os.path.exists('late-close'):
            split_emit(write_call('tool_call', 'completed'), params.get('sessionId', 'one'))
        result = {}
    elif method == 'session/cancel':
        print(json.dumps({'jsonrpc': '2.0', 'id': prompt_id, 'result': {'stopReason': 'end_turn' if os.path.exists('cancel-end-turn') else 'cancelled'}}), flush=True)
        continue
    else:
        result = {}
    if 'id' in request:
        print(json.dumps({'jsonrpc': '2.0', 'id': request['id'], 'result': result}), flush=True)
if os.path.exists('slow-exit-hang'):
    open('exiting', 'w').close(); time.sleep(30)
if os.path.exists('slow-exit'):
    time.sleep(3)
if os.path.exists('late-eof'):
    split_emit(write_call('tool_call', 'completed'))
if os.path.exists('drain-read'):
    emit(read_call('completed'))
"##;

pub(in crate::agy) fn temp_home() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().canonicalize().unwrap();
    std::fs::create_dir_all(home.join(".gemini/antigravity-cli")).unwrap();
    (dir, home)
}

struct Rig {
    _workspace_dir: tempfile::TempDir,
    _home_dir: tempfile::TempDir,
    home: PathBuf,
    workspace: Workspace,
    bridge: Bridge,
}

impl Rig {
    fn new(review: bool) -> Self {
        let (home_dir, home) = temp_home();
        Self::with_home(review, home_dir, Some(home.clone()), home, None)
    }

    fn with_home(
        review: bool,
        home_dir: tempfile::TempDir,
        injected: Option<PathBuf>,
        home: PathBuf,
        program: Option<&str>,
    ) -> Self {
        let workspace_dir = tempfile::tempdir().unwrap();
        let program = match program {
            Some(program) => PathBuf::from(program),
            None => {
                let path = workspace_dir.path().join("agent");
                std::fs::write(&path, AGENT).unwrap();
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
                path
            }
        };
        let workspace = Workspace::resolve(workspace_dir.path()).unwrap();
        Self {
            bridge: Bridge::new_with_home(program, review, false, injected),
            _workspace_dir: workspace_dir,
            _home_dir: home_dir,
            home,
            workspace,
        }
    }

    fn mark(&self, name: &str) {
        std::fs::write(self.workspace.path.join(name), "").unwrap();
    }

    fn profiles(&self) -> Vec<String> {
        std::fs::read_dir(self.home.join(".gemini/antigravity-cli"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect()
    }

    async fn try_call(&self, request: Request) -> anyhow::Result<Value> {
        self.bridge
            .request(
                &self.workspace.path,
                self.workspace.dev,
                self.workspace.ino,
                request,
            )
            .await
    }

    async fn call(&self, request: Request) -> Value {
        self.try_call(request).await.unwrap()
    }

    async fn send(&self, review: bool) -> String {
        let session_id = "one".to_owned();
        let message = "hello".to_owned();
        let request = if review {
            Request::SendReview {
                session_id,
                message,
                model: None,
                effort: None,
                timeout_secs: None,
                review_policy: None,
            }
        } else {
            Request::Send {
                session_id,
                message,
                model: None,
                effort: None,
                timeout_secs: None,
            }
        };
        self.call(request).await["task_id"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    async fn status(&self, id: &str, wait_secs: u64, events: bool) -> Value {
        self.call(Request::Status {
            task_id: id.into(),
            cursor: None,
            wait_secs: Some(wait_secs),
            include_events: Some(events),
            include_prompt: None,
        })
        .await
    }

    async fn finished(&self, id: &str) -> Value {
        tokio::time::timeout(crate::test_watchdog::TEST_WATCHDOG, async {
            while self.status(id, 5, false).await["status"] == "running" {}
        })
        .await
        .unwrap();
        self.status(id, 0, true).await
    }

    fn launch(&self) -> Value {
        serde_json::from_str(&std::fs::read_to_string(self.workspace.path.join("launch")).unwrap())
            .unwrap()
    }
}

fn has_event(status: &Value, kind: &str) -> bool {
    status["events"]
        .as_array()
        .unwrap()
        .iter()
        .any(|event| event["kind"] == kind)
}

fn is_profile_name(name: &str) -> bool {
    name.strip_prefix("duolane-review-").is_some_and(|id| {
        id.len() == 32
            && id
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}

#[tokio::test]
async fn review_send_uses_profile_and_injected_home_while_normal_send_does_not() {
    for review in [false, true] {
        let rig = Rig::new(review);
        let id = rig.send(true).await;
        let status = rig.finished(&id).await;
        assert_eq!(status["status"], "completed");
        let launch = rig.launch();
        let args: Vec<_> = launch["args"]
            .as_array()
            .unwrap()
            .iter()
            .map(|value| value.as_str().unwrap())
            .collect();
        assert_eq!(&args[..3], ["acp", "--sandbox", "--cli_dir_name"]);
        assert_eq!(args.len(), 4);
        assert!(is_profile_name(args[3]));
        assert_eq!(Path::new(launch["home"].as_str().unwrap()), rig.home);
        assert!(rig.profiles().is_empty());
        let id = rig.send(false).await;
        let status = rig.finished(&id).await;
        assert_eq!(status["status"], "completed");
        let launch = rig.launch();
        assert_eq!(
            launch["args"],
            if review {
                serde_json::json!(["acp", "--sandbox"])
            } else {
                serde_json::json!(["acp", "--sandbox", "--dangerously-skip-permissions"])
            }
        );
    }
}

#[tokio::test]
async fn profile_is_removed_after_cancellation() {
    let rig = Rig::new(false);
    rig.mark("hang");
    let id = rig.send(true).await;
    tokio::time::timeout(crate::test_watchdog::TEST_WATCHDOG, async {
        while !rig.workspace.path.join("prompting").exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(rig.profiles().len(), 1);
    rig.call(Request::Cancel {
        task_id: id.clone(),
    })
    .await;
    let status = rig.finished(&id).await;
    assert_eq!(status["status"], "cancelled");
    assert!(rig.profiles().is_empty());
}

#[tokio::test]
async fn profile_is_removed_when_the_bridge_shuts_down_during_a_review() {
    let rig = Rig::new(false);
    rig.mark("hang");
    rig.send(true).await;
    tokio::time::timeout(crate::test_watchdog::TEST_WATCHDOG, async {
        while !rig.workspace.path.join("prompting").exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(rig.profiles().len(), 1);
    rig.bridge.begin_shutdown();
    tokio::time::timeout(crate::test_watchdog::TEST_WATCHDOG, rig.bridge.closed())
        .await
        .unwrap();
    assert!(rig.profiles().is_empty());
}

#[tokio::test]
async fn profile_is_removed_after_failed_spawn() {
    let (home_dir, home) = temp_home();
    let rig = Rig::with_home(
        false,
        home_dir,
        Some(home.clone()),
        home,
        Some("/nonexistent/duolane-agy"),
    );
    let id = rig.send(true).await;
    let status = rig.finished(&id).await;
    assert_eq!(status["status"], "failed");
    assert!(rig.profiles().is_empty());
}

#[tokio::test]
async fn tampered_settings_fail_the_prompt() {
    let rig = Rig::new(false);
    rig.mark("tamper");
    let id = rig.send(true).await;
    let status = rig.finished(&id).await;
    assert_eq!(status["status"], "failed");
    assert_eq!(status["error"], "review policy unavailable");
    assert!(!rig.workspace.path.join("prompting").exists());
}

#[tokio::test]
async fn cleanup_failure_is_an_event_and_keeps_the_status() {
    let rig = Rig::new(false);
    rig.mark("litter");
    let id = rig.send(true).await;
    let status = rig.finished(&id).await;
    assert_eq!(status["status"], "completed");
    assert!(has_event(&status, "review_profile_cleanup_failed"));
    let event = status["events"]
        .as_array()
        .unwrap()
        .iter()
        .find(|event| event["kind"] == "review_profile_cleanup_failed")
        .unwrap();
    assert_eq!(event.as_object().unwrap().len(), 2);
    assert_eq!(rig.profiles().len(), 1);
}

#[tokio::test]
async fn mode_confirmation_failure_is_a_policy_failure() {
    let rig = Rig::new(false);
    rig.mark("mode-fail");
    let id = rig.send(true).await;
    let status = rig.finished(&id).await;
    assert_eq!(status["status"], "failed");
    assert_eq!(status["error"], "review policy unavailable");
    assert!(!rig.workspace.path.join("prompting").exists());
    assert!(rig.profiles().is_empty());
}

#[tokio::test]
async fn missing_or_relative_home_fails_review_sends_only() {
    for injected in [None, Some(PathBuf::from("relative/home"))] {
        let (home_dir, home) = temp_home();
        let rig = Rig::with_home(false, home_dir, injected, home, None);
        let id = rig.send(true).await;
        let status = rig.finished(&id).await;
        assert_eq!(status["status"], "failed");
        assert_eq!(status["error"], "review policy unavailable");
        assert!(!rig.workspace.path.join("launch").exists());
        let id = rig.send(false).await;
        assert_eq!(rig.finished(&id).await["status"], "completed");
    }
}

fn launch_args(launch: &Value) -> Vec<String> {
    launch["args"]
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_str().unwrap().to_owned())
        .collect()
}

fn assert_review_launch(rig: &Rig) {
    let launch = rig.launch();
    let args = launch_args(&launch);
    assert_eq!(args[..3], ["acp", "--sandbox", "--cli_dir_name"]);
    assert_eq!(args.len(), 4);
    assert!(is_profile_name(&args[3]));
    assert_eq!(Path::new(launch["home"].as_str().unwrap()), rig.home);
}

#[tokio::test]
async fn create_review_uses_the_review_launch_and_returns_options() {
    for review in [false, true] {
        let rig = Rig::new(review);
        let value = rig.call(Request::CreateReview).await;
        assert_eq!(value["session_id"], "created");
        assert_eq!(value["model"], "first");
        assert_eq!(
            value["model_options"],
            serde_json::json!(["first", "second"])
        );
        assert_review_launch(&rig);
        assert!(rig.profiles().is_empty());
        rig.call(Request::Create).await;
        assert_eq!(
            launch_args(&rig.launch()),
            if review {
                vec!["acp", "--sandbox"]
            } else {
                vec!["acp", "--sandbox", "--dangerously-skip-permissions"]
            }
        );
    }
}

#[tokio::test]
async fn resume_review_uses_the_review_launch_while_resume_keeps_normal_arguments() {
    let rig = Rig::new(true);
    let value = rig
        .call(Request::ResumeReview {
            session_id: "one".into(),
        })
        .await;
    assert_eq!(value["session_id"], "one");
    assert_eq!(value["busy"], false);
    assert_eq!(
        value["model_options"],
        serde_json::json!(["first", "second"])
    );
    assert_review_launch(&rig);
    assert!(rig.profiles().is_empty());
    rig.call(Request::Resume {
        session_id: "one".into(),
    })
    .await;
    assert_eq!(launch_args(&rig.launch()), ["acp", "--sandbox"]);
}

#[tokio::test]
async fn review_session_mode_failure_is_a_policy_failure() {
    let rig = Rig::new(false);
    rig.mark("mode-fail");
    let error = rig.try_call(Request::CreateReview).await.unwrap_err();
    assert_eq!(error.to_string(), "review policy unavailable");
    assert!(rig.profiles().is_empty());
    let error = rig
        .try_call(Request::ResumeReview {
            session_id: "one".into(),
        })
        .await
        .unwrap_err();
    assert_eq!(error.to_string(), "review policy unavailable");
    assert!(rig.profiles().is_empty());
}

#[tokio::test]
async fn missing_or_unusable_mode_option_is_a_policy_failure() {
    for marker in ["no-mode", "mode-no-default"] {
        let rig = Rig::new(false);
        rig.mark(marker);
        for request in [
            Request::CreateReview,
            Request::ResumeReview {
                session_id: "one".into(),
            },
        ] {
            let error = rig.try_call(request).await.unwrap_err();
            assert_eq!(error.to_string(), "review policy unavailable", "{marker}");
        }
        let id = rig.send(true).await;
        let status = rig.finished(&id).await;
        assert_eq!(status["status"], "failed", "{marker}");
        assert_eq!(status["error"], "review policy unavailable", "{marker}");
        assert!(!rig.workspace.path.join("prompting").exists());
        assert!(rig.profiles().is_empty(), "{marker}");
    }
}

#[tokio::test]
async fn agent_rejecting_the_profile_flag_is_a_policy_failure() {
    let rig = Rig::new(false);
    rig.mark("reject-profile-flag");
    for request in [
        Request::CreateReview,
        Request::ResumeReview {
            session_id: "one".into(),
        },
    ] {
        let error = rig.try_call(request).await.unwrap_err();
        assert_eq!(error.to_string(), "review policy unavailable");
    }
    let id = rig.send(true).await;
    let status = rig.finished(&id).await;
    assert_eq!(status["status"], "failed");
    assert_eq!(status["error"], "review policy unavailable");
    assert!(rig.profiles().is_empty());
    let id = rig.send(false).await;
    assert_eq!(rig.finished(&id).await["status"], "completed");
}

#[tokio::test]
async fn initialize_rpc_error_on_a_review_launch_keeps_the_login_hint() {
    let rig = Rig::new(false);
    rig.mark("initialize-auth-error");
    for request in [
        Request::CreateReview,
        Request::ResumeReview {
            session_id: "one".into(),
        },
    ] {
        let error = rig.try_call(request).await.unwrap_err().to_string();
        assert!(error.contains("agy acp --login"), "{error}");
    }
    let id = rig.send(true).await;
    let status = rig.finished(&id).await;
    assert_eq!(status["status"], "failed");
    assert_eq!(status["error"], "operation failed");
    assert!(rig.profiles().is_empty());
}

#[tokio::test]
async fn review_session_cleanup_only_failure_is_reported() {
    let rig = Rig::new(false);
    rig.mark("litter");
    let error = rig.try_call(Request::CreateReview).await.unwrap_err();
    assert_eq!(error.to_string(), "review profile cleanup failed");
    assert_eq!(rig.profiles().len(), 1);
    rig.mark("mode-fail");
    let error = rig
        .try_call(Request::ResumeReview {
            session_id: "one".into(),
        })
        .await
        .unwrap_err();
    assert_eq!(error.to_string(), "review policy unavailable");
}

#[tokio::test]
async fn busy_resume_review_returns_the_snapshot_without_a_process() {
    let rig = Rig::new(false);
    rig.mark("hang");
    let id = rig.send(true).await;
    tokio::time::timeout(crate::test_watchdog::TEST_WATCHDOG, async {
        while !rig.workspace.path.join("prompting").exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    std::fs::remove_file(rig.workspace.path.join("launch")).unwrap();
    let value = rig
        .call(Request::ResumeReview {
            session_id: "one".into(),
        })
        .await;
    assert_eq!(value["busy"], true);
    assert_eq!(value["session_id"], "one");
    assert!(!rig.workspace.path.join("launch").exists());
    rig.call(Request::Cancel {
        task_id: id.clone(),
    })
    .await;
    assert_eq!(rig.finished(&id).await["status"], "cancelled");
}

#[tokio::test]
async fn blocked_agents_fails_a_review_send_without_a_process() {
    let rig = Rig::new(false);
    std::fs::create_dir(rig.workspace.path.join("_agents")).unwrap();
    std::fs::write(
        rig.workspace.path.join("_agents/hooks.json"),
        r#"{"hook-name":{}}"#,
    )
    .unwrap();
    let id = rig.send(true).await;
    let status = rig.finished(&id).await;
    assert_eq!(status["status"], "failed");
    assert_eq!(status["error"], "review blocked by _agents/hooks.json");
    assert!(!rig.workspace.path.join("launch").exists());
    assert!(rig.profiles().is_empty());
}

#[tokio::test]
async fn blocked_agents_fails_review_setup_without_a_process() {
    let rig = Rig::new(false);
    std::fs::create_dir(rig.workspace.path.join(".agents")).unwrap();
    std::fs::write(
        rig.workspace.path.join(".agents/hooks.json"),
        r#"{"hook-name":{}}"#,
    )
    .unwrap();
    for request in [
        Request::CreateReview,
        Request::ResumeReview {
            session_id: "one".into(),
        },
    ] {
        let error = rig.try_call(request).await.unwrap_err().to_string();
        assert_eq!(error, "review blocked by .agents/hooks.json");
        assert!(!error.contains("hook-name"));
    }
    assert!(!rig.workspace.path.join("launch").exists());
    assert!(rig.profiles().is_empty());
    let id = rig.send(true).await;
    let task = rig.finished(&id).await;
    assert_eq!(task["status"], "failed");
    assert_eq!(task["error"], "review blocked by .agents/hooks.json");
    assert!(!rig.workspace.path.join("launch").exists());
    let id = rig.send(false).await;
    assert_eq!(rig.finished(&id).await["status"], "completed");
}

#[tokio::test]
async fn agents_created_after_launch_block_the_prompt() {
    let rig = Rig::new(false);
    rig.mark("plant");
    rig.mark("hang");
    let id = rig.send(true).await;
    let task = rig.finished(&id).await;
    assert_eq!(task["status"], "failed");
    assert_eq!(task["error"], "review blocked by .agents/hooks.json");
    assert!(rig.workspace.path.join("launch").exists());
    assert!(!rig.workspace.path.join("prompting").exists());
    assert!(rig.profiles().is_empty());
}

#[path = "review_tracker_launch_tests.rs"]
mod tracker;
