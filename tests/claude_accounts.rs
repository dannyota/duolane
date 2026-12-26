#![cfg(unix)]

#[path = "support/hermetic.rs"]
mod hermetic;
#[path = "support/recorded_login.rs"]
mod recorded_login;

#[path = "support/watchdog.rs"]
mod wall_time;

use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use tempfile::TempDir;

const FAKE_CLAUDE: &str = r#"#!/bin/sh
[ -n "$DUOLANE_OPENAI_API_KEY" ] && exit 4
case "$*" in
"auth login --claudeai")
    [ -n "$LOGIN_FILE" ] && : >"$LOGIN_FILE"
    exit 0
    ;;
"auth logout")
    [ "$LOGOUT_FAIL" = 1 ] && exit 1
    if [ -n "$WAIT_DIR" ]; then
        : >"$WAIT_DIR/started"
        while [ ! -e "$WAIT_DIR/release" ] && [ -d "$WAIT_DIR" ]; do /bin/sleep 0.05; done
    fi
    printf '%s' "$CLAUDE_CONFIG_DIR" >"$LOGOUT_FILE"
    ;;
"auth status --json")
    if [ -n "$STATUS_READY" ]; then
        printf '%s' "$$" >"$STATUS_READY.tmp" && /bin/mv "$STATUS_READY.tmp" "$STATUS_READY"
        exec /bin/sleep 30
    fi
    if [ "$STATUS_HANG" = 1 ]; then
        printf '{"loggedIn":true,"email":"late@example.com"}'
        exec 1>&-
        /bin/sleep 20
        exit 0
    fi
    [ -n "$ANTHROPIC_API_KEY" ] && exit 3
    case "$CLAUDE_CONFIG_DIR" in
    */zzz) printf '{"loggedIn":true,"email":"third@example.com"}' ;;
    */backup)
        [ -n "$STATUS_FILE" ] && exec /bin/cat "$STATUS_FILE"
        printf '{"loggedIn":true,"email":"second@example.com","orgId":"org-2","subscriptionType":"max","loginExpiresAt":"2999-01-01T00:00:00Z"}'
        ;;
    */copy | "") printf '{"loggedIn":true,"email":"First@example.com","orgId":"org-1","subscriptionType":"team"}' ;;
    */evil) printf '{"loggedIn":true,"email":"evil\\u001b[31m@example.com","subscriptionType":"max","planTier":"max_20x\\u001b[31m\\u202e"}' ;;
    */big) /usr/bin/yes | /usr/bin/head -c 70000 ;;
    */badexit) printf '{"loggedIn":true,"email":"bad@example.com"}'; exit 2 ;;
    *)
        printf '{"loggedIn":false}'
        exit 1
        ;;
    esac
    ;;
*) exit 2 ;;
esac
"#;

struct Sandbox {
    root: TempDir,
}

impl Sandbox {
    fn new() -> Self {
        let root = TempDir::new().unwrap();
        let bin = root.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        let fake = bin.join("claude");
        std::fs::write(&fake, FAKE_CLAUDE).unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o700)).unwrap();
        Self { root }
    }

    fn config(&self) -> PathBuf {
        self.root.path().join("config")
    }

    fn profile(&self, name: &str) -> PathBuf {
        self.config().join("claude-accounts").join(name)
    }

    fn logout_file(&self) -> PathBuf {
        self.root.path().join("logout")
    }

    fn run(&self, args: &[&str], extra: &[(&str, &str)]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_duolane"))
            .env_clear()
            .env("HOME", self.root.path())
            .env("PATH", self.root.path().join("bin"))
            .env("DUOLANE_CONFIG_DIR", self.config())
            .env("DUOLANE_STATE_DIR", self.root.path().join("state"))
            .env("LOGOUT_FILE", self.logout_file())
            .env("DUOLANE_OPENAI_API_KEY", "toy-key")
            .envs(extra.iter().copied())
            .args(args)
            .stdin(Stdio::null())
            .output()
            .unwrap()
    }

    fn login(&self, name: &str) -> Output {
        let output = self.run(&["accounts", "login", name], &[]);
        assert!(output.status.success());
        output
    }
}

fn recorded_backup() -> String {
    recorded_login::recorded(&[Some("org-2"), Some("second@example.com")])
}

