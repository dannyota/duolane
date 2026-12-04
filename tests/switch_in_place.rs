#![cfg(unix)]

#[path = "support/hermetic.rs"]
mod hermetic;

use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use duolane::intercept::{InterceptListener, intercept_dir};
use tempfile::TempDir;

const WAIT: Duration = Duration::from_secs(20);
const SESSION: &str = "0b9c2f7e-1d3a-4c5b-8e6f-7a8b9c0d1e2f";
const FAKE_CLAUDE: &str = r#"#!/bin/sh
case "$1" in auth) exit 1;; esac
for argument in "$@"; do printf 'arg:%s\n' "$argument" >> "$FAKE_LOG"; done
printf 'launch:%s\nconfig:%s\n' "$DUOLANE_LAUNCH" "$CLAUDE_CONFIG_DIR" >> "$FAKE_LOG"
case " $* " in *" --resume "*) exit 7;; esac
exec sleep 30
"#;

fn private_dir(path: &Path) {
    std::fs::create_dir_all(path).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
}

fn private_file(path: &Path, contents: &str) {
    std::fs::write(path, contents).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
}

fn terminal() -> (std::fs::File, std::fs::File) {
    unsafe {
        let mut master = -1;
        let mut slave = -1;
        assert_eq!(
            libc::openpty(
                &mut master,
                &mut slave,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            ),
            0
        );
        let master = std::fs::File::from_raw_fd(master);
        let slave = std::fs::File::from_raw_fd(slave);
        for file in [&master, &slave] {
            assert_eq!(
                libc::fcntl(file.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC),
                0
            );
        }
        (master, slave)
    }
}

struct Sandbox {
    root: TempDir,
    config: PathBuf,
    state: PathBuf,
    port: u16,
}

impl Sandbox {
    fn path(&self, name: &str) -> PathBuf {
        self.root.path().join(name)
    }

