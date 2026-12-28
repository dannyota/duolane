use super::*;
use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use crate::claude_accounts::limits;
use crate::claude_accounts::usage_http::HttpUsage;

const WAIT: Duration = crate::test_watchdog::TEST_WATCHDOG;
const HOSTILE: [(&str, &str); 9] = [
    ("ANTHROPIC_API_KEY", "toy-hostile-key"),
    ("ANTHROPIC_BASE_URL", "http://127.0.0.1:9"),
    ("HTTP_PROXY", "http://127.0.0.1:9"),
    ("HTTPS_PROXY", "http://127.0.0.1:9"),
    ("https_proxy", "http://127.0.0.1:9"),
    ("ALL_PROXY", "http://127.0.0.1:9"),
    ("NO_PROXY", "api.anthropic.com"),
    ("no_proxy", "*"),
    ("CLAUDE_CODE_USE_BEDROCK", "1"),
];
const SCRIPT: &str = r##"#!/bin/sh
R='@ROOT@'
if [ "$1" = auth ]; then
  printf x >> "$R/auth"
  email=first@example.com
  if [ -f "$R/relogin" ] && [ "$(/usr/bin/wc -c < "$R/auth" | /usr/bin/tr -d ' ')" -ge 2 ]; then
    email=second@example.com
  fi
  printf '{"loggedIn":true,"email":"%s","orgId":"org","authMethod":"claude.ai","apiProvider":"firstParty","configDirectory":"%s"}' "$email" "${CLAUDE_CONFIG_DIR:-$R/home/.claude}"
  exit 0
fi
/usr/bin/env > "$R/env"
printf '%s\n' "$@" > "$R/args"
printf x >> "$R/messages"
if [ -f "$R/hang" ]; then
  printf '%s' "$$" > "$R/pid.new"
  /bin/mv "$R/pid.new" "$R/pid"
  exec /bin/sleep 60
fi
if [ -f "$R/send" ]; then
  exec /usr/bin/curl -s -o /dev/null --max-time 30 --cacert "$NODE_EXTRA_CA_CERTS" \
    -H 'content-type: application/json' \
    -d '{"model":"claude-haiku-5-5","max_tokens":8,"messages":[{"role":"user","content":"hi"}]}' \
    https://api.anthropic.com/v1/messages
fi
"##;

struct Throttled {
    unchanged: bool,
}

impl UsageBackend for Throttled {
    type Credential = ();
    fn lookup(
        &self,
        _: &Path,
        _: bool,
        _: &AtomicBool,
    ) -> Result<(), crate::claude_accounts::usage_credentials::LookupError> {
        Ok(())
    }
    fn fetch(&self, _: &(), _: &AtomicBool) -> Result<HttpUsage, LiveFailure> {
        Err(LiveFailure::CheckThrottled(Some(Duration::from_secs(90))))
    }
    fn unchanged(&self, _: &(), _: &AtomicBool) -> bool {
        self.unchanged
    }
}

const THROTTLED: LiveFailure = LiveFailure::CheckThrottled(Some(Duration::from_secs(90)));