fn identity(path: &Path) -> String {
    use std::os::unix::fs::MetadataExt;
    let stat = std::fs::metadata(path).unwrap();
    let birth = stat.created().unwrap();
    let birth = birth.duration_since(std::time::UNIX_EPOCH).unwrap();
    format!(
        "{}:{}:{}:{}",
        stat.dev(),
        stat.ino(),
        birth.as_secs(),
        birth.subsec_nanos()
    )
}

#[test]
fn a_changed_login_in_the_same_profile_is_kept() {
    let sandbox = Sandbox::new();
    sandbox.login("backup");
    let expected = identity(&sandbox.profile("backup"));
    let status = sandbox.root.path().join("status");
    std::fs::write(
        &status,
        r#"{"loggedIn":true,"email":"other@example.com","orgId":"org-2"}"#,
    )
    .unwrap();
    let ran = sandbox.root.path().join("logins");
    let changed = [
        ("STATUS_FILE", status.to_str().unwrap()),
        ("LOGIN_FILE", ran.to_str().unwrap()),
    ];
    let recorded = recorded_backup();
    let guarded = ["--expect", &expected, "--expect-login", &recorded];
    for command in [
        &["accounts", "login", "backup"][..],
        &["accounts", "remove", "backup", "--yes"],
    ] {
        let args = [command, &guarded].concat();
        let refused = sandbox.run(&args, &changed);
        assert!(!refused.status.success());
        assert!(text(&refused.stderr).contains("profile changed or identity unknown"));
        assert!(sandbox.profile("backup").exists());
        assert!(!sandbox.logout_file().exists() && !ran.exists());
        assert!(sandbox.run(&args, &changed[1..]).status.success());
        assert!(ran.exists() || sandbox.logout_file().exists());
        let _ = std::fs::remove_file(&ran);
    }
    assert!(!sandbox.profile("backup").exists());
}

#[test]
fn a_changed_default_login_is_kept() {
    let sandbox = Sandbox::new();
    let ran = sandbox.root.path().join("logins");
    let extra = [("LOGIN_FILE", ran.to_str().unwrap())];
    let login = |recorded: &str| {
        let args = [
            "accounts",
            "login",
            "default",
            "--expect",
            "absent",
            "--expect-login",
            recorded,
        ];
        sandbox.run(&args, &extra).status.success()
    };
    assert!(!login(&recorded_backup()) && !ran.exists());
    let recorded = recorded_login::recorded(&[Some("org-1"), Some("first@example.com")]);
    assert!(login(&recorded) && ran.exists());
}

#[test]
fn guarded_profile_commands_reject_recreated_and_existing_profiles() {
    let sandbox = Sandbox::new();
    sandbox.login("backup");
    let stale_identity = identity(&sandbox.profile("backup"));
    std::fs::rename(sandbox.profile("backup"), sandbox.profile("old")).unwrap();
    sandbox.login("backup");
    let stale = sandbox.run(
        &[
            "accounts",
            "remove",
            "backup",
            "--yes",
            "--expect",
            &stale_identity,
            "--expect-login",
            &recorded_backup(),
        ],
        &[],
    );
    assert!(!stale.status.success());
    assert!(sandbox.profile("backup").exists());
    assert!(!sandbox.logout_file().exists());
    let absent = sandbox.run(&["accounts", "login", "backup", "--expect-absent"], &[]);
    assert!(!absent.status.success());
    let current_identity = identity(&sandbox.profile("backup"));
    let matching = sandbox.run(
        &[
            "accounts",
            "remove",
            "backup",
            "--yes",
            "--expect",
            &current_identity,
            "--expect-login",
            &recorded_backup(),
        ],
        &[],
    );
    assert!(matching.status.success());
    assert!(!sandbox.profile("backup").exists());
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8(bytes.to_vec()).unwrap()
}

fn row<'a>(table: &'a str, name: &str) -> &'a str {
    table
        .lines()
        .find(|line| line.split_whitespace().any(|word| word == name))
        .unwrap()
}