    fn command(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_duolane"));
        command
            .env_clear()
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", self.path("bin").display()),
            )
            .env("HOME", self.path("home"))
            .env("DUOLANE_CONFIG_DIR", &self.config)
            .env("DUOLANE_STATE_DIR", &self.state)
            .env("CODEX_HOME", self.path("codex"))
            .env("DUOLANE_INTERCEPT_PORT", self.port.to_string())
            .env("FAKE_LOG", self.path("log"))
            .current_dir(self.path("project"));
        command
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.path("log")).unwrap_or_default()
    }

    fn wait_for(&self, line: impl Fn(&str) -> bool) -> String {
        let deadline = Instant::now() + WAIT;
        loop {
            if let Some(found) = self.log().lines().find(|text| line(text)) {
                return found.to_owned();
            }
            assert!(Instant::now() < deadline, "log: {}", self.log());
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

async fn sandbox() -> Sandbox {
    let listener = InterceptListener::bind(0).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(listener.serve(axum::Router::new(), std::future::pending()));
    let root = TempDir::new().unwrap();
    for dir in ["home", "project", "bin", "codex"] {
        std::fs::create_dir_all(root.path().join(dir)).unwrap();
    }
    let script = root.path().join("bin/claude");
    std::fs::write(&script, FAKE_CLAUDE).unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let config = intercept_dir().parent().unwrap().to_path_buf();
    let state = root.path().join("state");
    private_dir(&state);
    let profile = config.join("claude-accounts/backup");
    private_dir(&profile);
    private_file(&profile.join(".duolane-ready"), "ready\n");
    let cwd = root.path().join("project").canonicalize().unwrap();
    let key: String = cwd
        .to_str()
        .unwrap()
        .bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() {
                b as char
            } else {
                '-'
            }
        })
        .collect();
    let source = root.path().join("home/.claude/projects").join(&key);
    std::fs::create_dir_all(&source).unwrap();
    std::fs::create_dir_all(profile.join("projects")).unwrap();
    private_dir(&profile.join(".duolane-projects"));
    std::os::unix::fs::symlink(
        source.canonicalize().unwrap(),
        profile.join("projects").join(&key),
    )
    .unwrap();
    private_file(
        &profile.join(".duolane-projects").join(&key),
        cwd.to_str().unwrap(),
    );
    Sandbox {
        root,
        config,
        state,
        port,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn switch_here_restarts_the_session_under_the_profile_and_resumes_it_by_id() {
    let sandbox = sandbox().await;
    let (_master, slave) = terminal();
    let mut claude = sandbox.command();
    claude
        .args(["claude", "--model", "toy", "fix the bug"])
        .stdin(Stdio::from(slave))
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    let mut claude = claude.spawn().unwrap();
    let launch = sandbox
        .wait_for(|line| line.starts_with("launch:"))
        .trim_start_matches("launch:")
        .to_owned();
    let dir = sandbox.state.join("launches").join(&launch);
    assert!(dir.is_dir());

    let here = |launch: &str, target: &str| {
        let mut command = sandbox.command();
        command
            .env("DUOLANE_LAUNCH", launch)
            .args(["accounts", "switch", "--here", target])
            .stdin(Stdio::null())
            .output()
            .unwrap()
    };
    let early = here(&launch, "backup");
    assert!(!early.status.success());
    assert!(String::from_utf8_lossy(&early.stderr).contains("has not sent a request"));

    private_file(&dir.join("session"), SESSION);
    for (hostile, reason) in [
        (launch.as_str(), "unknown profile"),
        (
            "0123456789abcdef0123456789abcdef",
            "no longer accepts a switch",
        ),
    ] {
        let refused = here(hostile, "nosuch");
        assert!(!refused.status.success());
        assert!(String::from_utf8_lossy(&refused.stderr).contains(reason));
    }
    assert!(claude.try_wait().unwrap().is_none());

    let accepted = here(&launch, "backup");
    assert!(
        accepted.status.success(),
        "{}",
        String::from_utf8_lossy(&accepted.stderr)
    );
    assert!(String::from_utf8_lossy(&accepted.stdout).contains("Switching to backup"));

    let status = tokio::task::spawn_blocking(move || claude.wait().unwrap())
        .await
        .unwrap();
    assert_eq!(status.code(), Some(7));
    let log = sandbox.log();
    let resumed: Vec<&str> = log
        .rsplit("launch:")
        .nth(1)
        .unwrap()
        .lines()
        .filter_map(|line| line.strip_prefix("arg:"))
        .collect();
    assert!(resumed.ends_with(&["--model", "toy", "--resume", SESSION]));
    assert!(!resumed.contains(&"fix the bug"));
    let backup = sandbox.config.join("claude-accounts/backup");
    assert_eq!(
        sandbox.wait_for(|line| line.starts_with("config:") && line != "config:"),
        format!("config:{}", backup.canonicalize().unwrap().display())
    );
    assert!(!dir.exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn supervisor_survives_interrupt_and_passes_terminate_to_claude() {
    use std::os::unix::process::ExitStatusExt;
    let sandbox = sandbox().await;
    let (_master, slave) = terminal();
    let mut claude = sandbox.command();
    claude
        .args(["claude"])
        .stdin(Stdio::from(slave))
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut claude = claude.spawn().unwrap();
    sandbox.wait_for(|line| line.starts_with("launch:"));
    let pid = i32::try_from(claude.id()).unwrap();
    unsafe {
        libc::kill(pid, libc::SIGINT);
    }
    std::thread::sleep(Duration::from_millis(300));
    assert!(claude.try_wait().unwrap().is_none());
    unsafe {
        libc::kill(pid, libc::SIGTERM);
    }
    let status = tokio::task::spawn_blocking(move || claude.wait().unwrap())
        .await
        .unwrap();
    assert_eq!(status.signal(), Some(libc::SIGTERM));
}