async fn upstream(status: http::StatusCode) -> (String, Arc<AtomicUsize>) {
    let requests = Arc::new(AtomicUsize::new(0));
    let seen = requests.clone();
    let router = axum::Router::new().fallback(move || {
        seen.fetch_add(1, Ordering::SeqCst);
        let headers = [("anthropic-ratelimit-unified-5h-utilization", "0.25")];
        async move { (status, headers, "{}") }
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    (url, requests)
}

fn wait_for_file(path: &Path) -> String {
    let deadline = Instant::now() + WAIT;
    loop {
        if let Ok(text) = std::fs::read_to_string(path) {
            return text;
        }
        assert!(Instant::now() < deadline, "the child did not start");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn message_id(root: &Path) -> String {
    let environment = std::fs::read_to_string(root.join("env")).unwrap();
    let url = environment
        .lines()
        .find_map(|line| line.strip_prefix("HTTPS_PROXY="))
        .unwrap();
    let url = url::Url::parse(url).unwrap();
    url.username().split_once("%2B").map_or_else(
        || url.username().split_once('+').unwrap().1.to_owned(),
        |(_, id)| id.to_owned(),
    )
}

#[test]
#[ignore]
fn message_probe() {
    let Some(root) = std::env::var_os("TEST_ROOT").map(PathBuf::from) else {
        return;
    };
    let mode = std::env::var("MODE").unwrap();
    unsafe {
        std::env::set_var("HOME", root.join("home"));
        std::env::set_var("DUOLANE_CONFIG_DIR", root.join("config"));
        std::env::set_var("TMPDIR", root.join("repo/tmp"));
        std::env::set_var("USER", "toy-user");
        std::env::set_var("LOGNAME", "toy-login");
    }
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let status = if mode.contains("403") {
        http::StatusCode::FORBIDDEN
    } else {
        http::StatusCode::OK
    };
    let (url, requests) = runtime.block_on(upstream(status));
    unsafe {
        std::env::set_var("DUOLANE_ANTHROPIC_BASE_URL", url);
        if mode == "codex_alias" {
            std::env::set_var("DUOLANE_ALIAS_PROVIDER", "codex");
        }
    }
    let (_stop, stopped) = tokio::sync::oneshot::channel::<()>();
    if mode != "no_listener" {
        runtime.block_on(async {
            let listener = crate::intercept::InterceptListener::bind(0).await.unwrap();
            let registry = Arc::new(crate::registry::Registry::new(
                crate::config::AliasProvider::Anthropic,
            ));
            tokio::spawn(listener.serve(crate::server::app(registry), async {
                let _ = stopped.await;
            }));
            while !crate::intercept::listener_serves() {
                tokio::task::yield_now().await;
            }
        });
    }
    unsafe {
        for (name, value) in HOSTILE {
            std::env::set_var(name, value);
        }
    }
    if let Some(holder) = mode.strip_prefix("reading_of_") {
        let mut headers = http::HeaderMap::new();
        headers.insert(
            "anthropic-ratelimit-unified-5h-utilization",
            "0.5".parse().unwrap(),
        );
        limits::record(Some(holder), http::StatusCode::OK, &headers);
    }
    if mode.starts_with("plugins_") {
        unsafe { std::env::set_var("CLAUDE_CODE_PLUGIN_CACHE_DIR", root.join("chosen")) };
    }
    let name = if mode.ends_with("default") {
        "default"
    } else {
        "backup"
    };
    let permission = Permission::default();
    if mode != "no_permission" {
        permission.grant(super::Stamp::now(1));
    }
    let holders = ["other".to_owned()];
    let cancel = Arc::new(AtomicBool::new(false));
    let canceller = (mode == "cancel").then(|| {
        let (root, cancel) = (root.clone(), cancel.clone());
        std::thread::spawn(move || {
            wait_for_file(&root.join("pid"));
            cancel.store(true, Ordering::Relaxed);
        })
    });
    let expected = LiveAccount {
        email: "first@example.com".into(),
        organization: "org".into(),
    };
    let started = Instant::now();
    let result = refresh_profile_with_backend(
        name,
        &expected,
        &cancel,
        &|| {},
        &MessageRequest {
            permission: &permission,
            holders: &holders,
        },
        &Throttled {
            unchanged: mode != "changed_403",
        },
    );
    assert!(started.elapsed() < Duration::from_secs(45));
    let want = match mode.as_str() {
        "sent_403" => LiveFailure::AccessDisabled,
        "changed_403" | "relogin" | "cancel" => LiveFailure::NotAvailable,
        _ => THROTTLED,
    };
    assert_eq!(result.err(), Some(want));
    let sent = usize::from(matches!(
        mode.as_str(),
        "sent_ok" | "sent_403" | "changed_403"
    ));
    assert_eq!(requests.load(Ordering::SeqCst), sent);
    if mode == "sent_ok" {
        assert!(limits::load().contains_key("backup"));
        assert!(!limits::used_in_memory().contains_key("backup"));
    }
    if let Some(canceller) = canceller {
        canceller.join().unwrap();
        let pid = std::fs::read_to_string(root.join("pid")).unwrap();
        let pid = rustix::process::Pid::from_raw(pid.parse().unwrap()).unwrap();
        assert!(rustix::process::test_kill_process(pid).is_err());
        assert!(crate::intercept::quota_message::find(&message_id(&root)).is_none());
    }
}

struct Fixture {
    root: tempfile::TempDir,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let path = std::fs::canonicalize(root.path()).unwrap();
        let profile = crate::account_store::store::checked_dir(
            &path.join("config/claude-accounts/backup"),
            true,
        )
        .unwrap()
        .unwrap();
        crate::account_store::store::private_replace(&profile, ".duolane-ready", b"ready\n")
            .unwrap();
        for dir in [
            "home/.claude",
            "bin",
            "repo/.git",
            "repo/.claude",
            "repo/tmp",
        ] {
            std::fs::create_dir_all(path.join(dir)).unwrap();
        }
        std::fs::set_permissions(
            path.join("home/.claude"),
            std::fs::Permissions::from_mode(0o700),
        )
        .unwrap();
        let script = path.join("bin/claude");
        std::fs::write(&script, SCRIPT.replace("@ROOT@", path.to_str().unwrap())).unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();
        Self { root }
    }

    fn path(&self) -> PathBuf {
        std::fs::canonicalize(self.root.path()).unwrap()
    }

    fn run(&self, mode: &str, flags: &[&str]) {
        let root = self.path();
        for file in [
            "auth", "messages", "env", "args", "pid", "relogin", "hang", "send",
        ] {
            let _ = std::fs::remove_file(root.join(file));
        }
        for flag in flags {
            std::fs::write(root.join(flag), "").unwrap();
        }
        let status = Command::new(std::env::current_exe().unwrap())
            .env_clear()
            .env("PATH", root.join("bin"))
            .env("TEST_ROOT", &root)
            .env("MODE", mode)
            .args([
                "--exact",
                "--ignored",
                "claude_accounts::live_usage::message_tests::message_probe",
            ])
            .status()
            .unwrap();
        assert!(status.success(), "probe failed for {mode}");
    }

    fn count(&self, file: &str) -> usize {
        std::fs::read(self.path().join(file)).map_or(0, |bytes| bytes.len())
    }
}

#[test]
fn the_message_child_gets_only_the_listed_command_and_environment() {
    let fixture = Fixture::new();
    let root = fixture.path();
    for mode in ["exact", "default", "plugins_named", "plugins_default"] {
        fixture.run(mode, &[]);
        assert_eq!(fixture.count("messages"), 1);
        let arguments = std::fs::read_to_string(root.join("args")).unwrap();
        assert_eq!(
            arguments,
            "-p\nReply with: ok\n--model\nhaiku\n--safe-mode\n--effort\nlow\n--tools\n\n\
             --system-prompt\nReply with: ok\n--output-format\njson\n\
             --no-session-persistence\n--strict-mcp-config\n--setting-sources\n\n\
             --settings\n{\"disableAllHooks\":true}\n"
        );
        let text = std::fs::read_to_string(root.join("env")).unwrap();
        let mut environment: BTreeMap<&str, &str> = text
            .lines()
            .filter_map(|line| line.split_once('='))
            .filter(|(name, _)| !["PWD", "OLDPWD", "SHLVL", "_"].contains(name))
            .collect();
        let profile = if mode.ends_with("default") {
            "default"
        } else {
            "backup"
        };
        for name in ["HTTPS_PROXY", "https_proxy"] {
            let url = url::Url::parse(environment.remove(name).unwrap()).unwrap();
            let user = url.username().replace("%2B", "+");
            assert!(user.starts_with(&format!("duolane.{profile}+")));
            assert_eq!(url.host_str(), Some("127.0.0.1"));
            assert!(url.password().is_some_and(|value| !value.is_empty()));
        }
        let at = |path: &str| root.join(path).to_str().unwrap().to_owned();
        let mut expected = BTreeMap::from([
            ("HOME", at("home")),
            ("USER", "toy-user".to_owned()),
            ("LOGNAME", "toy-login".to_owned()),
            ("PATH", at("bin")),
            ("TMPDIR", at("repo/tmp")),
            ("NODE_EXTRA_CA_CERTS", at("config/intercept/ca.pem")),
            ("CLAUDE_CODE_GZIP_REQUEST_BODIES", "0".to_owned()),
            ("NO_PROXY", "localhost,127.0.0.1,::1".to_owned()),
            ("no_proxy", "localhost,127.0.0.1,::1".to_owned()),
            ("CLAUDE_CODE_MAX_RETRIES", "0".to_owned()),
            ("MAX_THINKING_TOKENS", "0".to_owned()),
            ("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1".to_owned()),
        ]);
        if !mode.ends_with("default") {
            expected.insert("CLAUDE_CONFIG_DIR", at("config/claude-accounts/backup"));
            expected.insert("CLAUDE_CODE_PLUGIN_CACHE_DIR", at("home/.claude/plugins"));
        }
        if mode.starts_with("plugins_") {
            expected.insert("CLAUDE_CODE_PLUGIN_CACHE_DIR", at("chosen"));
        }
        let environment: BTreeMap<&str, String> = environment
            .into_iter()
            .map(|(name, value)| (name, value.to_owned()))
            .collect();
        assert_eq!(environment, expected);
    }
}

#[test]
fn no_message_without_permission_or_when_a_condition_fails() {
    let fixture = Fixture::new();
    for mode in [
        "no_permission",
        "no_listener",
        "codex_alias",
        "reading_of_backup",
        "reading_of_other",
    ] {
        fixture.run(mode, &[]);
        assert_eq!(fixture.count("messages"), 0, "{mode}");
        assert_eq!(fixture.count("auth"), 1, "{mode}");
    }
    fixture.run("reading_of_stranger", &[]);
    assert_eq!(fixture.count("messages"), 1);
    let settings = fixture.path().join("repo/.claude/settings.local.json");
    std::fs::write(
        &settings,
        r#"{"env":{"ANTHROPIC_BASE_URL":"http://127.0.0.1:9"}}"#,
    )
    .unwrap();
    fixture.run("settings", &[]);
    assert_eq!(fixture.count("messages"), 0);
}

#[test]
fn a_login_change_before_the_message_ends_the_attempt_without_it() {
    let fixture = Fixture::new();
    fixture.run("relogin", &["relogin"]);
    assert_eq!(fixture.count("messages"), 0);
    assert_eq!(fixture.count("auth"), 2);
}

#[test]
fn a_refused_message_is_access_disabled_only_for_the_same_login() {
    let fixture = Fixture::new();
    fixture.run("sent_403", &["send"]);
    assert_eq!(fixture.count("auth"), 3);
    fixture.run("changed_403", &["send"]);
    fixture.run("sent_ok", &["send"]);
    assert_eq!(fixture.count("auth"), 2);
}

#[test]
fn cancellation_kills_the_message_child_and_forgets_its_id() {
    let fixture = Fixture::new();
    fixture.run("cancel", &["hang"]);
    assert_eq!(fixture.count("messages"), 1);
}