#[test]
fn claude_accounts_list_shows_accounts_selection_and_duplicates() {
    let sandbox = Sandbox::new();
    for name in ["backup", "copy", "evil", "big", "signedout"] {
        sandbox.login(name);
    }
    assert!(
        sandbox
            .run(&["accounts", "use", "backup"], &[])
            .status
            .success()
    );
    let output = sandbox.run(&["accounts", "list"], &[("ANTHROPIC_API_KEY", "toy")]);
    assert!(output.status.success());
    let table = text(&output.stdout);
    assert!(row(&table, "default").contains("First@example.com"));
    assert!(row(&table, "default").contains("team"));
    assert!(!row(&table, "default").contains('●'));
    let backup = row(&table, "backup");
    assert!(backup.contains('●') && backup.contains("second@example.com"));
    assert!(backup.contains("max") && backup.contains("d left"));
    assert!(row(&table, "copy").contains("same account as default"));
    assert!(!backup.contains("same account"));
    assert!(row(&table, "signedout").contains("not signed in"));
    assert!(row(&table, "big").contains("unknown"));
    assert!(row(&table, "evil").contains("evil[31m@example.com"));
    assert!(row(&table, "evil").contains("max_20x[31m"));
    assert!(!table.contains('\u{1b}') && !table.contains('\u{202e}'));
    assert!(table.contains("all accounts: 5H - used, 7D - used (0 of"));

    let state = sandbox.root.path().join("state");
    std::fs::create_dir_all(&state).unwrap();
    std::fs::set_permissions(&state, std::fs::Permissions::from_mode(0o700)).unwrap();
    let usage = state.join("claude-usage.json");
    std::fs::write(
        &usage,
        r#"{"profiles":{"backup":{"five_hour":{"used":0.25,"resets_at":4102444800},"seven_day":{"used":0.5},"observed_at":1},"../x":{"observed_at":2}}}"#,
    )
    .unwrap();
    std::fs::set_permissions(&usage, std::fs::Permissions::from_mode(0o600)).unwrap();
    let table = text(&sandbox.run(&["accounts", "list"], &[]).stdout);
    assert!(row(&table, "backup").contains("25%") && row(&table, "backup").contains("50%"));
    assert!(table.contains("all accounts: 5H 25% used, 7D 50% used (1 of"));
    std::fs::set_permissions(&usage, std::fs::Permissions::from_mode(0o644)).unwrap();
    let table = text(&sandbox.run(&["accounts", "list"], &[]).stdout);
    assert!(!row(&table, "backup").contains("25%"));
}

#[test]
fn claude_accounts_status_interrupt_cleans_up_child() {
    use std::time::{Duration, Instant};
    for signal in [rustix::process::Signal::HUP, rustix::process::Signal::TERM] {
        let sandbox = Sandbox::new();
        let ready = sandbox.root.path().join("status-ready");
        let mut child = Command::new(env!("CARGO_BIN_EXE_duolane"))
            .env_clear()
            .env("HOME", sandbox.root.path())
            .env("PATH", sandbox.root.path().join("bin"))
            .env("DUOLANE_CONFIG_DIR", sandbox.config())
            .env("DUOLANE_STATE_DIR", sandbox.root.path().join("state"))
            .env("STATUS_READY", &ready)
            .args(["accounts", "list"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + wall_time::TEST_WATCHDOG;
        while !ready.exists() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        let pid = std::fs::read_to_string(&ready).ok();
        let sent = if pid.is_some() && child.try_wait().unwrap().is_none() {
            rustix::process::kill_process(
                rustix::process::Pid::from_raw(child.id() as i32).unwrap(),
                signal,
            )
            .is_ok()
        } else {
            false
        };
        let status = child.wait().unwrap();
        let alive = |pid: &str| {
            Command::new("/bin/kill")
                .args(["-0", pid])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .unwrap()
                .success()
        };
        let cleaned = pid.as_deref().is_some_and(|pid| !alive(pid));
        if !cleaned && let Some(pid) = &pid {
            let _ = Command::new("/bin/kill")
                .args(["-KILL", pid])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            let deadline = Instant::now() + wall_time::TEST_WATCHDOG;
            while alive(pid) && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        assert!(sent && !status.success() && cleaned);
    }
}

#[test]
fn a_killed_handoff_takes_its_status_check_along() {
    use std::os::unix::process::CommandExt;
    use std::time::{Duration, Instant};
    let sandbox = Sandbox::new();
    let ready = sandbox.root.path().join("status-ready");
    let mut handoff = Command::new(env!("CARGO_BIN_EXE_duolane"))
        .env_clear()
        .env("HOME", sandbox.root.path())
        .env("PATH", sandbox.root.path().join("bin"))
        .env("DUOLANE_CONFIG_DIR", sandbox.config())
        .env("DUOLANE_STATE_DIR", sandbox.root.path().join("state"))
        .env("DUOLANE_HANDOFF", std::process::id().to_string())
        .env("STATUS_READY", &ready)
        .args(["accounts", "login", "backup"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .unwrap();
    let within = |done: &dyn Fn() -> bool| {
        let deadline = Instant::now() + wall_time::TEST_WATCHDOG;
        while !done() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        done()
    };
    let started = within(&|| ready.exists());
    let group = rustix::process::Pid::from_raw(handoff.id() as i32).unwrap();
    let status = std::fs::read_to_string(&ready).ok();
    let status = status.and_then(|id| rustix::process::Pid::from_raw(id.parse().ok()?));
    let joined = status.is_some_and(|id| rustix::process::getpgid(Some(id)) == Ok(group));
    rustix::process::kill_process_group(group, rustix::process::Signal::KILL).unwrap();
    handoff.wait().unwrap();
    assert!(started, "no status check started");
    let status = status.unwrap();
    if !joined {
        let _ = rustix::process::kill_process(status, rustix::process::Signal::KILL);
    }
    assert!(joined, "the status check left the group of its handoff");
    assert!(within(
        &|| rustix::process::test_kill_process(status).is_err()
    ));
}

#[test]
fn status_checks_work_when_the_launcher_ignores_child_signals() {
    use std::os::unix::process::CommandExt;
    let sandbox = Sandbox::new();
    let mut command = Command::new(env!("CARGO_BIN_EXE_duolane"));
    command
        .env_clear()
        .env("HOME", sandbox.root.path())
        .env("PATH", sandbox.root.path().join("bin"))
        .env("DUOLANE_CONFIG_DIR", sandbox.config())
        .env("DUOLANE_STATE_DIR", sandbox.root.path().join("state"))
        .args(["accounts", "list"])
        .stdin(Stdio::null());
    unsafe {
        command.pre_exec(|| {
            libc::signal(libc::SIGCHLD, libc::SIG_IGN);
            Ok(())
        });
    }
    let output = command.output().unwrap();
    assert!(row(&text(&output.stdout), "default").contains("First@example.com"));
}

#[test]
fn claude_accounts_status_rejects_timeout_after_json() {
    let sandbox = Sandbox::new();
    let started = std::time::Instant::now();
    let output = sandbox.run(&["accounts", "list"], &[("STATUS_HANG", "1")]);
    assert!(output.status.success());
    assert!(started.elapsed() < std::time::Duration::from_secs(15));
    assert!(row(&text(&output.stdout), "default").contains("unknown"));
}

#[test]
fn claude_accounts_status_rejects_unexpected_exit() {
    let sandbox = Sandbox::new();
    sandbox.login("badexit");
    let output = sandbox.run(&["accounts", "list"], &[]);
    assert!(output.status.success());
    assert!(row(&text(&output.stdout), "badexit").contains("unknown"));
}

#[test]
fn claude_accounts_login_reports_account_and_duplicate() {
    let sandbox = Sandbox::new();
    let backup = sandbox.login("backup");
    assert!(text(&backup.stdout).contains("second@example.com"));
    assert!(!text(&backup.stderr).contains("same account"));
    let copy = sandbox.login("copy");
    assert!(text(&copy.stdout).contains("First@example.com"));
    assert!(text(&copy.stderr).contains("same account as default"));
}

#[test]
fn claude_accounts_remove_preserves_concurrent_selection() {
    let sandbox = Sandbox::new();
    sandbox.login("backup");
    sandbox.login("copy");
    assert!(
        sandbox
            .run(&["accounts", "use", "backup"], &[])
            .status
            .success()
    );
    let mut child = Command::new(env!("CARGO_BIN_EXE_duolane"))
        .env_clear()
        .env("HOME", sandbox.root.path())
        .env("PATH", sandbox.root.path().join("bin"))
        .env("DUOLANE_CONFIG_DIR", sandbox.config())
        .env("DUOLANE_STATE_DIR", sandbox.root.path().join("state"))
        .env("LOGOUT_FILE", sandbox.logout_file())
        .env("WAIT_DIR", sandbox.root.path())
        .args(["accounts", "remove", "backup", "--yes"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let deadline = std::time::Instant::now() + wall_time::TEST_WATCHDOG;
    while !sandbox.root.path().join("started").exists() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let started = sandbox.root.path().join("started").exists();
    let stable_lock = sandbox
        .config()
        .join("claude-accounts/.profile-backup.lock")
        .is_file();
    let busy = !sandbox
        .run(&["accounts", "login", "backup"], &[])
        .status
        .success();
    let selected = sandbox
        .run(&["accounts", "use", "copy"], &[])
        .status
        .success();
    std::fs::write(sandbox.root.path().join("release"), b"").unwrap();
    let removed = child.wait().unwrap().success();
    assert!(started && stable_lock && busy && selected && removed);
    assert_eq!(
        std::fs::read(sandbox.config().join("claude-accounts/.selected")).unwrap(),
        b"copy\n"
    );
}

#[test]
fn claude_accounts_remove_signs_out_and_keeps_shared_history() {
    let sandbox = Sandbox::new();
    sandbox.login("backup");
    let shared = sandbox.root.path().join(".claude/projects/project");
    std::fs::create_dir_all(&shared).unwrap();
    std::fs::write(shared.join("session.jsonl"), b"history").unwrap();
    let projects = sandbox.profile("backup").join("projects");
    std::fs::create_dir(&projects).unwrap();
    symlink(&shared, projects.join("project")).unwrap();
    let legacy_meta = sandbox.profile("backup").join(".duolane-projects");
    std::fs::create_dir(&legacy_meta).unwrap();
    std::fs::write(legacy_meta.join("project"), b"/work/project").unwrap();
    std::fs::set_permissions(
        legacy_meta.join("project"),
        std::fs::Permissions::from_mode(0o600),
    )
    .unwrap();
    assert!(
        sandbox
            .run(&["accounts", "use", "backup"], &[])
            .status
            .success()
    );
    let kept = |output: Output, message: &str| {
        assert!(!output.status.success());
        assert!(text(&output.stderr).contains(message));
        assert!(sandbox.profile("backup").join(".duolane-ready").exists());
        assert!(!sandbox.logout_file().exists());
    };
    kept(
        sandbox.run(&["accounts", "remove", "backup"], &[]),
        "requires terminal confirmation",
    );
    kept(
        sandbox.run(&["accounts", "remove", "default", "--yes"], &[]),
        "invalid profile name",
    );
    kept(
        sandbox.run(&["accounts", "remove", "nope", "--yes"], &[]),
        "unknown profile",
    );
    kept(
        sandbox.run(
            &["accounts", "remove", "backup", "--yes"],
            &[("LOGOUT_FAIL", "1")],
        ),
        "Claude logout failed",
    );
    let removed = sandbox.run(&["accounts", "remove", "backup", "--yes"], &[]);
    assert!(removed.status.success());
    assert!(!sandbox.profile("backup").exists());
    assert_eq!(
        Path::new(&std::fs::read_to_string(sandbox.logout_file()).unwrap()),
        sandbox
            .config()
            .canonicalize()
            .unwrap()
            .join("claude-accounts/backup")
    );
    assert_eq!(
        std::fs::read(shared.join("session.jsonl")).unwrap(),
        b"history"
    );
    assert_eq!(
        std::fs::read(sandbox.config().join("claude-accounts/.selected")).unwrap(),
        b"default\n"
    );
}

fn selected(sandbox: &Sandbox) -> Option<Vec<u8>> {
    std::fs::read(sandbox.config().join("claude-accounts/.selected")).ok()
}

#[test]
fn claude_accounts_switch_next_skips_same_account_and_keeps_selection_on_launch_failure() {
    let sandbox = Sandbox::new();
    sandbox.login("copy");
    sandbox.login("signedout");
    sandbox.login("zzz");
    let output = sandbox.run(&["accounts", "switch", "--next"], &[]);
    assert!(!output.status.success());
    assert_eq!(selected(&sandbox).as_deref(), Some(&b"zzz\n"[..]));
    let stderr = text(&output.stderr);
    assert!(stderr.contains("zzz is now selected"));
    assert!(stderr.contains("same Claude arguments"));
    assert!(stderr.contains("duolane claude --continue"));
    let output = sandbox.run(
        &[
            "accounts",
            "switch",
            "default",
            "--",
            "--resume",
            "private-session",
        ],
        &[],
    );
    let stderr = text(&output.stderr);
    assert!(stderr.contains("duolane claude`"));
    assert!(!stderr.contains("--continue"));
    assert!(!stderr.contains("private-session"));
}

#[test]
fn claude_accounts_switch_rejects_current_selection_and_lone_account() {
    let sandbox = Sandbox::new();
    sandbox.login("copy");
    let current = sandbox.run(&["accounts", "switch", "default"], &[]);
    assert!(text(&current.stderr).contains("already selected"));
    let lone = sandbox.run(&["accounts", "switch", "--next"], &[]);
    assert!(text(&lone.stderr).contains("no other profile"));
    let both = sandbox.run(&["accounts", "switch", "copy", "--next"], &[]);
    assert!(!both.status.success());
    assert_eq!(selected(&sandbox), None);
}

#[test]
fn claude_accounts_switch_refuses_inside_claude_code_or_config_override() {
    let sandbox = Sandbox::new();
    sandbox.login("backup");
    let inside = sandbox.run(&["accounts", "switch", "backup"], &[("CLAUDECODE", "1")]);
    assert!(text(&inside.stderr).contains("CLAUDECODE is set"));
    let config = sandbox.root.path().join("explicit");
    let overridden = sandbox.run(
        &["accounts", "switch", "backup"],
        &[("CLAUDE_CONFIG_DIR", config.to_str().unwrap())],
    );
    assert!(text(&overridden.stderr).contains("CLAUDE_CONFIG_DIR is set"));
    assert_eq!(selected(&sandbox), None);
}

#[test]
fn claude_accounts_switch_rejects_environment_before_selection() {
    let sandbox = Sandbox::new();
    sandbox.login("backup");
    let output = sandbox.run(
        &[
            "accounts",
            "switch",
            "backup",
            "--",
            "--environment=example",
        ],
        &[],
    );
    assert!(text(&output.stderr).contains("--environment is unsupported"));
    assert_eq!(selected(&sandbox), None);
}

#[test]
fn claude_accounts_switch_next_allows_unknown_status() {
    let sandbox = Sandbox::new();
    sandbox.login("badexit");
    let output = sandbox.run(&["accounts", "switch", "--next"], &[]);
    assert!(!output.status.success());
    assert_eq!(selected(&sandbox).as_deref(), Some(&b"badexit\n"[..]));
}

#[test]
fn claude_accounts_remove_deletes_config_metadata_backups_and_preserves_shared_sources() {
    let sandbox = Sandbox::new();
    sandbox.login("backup");
    let claude = sandbox.root.path().join(".claude");
    std::fs::create_dir_all(claude.join("agents")).unwrap();
    std::fs::write(claude.join("agents/shared.md"), b"shared-agent").unwrap();
    std::fs::create_dir_all(claude.join("skills/alpha")).unwrap();
    std::fs::write(claude.join("skills/alpha/SKILL.md"), b"shared-skill").unwrap();
    let session_items = ["projects", "file-history", "plans", "tasks", "paste-cache"];
    for item in session_items {
        std::fs::create_dir_all(claude.join(item)).unwrap();
        std::fs::write(claude.join(item).join("keep.dat"), item.as_bytes()).unwrap();
    }

    let profile = sandbox.profile("backup");
    symlink(claude.join("agents"), profile.join("agents")).unwrap();
    std::fs::create_dir_all(profile.join("skills")).unwrap();
    symlink(claude.join("skills/alpha"), profile.join("skills/alpha")).unwrap();
    for item in session_items {
        symlink(claude.join(item), profile.join(item)).unwrap();
    }
    let backups = profile.join(".duolane-config/backups/migration-toy");
    let session_backups = profile.join(".duolane-config/backups/session-migration-toy/plans");
    std::fs::create_dir_all(&backups).unwrap();
    std::fs::create_dir_all(&session_backups).unwrap();
    std::fs::set_permissions(
        profile.join(".duolane-config"),
        std::fs::Permissions::from_mode(0o700),
    )
    .unwrap();
    std::fs::set_permissions(
        profile.join(".duolane-config/backups"),
        std::fs::Permissions::from_mode(0o700),
    )
    .unwrap();
    std::fs::set_permissions(&backups, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::set_permissions(
        profile.join(".duolane-config/backups/session-migration-toy"),
        std::fs::Permissions::from_mode(0o700),
    )
    .unwrap();
    std::fs::set_permissions(&session_backups, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::write(
        profile.join(".duolane-config/copies.json"),
        b"{\"version\":1,\"files\":{}}\n",
    )
    .unwrap();
    std::fs::set_permissions(
        profile.join(".duolane-config/copies.json"),
        std::fs::Permissions::from_mode(0o600),
    )
    .unwrap();
    std::fs::write(backups.join("settings.json"), b"{}\n").unwrap();
    std::fs::set_permissions(
        backups.join("settings.json"),
        std::fs::Permissions::from_mode(0o600),
    )
    .unwrap();
    std::fs::write(session_backups.join("conflict.md"), b"backed-up").unwrap();
    std::fs::set_permissions(
        session_backups.join("conflict.md"),
        std::fs::Permissions::from_mode(0o600),
    )
    .unwrap();

    let removed = sandbox.run(&["accounts", "remove", "backup", "--yes"], &[]);
    assert!(removed.status.success());
    assert!(!profile.exists());
    assert!(!profile.join(".duolane-config").exists());
    assert_eq!(
        std::fs::read(claude.join("agents/shared.md")).unwrap(),
        b"shared-agent"
    );
    assert_eq!(
        std::fs::read(claude.join("skills/alpha/SKILL.md")).unwrap(),
        b"shared-skill"
    );
    for item in session_items {
        assert_eq!(
            std::fs::read(claude.join(item).join("keep.dat")).unwrap(),
            item.as_bytes()
        );
    }
}

fn selected_backup_sandbox() -> Sandbox {
    let sandbox = Sandbox::new();
    sandbox.login("backup");
    assert!(
        sandbox
            .run(&["accounts", "use", "backup"], &[])
            .status
            .success()
    );
    sandbox
}

fn assert_removal_refused_untouched(sandbox: &Sandbox, output: Output) {
    assert!(!output.status.success());
    assert!(text(&output.stderr).contains("cannot be removed safely"));
    assert!(sandbox.profile("backup").join(".duolane-ready").exists());
    assert!(!sandbox.logout_file().exists());
    assert_eq!(
        std::fs::read(sandbox.config().join("claude-accounts/.selected")).unwrap(),
        b"backup\n"
    );
}

#[test]
fn claude_accounts_remove_refuses_unreadable_nested_directory_before_logout() {
    let sandbox = selected_backup_sandbox();
    let locked = sandbox.profile("backup").join("sub/locked");
    std::fs::create_dir_all(&locked).unwrap();
    std::fs::write(locked.join("kept.txt"), b"kept").unwrap();
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();

    let refused = sandbox.run(&["accounts", "remove", "backup", "--yes"], &[]);
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert_removal_refused_untouched(&sandbox, refused);
    assert_eq!(std::fs::read(locked.join("kept.txt")).unwrap(), b"kept");

    let removed = sandbox.run(&["accounts", "remove", "backup", "--yes"], &[]);
    assert!(removed.status.success());
    assert!(!sandbox.profile("backup").exists());
}

#[test]
fn claude_accounts_remove_refuses_default_claude_directory_inside_profile() {
    let sandbox = selected_backup_sandbox();
    let inside = sandbox.profile("backup").join("sub");
    std::fs::create_dir(&inside).unwrap();
    std::fs::set_permissions(&inside, std::fs::Permissions::from_mode(0o700)).unwrap();
    let default_dir = sandbox.root.path().join(".claude");
    symlink(&inside, &default_dir).unwrap();

    let refused = sandbox.run(&["accounts", "remove", "backup", "--yes"], &[]);
    assert_removal_refused_untouched(&sandbox, refused);
    assert_eq!(std::fs::read_link(&default_dir).unwrap(), inside);
    assert!(inside.is_dir());

    std::fs::remove_file(&default_dir).unwrap();
    let removed = sandbox.run(&["accounts", "remove", "backup", "--yes"], &[]);
    assert!(removed.status.success());
    assert!(!sandbox.profile("backup").exists());
}
