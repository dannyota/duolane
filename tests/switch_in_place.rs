#![cfg(unix)]

#[path = "support/hermetic.rs"]
mod hermetic;

#[path = "support/watchdog.rs"]
mod wall_time;

use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use duolane::intercept::{InterceptListener, intercept_dir};
use rustix::termios::{self, LocalModes};
use tempfile::TempDir;

const WAIT: Duration = wall_time::TEST_WATCHDOG;
const SESSION: &str = "0b9c2f7e-1d3a-4c5b-8e6f-7a8b9c0d1e2f";
const FAKE_CLAUDE: &str = r#"#!/bin/sh
case "$1" in auth)
  printf 'auth-launch:%s\n' "${DUOLANE_LAUNCH-unset}" >> "$FAKE_LOG"
  if [ "$2" = "status" ]; then
    if [ -n "$CLAUDE_CONFIG_DIR" ]; then
      name=$(basename "$CLAUDE_CONFIG_DIR")
    else
      name=default
    fi
    if [ -n "$FAKE_AUTH_HOLD_PID_FILE" ]; then
      sleep 90 &
      sub=$!
      tmp="${FAKE_AUTH_HOLD_PID_FILE}.${name}.tmp"
      printf '%s %s\n' "$$" "$sub" > "$tmp"
      mv "$tmp" "${FAKE_AUTH_HOLD_PID_FILE}.${name}"
      wait
      exit 0
    fi
    printf '{"loggedIn":true,"email":"%s@example.com","orgId":"org-%s"}\n' "$name" "$name"
    exit 0
  fi
  exit 1
;; esac
if [ -n "$FAKE_CHECK_TTY_ON_RESUME" ]; then
  case " $* " in *" --resume "*)
    if stty -g < /dev/tty >/dev/null 2>&1; then
      state=$(stty -a < /dev/tty 2>/dev/null)
      case "$state" in
        *" -echo "*|*" -icanon "*) printf 'tty-restored:no\n' >> "$FAKE_LOG" ;;
        *) printf 'tty-restored:yes\n' >> "$FAKE_LOG" ;;
      esac
    fi
  ;; esac
fi
if [ -n "$FAKE_MANGLE_TTY" ]; then
  stty -echo -icanon < /dev/tty 2>/dev/null || true
fi
for argument in "$@"; do printf 'arg:%s\n' "$argument" >> "$FAKE_LOG"; done
printf 'launch:%s\nproxy:%s\nconfig:%s\n' "${DUOLANE_LAUNCH-unset}" "$HTTPS_PROXY" "$CLAUDE_CONFIG_DIR" >> "$FAKE_LOG"
printf 'plugins:%s\n' "${CLAUDE_CODE_PLUGIN_CACHE_DIR-unset}" >> "$FAKE_LOG"
if [ -n "$DUOLANE_LAUNCH" ] && [ -f "$DUOLANE_STATE_DIR/launches/$DUOLANE_LAUNCH/profile" ]; then
  printf 'meta-profile:%s\n' "$(cat "$DUOLANE_STATE_DIR/launches/$DUOLANE_LAUNCH/profile")" >> "$FAKE_LOG"
fi
if [ -n "$FAKE_EXIT_IMMEDIATELY" ]; then
  printf 'stdout-body\n'
  exit 0
fi
if [ -n "$FAKE_TRAP_TTY_SIGS" ]; then
  trap 'printf "sig:INT\n" >> "$FAKE_LOG"' INT
  trap 'printf "sig:QUIT\n" >> "$FAKE_LOG"' QUIT
  printf 'ready:%s\n' "$$" >> "$FAKE_LOG"
  while :; do sleep 0.05; done
fi
if [ -n "$FAKE_IGNORE_SIGNAL" ]; then
  trap '' "$FAKE_IGNORE_SIGNAL"
  printf 'pid:%s\n' "$$" >> "$FAKE_LOG"
  while :; do sleep 0.05; done
fi
if [ -n "$FAKE_SLOW_EXIT_CHECK_REAP" ]; then
  case " $* " in
    *" --resume "*)
      first_pid=$(cat "$FAKE_FIRST_PID_FILE")
      if kill -0 "$first_pid" 2>/dev/null; then
        printf 'first-alive:yes\n' >> "$FAKE_LOG"
      else
        printf 'first-alive:no\n' >> "$FAKE_LOG"
      fi
      printf 'second-start:%s\n' "$$" >> "$FAKE_LOG"
      exit 7
      ;;
    *)
      printf '%s\n' "$$" > "$FAKE_FIRST_PID_FILE"
      trap 'sleep 0.3; printf "first-exiting:%s\n" "$$" >> "$FAKE_LOG"; exit 0' TERM
      printf 'first-ready:%s\n' "$$" >> "$FAKE_LOG"
      while :; do sleep 0.05; done
      ;;
  esac
fi
if [ -n "$FAKE_CORRUPT_SESSION_ON_TERM" ]; then
  trap 'printf "not-a-uuid" > "$DUOLANE_STATE_DIR/launches/$DUOLANE_LAUNCH/session"; exit 0' TERM
  printf 'trap-ready\n' >> "$FAKE_LOG"
  while :; do sleep 0.05; done
fi
if [ -n "$FAKE_HOLD_ON_TERM_FILE" ]; then
  case " $* " in *" --resume "*) exit 7;; esac
  trap ': > "$FAKE_HOLD_ON_TERM_FILE.stopping"; while [ ! -e "$FAKE_HOLD_ON_TERM_FILE.go" ]; do sleep 0.05; done; exit 0' TERM
  printf 'trap-ready\n' >> "$FAKE_LOG"
  while :; do sleep 0.05; done
fi
case " $* " in *" --resume "*) exit 7;; esac
exec sleep 90
"#;

fn private_dir(path: &Path) {
    std::fs::create_dir_all(path).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
}

fn private_file(path: &Path, contents: &str) {
    std::fs::write(path, contents).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
}

struct Pty {
    master: std::fs::File,
    output: Arc<Mutex<Vec<u8>>>,
}

impl Pty {
    fn open() -> (Self, std::fs::File) {
        let (master, slave) = unsafe {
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
        };
        let mut reader = master.try_clone().unwrap();
        let output = Arc::new(Mutex::new(Vec::new()));
        let sink = output.clone();
        std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => sink.lock().unwrap().extend_from_slice(&buf[..n]),
                    Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(_) => break,
                }
            }
        });
        (Self { master, output }, slave)
    }

    fn write(&mut self, bytes: &[u8]) {
        self.master.write_all(bytes).unwrap();
        self.master.flush().unwrap();
    }

    fn output(&self) -> Vec<u8> {
        self.output.lock().unwrap().clone()
    }
}

fn attach_controlling_terminal(command: &mut Command, slave: &std::fs::File, bind_stdout: bool) {
    command.stdin(Stdio::from(slave.try_clone().unwrap()));
    if bind_stdout {
        command.stdout(Stdio::from(slave.try_clone().unwrap()));
    }
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            if libc::ioctl(0, libc::TIOCSCTTY as _, 0) == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
}

fn spawn_on_pty(mut command: Command) -> (Child, Pty) {
    let (pty, slave) = Pty::open();
    attach_controlling_terminal(&mut command, &slave, true);
    let child = command.spawn().unwrap();
    drop(slave);
    (child, pty)
}

fn wait_until(predicate: impl Fn() -> bool, detail: &str) {
    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline {
        if predicate() {
            return;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    panic!("timed out waiting for {detail}");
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
            assert!(Instant::now() < deadline, "wait_for timed out");
            std::thread::sleep(Duration::from_millis(25));
        }
    }

    fn register_profile(&self, name: &str) -> PathBuf {
        let profile = self.config.join("claude-accounts").join(name);
        private_dir(&profile);
        private_file(&profile.join(".duolane-ready"), "ready\n");
        profile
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
    let _ = std::fs::remove_file(config.join("claude-accounts/.selected"));
    let state = root.path().join("state");
    private_dir(&state);
    let sandbox = Sandbox {
        root,
        config,
        state,
        port,
    };
    sandbox.register_profile("backup");
    sandbox
}

#[tokio::test(flavor = "multi_thread")]
async fn switch_here_restarts_the_session_under_the_profile_and_resumes_it_by_id() {
    let sandbox = sandbox().await;
    let mut claude = sandbox.command();
    claude
        .args([
            "claude",
            "--model",
            "toy",
            "--permission-mode",
            "acceptEdits",
            "--add-dir",
            "/tmp/dir-a",
            "/tmp/dir-b",
            "--add-dir=/tmp/dir-c",
            "--dangerously-skip-permissions",
            "fix the bug",
            "--",
            "--add-dir",
            "/tmp/ignored",
        ])
        .stderr(Stdio::piped());
    let (mut claude, _master) = spawn_on_pty(claude);
    let launch = sandbox
        .wait_for(|line| line.starts_with("launch:"))
        .trim_start_matches("launch:")
        .to_owned();
    let dir = sandbox.state.join("launches").join(&launch);
    assert!(dir.is_dir());
    assert_eq!(
        sandbox.wait_for(|line| line.starts_with("meta-profile:")),
        "meta-profile:default"
    );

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
    assert!(resumed.ends_with(&[
        "--model",
        "toy",
        "--permission-mode",
        "acceptEdits",
        "--add-dir",
        "/tmp/dir-a",
        "/tmp/dir-b",
        "--add-dir=/tmp/dir-c",
        "--dangerously-skip-permissions",
        "--resume",
        SESSION,
    ]));
    assert!(!resumed.contains(&"fix the bug"));
    assert!(!resumed.contains(&"/tmp/ignored"));
    assert!(log.lines().any(|line| line == "meta-profile:backup"));
    let backup = sandbox.config.join("claude-accounts/backup");
    assert_eq!(
        sandbox.wait_for(|line| line.starts_with("config:") && line != "config:"),
        format!("config:{}", backup.canonicalize().unwrap().display())
    );
    let plugins = sandbox.path("home").join(".claude/plugins");
    assert_eq!(
        log.lines()
            .filter(|line| line.starts_with("plugins:"))
            .collect::<Vec<_>>(),
        [
            "plugins:unset".to_owned(),
            format!("plugins:{}", plugins.display())
        ]
    );
    assert!(!dir.exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn here_next_uses_launch_profile_and_killed_supervisor_dir_is_dead_and_cleaned() {
    let sandbox = sandbox().await;
    sandbox.register_profile("work");
    private_file(
        &sandbox.config.join("claude-accounts/.selected"),
        "backup\n",
    );

    let mut claude = sandbox.command();
    claude.args(["claude"]).stderr(Stdio::piped());
    let (mut claude, _pty) = spawn_on_pty(claude);
    let launch = sandbox
        .wait_for(|line| line.starts_with("launch:"))
        .trim_start_matches("launch:")
        .to_owned();
    let dir = sandbox.state.join("launches").join(&launch);
    assert_eq!(
        std::fs::read_to_string(dir.join("profile")).unwrap(),
        "backup"
    );

    private_file(
        &sandbox.config.join("claude-accounts/.selected"),
        "default\n",
    );
    private_file(&dir.join("session"), SESSION);

    let mut killed = sandbox.command();
    killed.args(["claude"]).stderr(Stdio::null());
    let (mut victim, _victim_pty) = spawn_on_pty(killed);
    let victim_launch = sandbox
        .wait_for(|line| line.starts_with("launch:") && line != format!("launch:{launch}"))
        .trim_start_matches("launch:")
        .to_owned();
    let victim_dir = sandbox.state.join("launches").join(&victim_launch);
    assert!(victim_dir.is_dir());
    victim.kill().unwrap();
    let _ = victim.wait().unwrap();
    assert!(victim_dir.is_dir());

    let dead_here = sandbox
        .command()
        .env("DUOLANE_LAUNCH", &victim_launch)
        .args(["accounts", "switch", "--here", "backup"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(!dead_here.status.success());
    assert!(String::from_utf8_lossy(&dead_here.stderr).contains("no longer running"));

    let mut cleaner = sandbox.command();
    cleaner
        .env("FAKE_EXIT_IMMEDIATELY", "1")
        .args(["claude"])
        .stderr(Stdio::null());
    let (mut cleaner_child, _cleaner_pty) = spawn_on_pty(cleaner);
    let _ = tokio::task::spawn_blocking(move || cleaner_child.wait().unwrap())
        .await
        .unwrap();
    assert!(!victim_dir.exists());
    assert!(dir.is_dir());

    let next_here = sandbox
        .command()
        .env("DUOLANE_LAUNCH", &launch)
        .args(["accounts", "switch", "--here", "--next"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(
        next_here.status.success(),
        "{}",
        String::from_utf8_lossy(&next_here.stderr)
    );
    assert!(String::from_utf8_lossy(&next_here.stdout).contains("Switching to work"));
    let _ = tokio::task::spawn_blocking(move || claude.wait().unwrap())
        .await
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(sandbox.config.join("claude-accounts/.selected")).unwrap(),
        "work\n"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn terminal_ctrl_c_and_ctrl_backslash_reach_child_and_keep_supervisor_alive() {
    let sandbox = sandbox().await;
    let mut claude = sandbox.command();
    claude
        .env("FAKE_TRAP_TTY_SIGS", "1")
        .args(["claude"])
        .stderr(Stdio::null());
    let (mut claude, mut pty) = spawn_on_pty(claude);
    sandbox.wait_for(|line| line.starts_with("ready:"));

    pty.write(b"\x03");
    sandbox.wait_for(|line| line == "sig:INT");
    std::thread::sleep(Duration::from_millis(150));
    assert!(claude.try_wait().unwrap().is_none());

    pty.write(b"\x1c");
    sandbox.wait_for(|line| line == "sig:QUIT");
    std::thread::sleep(Duration::from_millis(150));
    assert!(claude.try_wait().unwrap().is_none());

    let log = sandbox.log();
    assert_eq!(log.lines().filter(|line| *line == "sig:INT").count(), 1);
    assert_eq!(log.lines().filter(|line| *line == "sig:QUIT").count(), 1);

    let pid = i32::try_from(claude.id()).unwrap();
    unsafe {
        libc::kill(pid, libc::SIGTERM);
    }
    let status = tokio::task::spawn_blocking(move || claude.wait().unwrap())
        .await
        .unwrap();
    assert_eq!(status.signal(), Some(libc::SIGTERM));
}

#[tokio::test(flavor = "multi_thread")]
async fn sigterm_and_sighup_stop_and_reap_ignoring_child_without_replacement() {
    let sandbox = sandbox().await;
    let term_log = sandbox.path("term.log");
    let hup_log = sandbox.path("hup.log");

    let wait_file = |path: &Path, prefix: &str| -> String {
        let deadline = Instant::now() + WAIT;
        loop {
            let text = std::fs::read_to_string(path).unwrap_or_default();
            if let Some(found) = text.lines().find(|line| line.starts_with(prefix)) {
                return found.trim_start_matches(prefix).to_owned();
            }
            assert!(Instant::now() < deadline, "missing {prefix}");
            std::thread::sleep(Duration::from_millis(25));
        }
    };

    let mut term_cmd = sandbox.command();
    term_cmd
        .env("FAKE_LOG", &term_log)
        .env("FAKE_IGNORE_SIGNAL", "TERM")
        .args(["claude"])
        .stderr(Stdio::null());
    let (mut term_sup, _term_pty) = spawn_on_pty(term_cmd);
    let term_launch = wait_file(&term_log, "launch:");
    let term_child_pid: i32 = wait_file(&term_log, "pid:").parse().unwrap();

    let mut hup_cmd = sandbox.command();
    hup_cmd
        .env("FAKE_LOG", &hup_log)
        .env("FAKE_IGNORE_SIGNAL", "HUP")
        .args(["claude"])
        .stderr(Stdio::null());
    let (mut hup_sup, _hup_pty) = spawn_on_pty(hup_cmd);
    let hup_launch = wait_file(&hup_log, "launch:");
    let hup_child_pid: i32 = wait_file(&hup_log, "pid:").parse().unwrap();

    private_file(
        &sandbox
            .state
            .join("launches")
            .join(&term_launch)
            .join("session"),
        SESSION,
    );
    private_file(
        &sandbox
            .state
            .join("launches")
            .join(&hup_launch)
            .join("session"),
        SESSION,
    );

    unsafe {
        libc::kill(i32::try_from(term_sup.id()).unwrap(), libc::SIGTERM);
        libc::kill(i32::try_from(hup_sup.id()).unwrap(), libc::SIGHUP);
    }

    let term_wait = tokio::task::spawn_blocking(move || term_sup.wait().unwrap());
    let hup_wait = tokio::task::spawn_blocking(move || hup_sup.wait().unwrap());
    let (term_status, hup_status) = tokio::join!(term_wait, hup_wait);
    assert_eq!(term_status.unwrap().signal(), Some(libc::SIGKILL));
    assert_eq!(hup_status.unwrap().signal(), Some(libc::SIGKILL));

    assert_eq!(unsafe { libc::kill(term_child_pid, 0) }, -1);
    assert_eq!(unsafe { libc::kill(hup_child_pid, 0) }, -1);
    assert_eq!(
        std::fs::read_to_string(&term_log)
            .unwrap()
            .lines()
            .filter(|line| line.starts_with("launch:"))
            .count(),
        1
    );
    assert_eq!(
        std::fs::read_to_string(&hup_log)
            .unwrap()
            .lines()
            .filter(|line| line.starts_with("launch:"))
            .count(),
        1
    );
    assert!(!sandbox.state.join("launches").join(&term_launch).exists());
    assert!(!sandbox.state.join("launches").join(&hup_launch).exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn replacement_starts_only_after_previous_child_exits_and_is_reaped() {
    let sandbox = sandbox().await;
    let pid_file = sandbox.path("first.pid");
    let mut claude = sandbox.command();
    claude
        .env("FAKE_SLOW_EXIT_CHECK_REAP", "1")
        .env("FAKE_FIRST_PID_FILE", &pid_file)
        .args(["claude"])
        .stderr(Stdio::null());
    let (mut claude, _pty) = spawn_on_pty(claude);
    let launch = sandbox
        .wait_for(|line| line.starts_with("launch:"))
        .trim_start_matches("launch:")
        .to_owned();
    sandbox.wait_for(|line| line.starts_with("first-ready:"));
    private_file(
        &sandbox.state.join("launches").join(&launch).join("session"),
        SESSION,
    );

    let accepted = sandbox
        .command()
        .env("DUOLANE_LAUNCH", &launch)
        .args(["accounts", "switch", "--here", "backup"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(accepted.status.success());

    let status = tokio::task::spawn_blocking(move || claude.wait().unwrap())
        .await
        .unwrap();
    assert_eq!(status.code(), Some(7));

    let log = sandbox.log();
    let exiting_pos = log.find("first-exiting:").unwrap();
    let second_pos = log.find("second-start:").unwrap();
    assert!(exiting_pos < second_pos);
    assert!(log.lines().any(|line| line == "first-alive:no"));
}

#[tokio::test(flavor = "multi_thread")]
async fn stopped_child_terminal_modes_restored_without_leaking_to_redirected_output() {
    let sandbox = sandbox().await;

    let out_file = sandbox.path("redirect.out");
    let err_file = sandbox.path("redirect.err");
    let tty_file = sandbox.path("tty.state");
    let (pty, slave) = Pty::open();
    let mut exit_cmd = Command::new("/bin/sh");
    exit_cmd
        .env_clear()
        .env(
            "PATH",
            format!("{}:/usr/bin:/bin", sandbox.path("bin").display()),
        )
        .env("HOME", sandbox.path("home"))
        .env("DUOLANE_CONFIG_DIR", &sandbox.config)
        .env("DUOLANE_STATE_DIR", &sandbox.state)
        .env("CODEX_HOME", sandbox.path("codex"))
        .env("DUOLANE_INTERCEPT_PORT", sandbox.port.to_string())
        .env("FAKE_LOG", sandbox.path("log"))
        .env("FAKE_MANGLE_TTY", "1")
        .env("FAKE_EXIT_IMMEDIATELY", "1")
        .env("DUOLANE_BIN", env!("CARGO_BIN_EXE_duolane"))
        .env("OUT_FILE", &out_file)
        .env("ERR_FILE", &err_file)
        .env("TTY_FILE", &tty_file)
        .current_dir(sandbox.path("project"))
        .args([
            "-c",
            "\"$DUOLANE_BIN\" claude > \"$OUT_FILE\" 2> \"$ERR_FILE\"; rc=$?; stty -a < /dev/tty > \"$TTY_FILE\"; exit $rc",
        ])
        .stderr(Stdio::piped());
    attach_controlling_terminal(&mut exit_cmd, &slave, true);
    let child = exit_cmd.spawn().unwrap();
    drop(slave);
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    let tty_state = std::fs::read_to_string(&tty_file).unwrap();
    assert!(!tty_state.contains(" -echo "));
    assert!(!tty_state.contains(" -icanon "));
    assert!(
        pty.output()
            .windows(b"\x1b[?25h".len())
            .any(|w| w == b"\x1b[?25h")
    );
    assert!(!std::fs::read(&out_file).unwrap().contains(&0x1b));
    assert!(!std::fs::read(&err_file).unwrap().contains(&0x1b));
    drop(pty);

    let _ = std::fs::remove_file(sandbox.path("log"));
    let mut switch_cmd = sandbox.command();
    switch_cmd
        .env("FAKE_MANGLE_TTY", "1")
        .env("FAKE_CHECK_TTY_ON_RESUME", "1")
        .args(["claude"])
        .stderr(Stdio::null());
    let (mut child, pty) = spawn_on_pty(switch_cmd);
    let launch = sandbox
        .wait_for(|line| line.starts_with("launch:"))
        .trim_start_matches("launch:")
        .to_owned();
    private_file(
        &sandbox.state.join("launches").join(&launch).join("session"),
        SESSION,
    );
    let accepted = sandbox
        .command()
        .env("DUOLANE_LAUNCH", &launch)
        .args(["accounts", "switch", "--here", "backup"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(accepted.status.success());
    let _ = tokio::task::spawn_blocking(move || child.wait().unwrap())
        .await
        .unwrap();
    assert!(sandbox.log().lines().any(|line| line == "tty-restored:yes"));
    assert!(
        pty.output()
            .windows(b"\x1b[?25h".len())
            .any(|w| w == b"\x1b[?25h")
    );
    drop(pty);

    let _ = std::fs::remove_file(sandbox.path("log"));
    let _ = std::fs::remove_file(sandbox.config.join("claude-accounts/.selected"));
    let (pty, slave) = Pty::open();
    let slave_path = {
        let mut buf = [0 as libc::c_char; 128];
        assert_eq!(
            unsafe { libc::ttyname_r(slave.as_raw_fd(), buf.as_mut_ptr(), buf.len()) },
            0
        );
        PathBuf::from(
            unsafe { std::ffi::CStr::from_ptr(buf.as_ptr()) }
                .to_str()
                .unwrap(),
        )
    };
    let mut fail_after_stop_cmd = sandbox.command();
    fail_after_stop_cmd
        .env("FAKE_MANGLE_TTY", "1")
        .env("FAKE_CORRUPT_SESSION_ON_TERM", "1")
        .args(["claude"])
        .stderr(Stdio::piped());
    attach_controlling_terminal(&mut fail_after_stop_cmd, &slave, true);
    let child = fail_after_stop_cmd.spawn().unwrap();
    let launch = sandbox
        .wait_for(|line| line.starts_with("launch:"))
        .trim_start_matches("launch:")
        .to_owned();
    sandbox.wait_for(|line| line == "trap-ready");
    private_file(
        &sandbox.state.join("launches").join(&launch).join("session"),
        SESSION,
    );
    let accepted = sandbox
        .command()
        .env("DUOLANE_LAUNCH", &launch)
        .args(["accounts", "switch", "--here", "backup"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(accepted.status.success());
    let output = tokio::task::spawn_blocking(move || child.wait_with_output().unwrap())
        .await
        .unwrap();
    assert!(!output.status.success());
    let reopened = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NOCTTY)
        .open(&slave_path)
        .unwrap();
    let mode = termios::tcgetattr(&reopened).unwrap().local_modes;
    assert!(mode.contains(LocalModes::ECHO));
    assert!(mode.contains(LocalModes::ICANON));
    assert!(
        pty.output()
            .windows(b"\x1b[?25h".len())
            .any(|w| w == b"\x1b[?25h")
    );
    drop(reopened);
    drop(slave);
    drop(pty);
}

#[tokio::test(flavor = "multi_thread")]
async fn switch_refusal_before_stop_keeps_child_running_and_selection_unchanged() {
    let sandbox = sandbox().await;
    let bad = sandbox.register_profile("badproj");
    private_file(&bad.join("projects"), "not-a-dir");

    let mut claude = sandbox.command();
    claude.args(["claude"]).stderr(Stdio::null());
    let (mut claude, _pty) = spawn_on_pty(claude);
    let launch = sandbox
        .wait_for(|line| line.starts_with("launch:"))
        .trim_start_matches("launch:")
        .to_owned();
    let dir = sandbox.state.join("launches").join(&launch);
    private_file(&dir.join("session"), SESSION);

    let same = sandbox
        .command()
        .env("DUOLANE_LAUNCH", &launch)
        .args(["accounts", "switch", "--here", "default"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(!same.status.success());

    let bad_session_data = sandbox
        .command()
        .env("DUOLANE_LAUNCH", &launch)
        .args(["accounts", "switch", "--here", "badproj"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(!bad_session_data.status.success());
    assert!(!sandbox.path("home/.claude").exists());
    assert!(!bad.join("plans").exists());

    let lock_path = sandbox
        .config
        .join("claude-accounts")
        .join(".profile-backup.lock");
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(&lock_path)
        .unwrap();
    std::fs::set_permissions(&lock_path, std::fs::Permissions::from_mode(0o600)).unwrap();
    rustix::fs::flock(&lock, rustix::fs::FlockOperation::NonBlockingLockExclusive).unwrap();
    let busy_lock = sandbox
        .command()
        .env("DUOLANE_LAUNCH", &launch)
        .args(["accounts", "switch", "--here", "backup"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(!busy_lock.status.success());
    assert!(String::from_utf8_lossy(&busy_lock.stderr).contains("busy"));
    drop(lock);

    assert!(claude.try_wait().unwrap().is_none());
    assert!(!sandbox.config.join("claude-accounts/.selected").exists());
    unsafe {
        libc::kill(i32::try_from(claude.id()).unwrap(), libc::SIGTERM);
    }
    let _ = tokio::task::spawn_blocking(move || claude.wait().unwrap())
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn switch_prepares_unmigrated_target_without_prompt_and_rejects_busy_stop() {
    let sandbox = sandbox().await;
    let unmigrated = sandbox.register_profile("unmigrated");
    std::fs::create_dir_all(unmigrated.join("projects/local-proj")).unwrap();
    std::fs::write(
        unmigrated.join("projects/local-proj/turn.jsonl"),
        b"from-unmigrated",
    )
    .unwrap();
    std::fs::create_dir(unmigrated.join("plans")).unwrap();
    std::fs::write(unmigrated.join("plans/p.md"), b"plan-body").unwrap();
    private_dir(&unmigrated.join(".duolane-projects"));
    private_file(&unmigrated.join(".duolane-projects/rec"), "/work/rec");

    let hold_prefix = sandbox.path("hold");
    let mut claude = sandbox.command();
    claude
        .env("FAKE_HOLD_ON_TERM_FILE", &hold_prefix)
        .args(["claude"])
        .stderr(Stdio::piped());
    let (claude, _pty) = spawn_on_pty(claude);
    let launch = sandbox
        .wait_for(|line| line.starts_with("launch:"))
        .trim_start_matches("launch:")
        .to_owned();
    sandbox.wait_for(|line| line == "trap-ready");
    let dir = sandbox.state.join("launches").join(&launch);
    private_file(&dir.join("session"), SESSION);

    let accepted = sandbox
        .command()
        .env("DUOLANE_LAUNCH", &launch)
        .args(["accounts", "switch", "--here", "unmigrated"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(
        accepted.status.success(),
        "{}",
        String::from_utf8_lossy(&accepted.stderr)
    );

    let stopping_marker = PathBuf::from(format!("{}.stopping", hold_prefix.display()));
    wait_until(|| stopping_marker.exists(), "child entered stop phase");
    let busy = sandbox
        .command()
        .env("DUOLANE_LAUNCH", &launch)
        .args(["accounts", "switch", "--here", "backup"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(!busy.status.success());
    assert!(String::from_utf8_lossy(&busy.stderr).contains("in progress"));

    std::fs::write(format!("{}.go", hold_prefix.display()), b"").unwrap();
    let output = tokio::task::spawn_blocking(move || claude.wait_with_output().unwrap())
        .await
        .unwrap();
    assert_eq!(output.status.code(), Some(7));

    let canonical_claude = sandbox.path("home").canonicalize().unwrap().join(".claude");
    for item in ["projects", "file-history", "plans", "tasks", "paste-cache"] {
        assert_eq!(
            std::fs::read_link(unmigrated.join(item)).unwrap(),
            canonical_claude.join(item)
        );
    }
    assert!(!unmigrated.join(".duolane-projects").exists());
    assert_eq!(
        std::fs::read(canonical_claude.join("projects/local-proj/turn.jsonl")).unwrap(),
        b"from-unmigrated"
    );
    assert_eq!(
        std::fs::read(canonical_claude.join("plans/p.md")).unwrap(),
        b"plan-body"
    );
    assert_eq!(
        std::fs::read_to_string(sandbox.config.join("claude-accounts/.selected")).unwrap(),
        "unmigrated\n"
    );
    assert!(!dir.exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn switch_second_uuid_check_refuses_corrupted_session_after_stop() {
    let sandbox = sandbox().await;

    let mut claude = sandbox.command();
    claude
        .env("FAKE_CORRUPT_SESSION_ON_TERM", "1")
        .args(["claude"])
        .stderr(Stdio::piped());
    let (claude, _pty) = spawn_on_pty(claude);
    let launch = sandbox
        .wait_for(|line| line.starts_with("launch:"))
        .trim_start_matches("launch:")
        .to_owned();
    sandbox.wait_for(|line| line == "trap-ready");
    let dir = sandbox.state.join("launches").join(&launch);
    private_file(&dir.join("session"), SESSION);

    let accepted = sandbox
        .command()
        .env("DUOLANE_LAUNCH", &launch)
        .args(["accounts", "switch", "--here", "backup"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(accepted.status.success());

    let output = tokio::task::spawn_blocking(move || claude.wait_with_output().unwrap())
        .await
        .unwrap();
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("session id is missing or invalid"));
    assert!(stderr.contains(&format!("duolane claude --resume {SESSION}")));
    assert!(!sandbox.config.join("claude-accounts/.selected").exists());
    assert!(!dir.exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn switch_session_data_preparation_failure_after_stop_keeps_selection_and_prints_resume() {
    let sandbox = sandbox().await;
    let target = sandbox.config.join("claude-accounts/backup");

    let hold_prefix = sandbox.path("hold");
    let mut claude = sandbox.command();
    claude
        .env("FAKE_HOLD_ON_TERM_FILE", &hold_prefix)
        .args(["claude"])
        .stderr(Stdio::piped());
    let (claude, _pty) = spawn_on_pty(claude);
    let launch = sandbox
        .wait_for(|line| line.starts_with("launch:"))
        .trim_start_matches("launch:")
        .to_owned();
    sandbox.wait_for(|line| line == "trap-ready");
    let dir = sandbox.state.join("launches").join(&launch);
    private_file(&dir.join("session"), SESSION);

    let accepted = sandbox
        .command()
        .env("DUOLANE_LAUNCH", &launch)
        .args(["accounts", "switch", "--here", "backup"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(accepted.status.success());

    let stopping_marker = PathBuf::from(format!("{}.stopping", hold_prefix.display()));
    wait_until(|| stopping_marker.exists(), "child entered stop phase");
    std::fs::write(target.join("plans"), b"not a directory").unwrap();
    std::fs::write(format!("{}.go", hold_prefix.display()), b"").unwrap();

    let output = tokio::task::spawn_blocking(move || claude.wait_with_output().unwrap())
        .await
        .unwrap();
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("could not prepare backup"));
    assert!(stderr.contains(&format!("duolane claude --resume {SESSION}")));
    assert!(!sandbox.config.join("claude-accounts/.selected").exists());
    assert_eq!(
        std::fs::read(target.join("plans")).unwrap(),
        b"not a directory"
    );
    assert!(!dir.exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn switch_acceptance_expiry_releases_profile_lock_and_shutdown_with_a_request_exits() {
    let sandbox = sandbox().await;
    let mut claude = sandbox.command();
    claude.args(["claude"]).stderr(Stdio::null());
    let (mut claude, _pty) = spawn_on_pty(claude);
    let launch = sandbox
        .wait_for(|line| line.starts_with("launch:"))
        .trim_start_matches("launch:")
        .to_owned();
    let dir = sandbox.state.join("launches").join(&launch);
    private_file(&dir.join("session"), SESSION);

    let first_id = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    private_file(
        &dir.join("request"),
        &format!("{{\"id\":\"{first_id}\",\"target\":\"backup\"}}"),
    );
    wait_until(
        || !dir.join("request").exists() && !dir.join("result").exists(),
        "acceptance expiry cleanup",
    );
    assert!(claude.try_wait().unwrap().is_none());
    assert!(!sandbox.config.join("claude-accounts/.selected").exists());

    let lock_path = sandbox
        .config
        .join("claude-accounts")
        .join(".profile-backup.lock");
    let lock = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&lock_path)
        .unwrap();
    rustix::fs::flock(&lock, rustix::fs::FlockOperation::NonBlockingLockExclusive).unwrap();
    drop(lock);

    let second_id = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    private_file(
        &dir.join("request"),
        &format!("{{\"id\":\"{second_id}\",\"target\":\"backup\"}}"),
    );
    unsafe {
        libc::kill(i32::try_from(claude.id()).unwrap(), libc::SIGTERM);
    }
    let status = tokio::task::spawn_blocking(move || claude.wait().unwrap())
        .await
        .unwrap();
    assert_eq!(status.signal(), Some(libc::SIGTERM));
    assert!(!sandbox.config.join("claude-accounts/.selected").exists());
    assert_eq!(
        sandbox
            .log()
            .lines()
            .filter(|line| line.starts_with("launch:"))
            .count(),
        1
    );
    assert!(!dir.exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn excluded_and_auth_children_remove_launch_env_and_suppress_non_interactive_notices() {
    let sandbox = sandbox().await;
    let inherited = "0123456789abcdef0123456789abcdef";

    let run_pty = |args: &[&str], extra_env: &[(&str, &str)]| {
        let _ = std::fs::remove_file(sandbox.path("log"));
        let mut command = sandbox.command();
        command
            .env("DUOLANE_LAUNCH", inherited)
            .env("FAKE_EXIT_IMMEDIATELY", "1")
            .args(args)
            .stderr(Stdio::piped());
        for (key, value) in extra_env {
            command.env(key, value);
        }
        let (child, _master) = spawn_on_pty(command);
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success());
        (
            sandbox.log(),
            String::from_utf8_lossy(&output.stderr).into_owned(),
        )
    };

    let (log, stderr) = run_pty(&["claude", "-p", "--future-unknown"], &[]);
    assert!(log.lines().any(|line| line == "launch:unset"));
    assert!(
        log.lines()
            .any(|line| line.starts_with("proxy:") && !line.contains('+'))
    );
    assert!(!stderr.contains("switching in place disabled"));
    assert!(!sandbox.state.join("launches").exists());

    let (log, stderr) = run_pty(&["claude", "doctor"], &[]);
    assert!(log.lines().any(|line| line == "launch:unset"));
    assert!(!stderr.contains("switching in place disabled"));
    assert!(!sandbox.state.join("launches").exists());

    let (log, stderr) = run_pty(&["claude", "--worktree=feat"], &[]);
    assert!(log.lines().any(|line| line == "launch:unset"));
    assert!(!stderr.contains("switching in place disabled"));
    assert!(!sandbox.state.join("launches").exists());

    private_file(
        &sandbox.config.join("claude-accounts/.selected"),
        "backup\n",
    );
    for worktree_args in [&["claude", "--worktree=feat"][..], &["claude", "-w"][..]] {
        let (log, stderr) = run_pty(worktree_args, &[]);
        assert!(log.lines().any(|line| line == "launch:unset"));
        assert!(
            log.lines()
                .any(|line| line == format!("arg:{}", worktree_args[1]))
        );
        assert!(!stderr.contains("switching in place disabled"));
        assert!(!sandbox.state.join("launches").exists());
    }
    let backup = sandbox.config.join("claude-accounts/backup");
    let canonical_claude = sandbox.path("home").canonicalize().unwrap().join(".claude");
    for item in ["projects", "file-history", "plans", "tasks", "paste-cache"] {
        assert_eq!(
            std::fs::read_link(backup.join(item)).unwrap(),
            canonical_claude.join(item)
        );
    }
    let _ = std::fs::remove_file(sandbox.config.join("claude-accounts/.selected"));

    let explicit_dir = sandbox.path("explicit-claude");
    std::fs::create_dir_all(&explicit_dir).unwrap();
    let (log, _) = run_pty(
        &["claude"],
        &[("CLAUDE_CONFIG_DIR", explicit_dir.to_str().unwrap())],
    );
    assert!(log.lines().any(|line| line == "launch:unset"));
    assert!(!sandbox.state.join("launches").exists());

    let (log, stderr) = run_pty(&["claude", "--future-unknown"], &[]);
    assert!(log.lines().any(|line| line == "launch:unset"));
    assert!(log.lines().any(|line| line == "arg:--future-unknown"));
    assert!(stderr.contains("switching in place disabled"));
    assert!(!sandbox.state.join("launches").exists());

    let _ = std::fs::remove_file(sandbox.path("log"));
    let (pty, slave) = Pty::open();
    let mut redirected = sandbox.command();
    redirected
        .env("DUOLANE_LAUNCH", inherited)
        .env("FAKE_EXIT_IMMEDIATELY", "1")
        .args(["claude", "--future-unknown"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    attach_controlling_terminal(&mut redirected, &slave, false);
    let child = redirected.spawn().unwrap();
    drop(slave);
    let output = child.wait_with_output().unwrap();
    drop(pty);
    assert!(output.status.success());
    assert!(sandbox.log().lines().any(|line| line == "launch:unset"));
    assert!(!String::from_utf8_lossy(&output.stdout).contains("\x1b[?25h"));
    assert!(!String::from_utf8_lossy(&output.stderr).contains("\x1b[?25h"));
    assert!(!String::from_utf8_lossy(&output.stderr).contains("switching in place disabled"));
    assert!(!sandbox.state.join("launches").exists());

    let _ = std::fs::remove_file(sandbox.path("log"));
    let auth_out = sandbox
        .command()
        .env("DUOLANE_LAUNCH", inherited)
        .args(["accounts", "list"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(auth_out.status.success());
    assert!(
        sandbox
            .log()
            .lines()
            .any(|line| line == "auth-launch:unset")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn switch_in_place_refuses_migration_conflicts_before_stopping_child_and_ordinary_launch_migrates_once()
 {
    let sandbox = sandbox().await;
    let home_claude = sandbox.path("home/.claude");
    std::fs::create_dir_all(home_claude.join("agents")).unwrap();
    std::fs::write(home_claude.join("settings.json"), b"{\"model\":\"opus\"}\n").unwrap();

    let backup = sandbox.config.join("claude-accounts/backup");
    std::fs::create_dir_all(backup.join("agents")).unwrap();
    std::fs::write(backup.join("agents/old.md"), b"old-agent").unwrap();
    std::fs::write(backup.join("settings.json"), b"{\"model\":\"old\"}\n").unwrap();

    let mut claude = sandbox.command();
    claude.args(["claude"]).stderr(Stdio::null());
    let (mut claude, _pty) = spawn_on_pty(claude);
    let launch = sandbox
        .wait_for(|line| line.starts_with("launch:"))
        .trim_start_matches("launch:")
        .to_owned();
    let dir = sandbox.state.join("launches").join(&launch);
    private_file(&dir.join("session"), SESSION);

    let refused = sandbox
        .command()
        .env("DUOLANE_LAUNCH", &launch)
        .args(["accounts", "switch", "--here", "backup"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(!refused.status.success());
    assert!(String::from_utf8_lossy(&refused.stderr).contains("migration"));
    assert!(claude.try_wait().unwrap().is_none());
    assert!(!sandbox.config.join("claude-accounts/.selected").exists());
    assert_eq!(
        std::fs::read(backup.join("settings.json")).unwrap(),
        b"{\"model\":\"old\"}\n"
    );

    unsafe {
        libc::kill(i32::try_from(claude.id()).unwrap(), libc::SIGTERM);
    }
    let _ = tokio::task::spawn_blocking(move || claude.wait().unwrap())
        .await
        .unwrap();

    private_file(
        &sandbox.config.join("claude-accounts/.selected"),
        "backup\n",
    );
    let mut migrate_cmd = sandbox.command();
    migrate_cmd
        .env("FAKE_EXIT_IMMEDIATELY", "1")
        .args(["claude"])
        .stderr(Stdio::piped());
    let (child, mut pty) = spawn_on_pty(migrate_cmd);
    pty.write(b"yes\n");
    let out = tokio::task::spawn_blocking(move || child.wait_with_output().unwrap())
        .await
        .unwrap();
    assert!(out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains(".duolane-config/backups"));
    assert!(!stderr.contains("old-agent"));
    assert!(
        std::fs::symlink_metadata(backup.join("agents"))
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(
        std::fs::read(backup.join("settings.json")).unwrap(),
        b"{\"model\":\"opus\"}\n"
    );
    assert_eq!(
        std::fs::read_dir(backup.join(".duolane-config/backups"))
            .unwrap()
            .count(),
        1
    );
    let canonical_claude = sandbox.path("home").canonicalize().unwrap().join(".claude");
    for item in ["projects", "file-history", "plans", "tasks", "paste-cache"] {
        assert_eq!(
            std::fs::read_link(backup.join(item)).unwrap(),
            canonical_claude.join(item)
        );
    }
    let _ = std::fs::remove_file(sandbox.config.join("claude-accounts/.selected"));
}

#[tokio::test(flavor = "multi_thread")]
async fn switch_in_place_to_default_with_saved_setup_disables_switching_and_cleans_registration() {
    let sandbox = sandbox().await;
    let password = std::fs::read_to_string(intercept_dir().join("proxy-password")).unwrap();
    let home_claude = sandbox.path("home/.claude");
    std::fs::create_dir_all(&home_claude).unwrap();
    let setup_json = serde_json::json!({
        "env": {
            "HTTPS_PROXY": format!("http://duolane:{password}@127.0.0.1:{}", sandbox.port),
            "https_proxy": format!("http://duolane:{password}@127.0.0.1:{}", sandbox.port),
            "NO_PROXY": "localhost,127.0.0.1,::1",
            "no_proxy": "localhost,127.0.0.1,::1"
        }
    });
    std::fs::write(home_claude.join("settings.json"), setup_json.to_string()).unwrap();
    private_file(
        &sandbox.config.join("claude-accounts/.selected"),
        "backup\n",
    );

    let mut claude = sandbox.command();
    claude.args(["claude"]).stderr(Stdio::piped());
    let (claude, _pty) = spawn_on_pty(claude);
    let launch = sandbox
        .wait_for(|line| line.starts_with("launch:"))
        .trim_start_matches("launch:")
        .to_owned();
    assert_ne!(launch, "unset");
    let dir = sandbox.state.join("launches").join(&launch);
    private_file(&dir.join("session"), SESSION);

    let switched = sandbox
        .command()
        .env("DUOLANE_LAUNCH", &launch)
        .args(["accounts", "switch", "--here", "default"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(switched.status.success());

    let out = tokio::task::spawn_blocking(move || claude.wait_with_output().unwrap())
        .await
        .unwrap();
    assert_eq!(out.status.code(), Some(7));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("duolane intercept cleanup"));
    assert!(!stderr.contains(&password));
    assert!(!dir.exists());

    let log = sandbox.log();
    let launches: Vec<&str> = log
        .lines()
        .filter(|line| line.starts_with("launch:"))
        .collect();
    assert_eq!(launches.len(), 2);
    assert_eq!(launches[1], "launch:unset");
    let proxies: Vec<&str> = log
        .lines()
        .filter(|line| line.starts_with("proxy:"))
        .collect();
    assert_eq!(proxies.len(), 2);
    assert!(proxies[0].contains(&format!("duolane.backup+{launch}:")));
    assert!(!proxies[1].contains('+'));
    let plugins: Vec<&str> = log
        .lines()
        .filter(|line| line.starts_with("plugins:"))
        .collect();
    assert!(plugins[0].ends_with("/.claude/plugins"));
    assert_eq!(plugins[1], "plugins:unset");
    assert!(proxies[1].contains("http://duolane:"));
    assert_eq!(
        std::fs::read_to_string(sandbox.config.join("claude-accounts/.selected")).unwrap(),
        "default\n"
    );
    let _ = std::fs::remove_file(sandbox.config.join("claude-accounts/.selected"));
}

#[tokio::test(flavor = "multi_thread")]
async fn switch_in_place_refuses_bad_kept_profile_settings_before_stopping_child() {
    let sandbox = sandbox().await;
    let backup = sandbox.config.join("claude-accounts/backup");
    std::fs::write(
        backup.join("settings.json"),
        b"{\"env\":{\"ANTHROPIC_BASE_URL\":\"\"}}\n",
    )
    .unwrap();

    let mut claude = sandbox.command();
    claude.args(["claude"]).stderr(Stdio::null());
    let (mut claude, _pty) = spawn_on_pty(claude);
    let launch = sandbox
        .wait_for(|line| line.starts_with("launch:"))
        .trim_start_matches("launch:")
        .to_owned();
    let dir = sandbox.state.join("launches").join(&launch);
    private_file(&dir.join("session"), SESSION);

    let refused_base_url = sandbox
        .command()
        .env("DUOLANE_LAUNCH", &launch)
        .args(["accounts", "switch", "--here", "backup"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(!refused_base_url.status.success());
    assert!(String::from_utf8_lossy(&refused_base_url.stderr).contains("ANTHROPIC_BASE_URL"));
    assert!(claude.try_wait().unwrap().is_none());
    assert!(!sandbox.config.join("claude-accounts/.selected").exists());

    std::fs::write(backup.join("settings.json"), b"{invalid-json").unwrap();
    let refused_invalid = sandbox
        .command()
        .env("DUOLANE_LAUNCH", &launch)
        .args(["accounts", "switch", "--here", "backup"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(!refused_invalid.status.success());
    assert!(claude.try_wait().unwrap().is_none());
    assert!(!sandbox.config.join("claude-accounts/.selected").exists());
    assert_eq!(
        sandbox
            .log()
            .lines()
            .filter(|line| line.starts_with("launch:"))
            .count(),
        1
    );

    unsafe {
        libc::kill(i32::try_from(claude.id()).unwrap(), libc::SIGTERM);
    }
    let _ = tokio::task::spawn_blocking(move || claude.wait().unwrap())
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn quota_hook_warns_a_session_near_its_limit_once_and_names_a_roomier_profile() {
    let sandbox = sandbox().await;
    let unsafe_profile = sandbox.config.join("claude-accounts/unsafe");
    std::fs::create_dir_all(&unsafe_profile).unwrap();
    std::fs::set_permissions(&unsafe_profile, std::fs::Permissions::from_mode(0o755)).unwrap();
    private_file(&unsafe_profile.join(".duolane-ready"), "ready\n");

    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    private_file(
        &sandbox.state.join("claude-usage.json"),
        &format!(
            r#"{{"profiles":{{"default":{{"five_hour":{{"used":0.91,"resets_at":{reset}}},"observed_at":{now}}},"backup":{{"five_hour":{{"used":0.1,"resets_at":{reset}}},"seven_day":{{"used":0.2}},"observed_at":{now}}}}}}}"#,
            reset = now + 3_600
        ),
    );
    let mut claude = sandbox.command();
    claude.arg("claude").stderr(Stdio::piped());
    let (mut claude, _master) = spawn_on_pty(claude);
    let launch = sandbox
        .wait_for(|line| line.starts_with("launch:"))
        .trim_start_matches("launch:")
        .to_owned();
    let launch_dir = sandbox.state.join("launches").join(&launch);
    let hook = |launch: Option<&str>, config_dir: Option<&str>| {
        let mut command = sandbox.command();
        if let Some(launch) = launch {
            command.env("DUOLANE_LAUNCH", launch);
        }
        if let Some(config_dir) = config_dir {
            command.env("CLAUDE_CONFIG_DIR", config_dir);
        }
        let mut child = command
            .args(["accounts", "quota-hook"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(br#"{"hook_event_name":"Stop"}"#)
            .unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success());
        assert_eq!(String::from_utf8(output.stderr).unwrap(), "");
        String::from_utf8(output.stdout).unwrap()
    };
    assert_eq!(hook(None, None), "");
    assert_eq!(
        hook(
            Some(&launch),
            Some(sandbox.path("other-config").to_str().unwrap())
        ),
        ""
    );
    let warned: serde_json::Value = serde_json::from_str(&hook(Some(&launch), None)).unwrap();
    assert_eq!(
        warned["systemMessage"],
        "Profile default is near its limit (5H 91%). Switch with: ! duolane accounts switch --here backup   (5H 10%, 7D 20%)"
    );
    assert!(launch_dir.join("quota-notice").is_file());
    assert_eq!(hook(Some(&launch), None), "");
    unsafe {
        libc::kill(i32::try_from(claude.id()).unwrap(), libc::SIGTERM);
    }
    let _ = tokio::task::spawn_blocking(move || claude.wait().unwrap())
        .await
        .unwrap();
    assert!(!launch_dir.exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn quota_hook_signal_during_account_checks_kills_children_silently_without_saving_state() {
    let sandbox = sandbox().await;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    private_file(
        &sandbox.state.join("claude-usage.json"),
        &format!(
            r#"{{"profiles":{{"default":{{"five_hour":{{"used":0.91,"resets_at":{reset}}},"observed_at":{now}}},"backup":{{"five_hour":{{"used":0.1,"resets_at":{reset}}},"seven_day":{{"used":0.2}},"observed_at":{now}}}}}}}"#,
            reset = now + 3_600
        ),
    );
    let mut claude = sandbox.command();
    claude.arg("claude").stderr(Stdio::piped());
    let (mut claude, _master) = spawn_on_pty(claude);
    let launch = sandbox
        .wait_for(|line| line.starts_with("launch:"))
        .trim_start_matches("launch:")
        .to_owned();
    let launch_dir = sandbox.state.join("launches").join(&launch);

    let hold_prefix = sandbox.path("auth-hold");
    let default_pids = PathBuf::from(format!("{}.default", hold_prefix.display()));
    let backup_pids = PathBuf::from(format!("{}.backup", hold_prefix.display()));

    let mut hook_cmd = sandbox.command();
    hook_cmd
        .env("DUOLANE_LAUNCH", &launch)
        .env("FAKE_AUTH_HOLD_PID_FILE", &hold_prefix)
        .args(["accounts", "quota-hook"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut hook_child = hook_cmd.spawn().unwrap();
    hook_child
        .stdin
        .take()
        .unwrap()
        .write_all(br#"{"hook_event_name":"Stop"}"#)
        .unwrap();

    wait_until(
        || default_pids.exists() && backup_pids.exists(),
        "fake claude auth status children started",
    );
    let mut direct_pids = Vec::new();
    let mut grandchild_pids = Vec::new();
    for file in [&default_pids, &backup_pids] {
        let mut tokens = std::fs::read_to_string(file)
            .unwrap()
            .split_whitespace()
            .map(|token| token.parse::<i32>().unwrap())
            .collect::<Vec<_>>()
            .into_iter();
        direct_pids.push(tokens.next().unwrap());
        grandchild_pids.push(tokens.next().unwrap());
    }
    assert_eq!(direct_pids.len(), 2);
    assert_eq!(grandchild_pids.len(), 2);

    unsafe {
        libc::kill(i32::try_from(hook_child.id()).unwrap(), libc::SIGTERM);
    }
    let output = tokio::task::spawn_blocking(move || hook_child.wait_with_output().unwrap())
        .await
        .unwrap();
    assert!(output.status.success());
    assert!(output.stdout.is_empty());
    assert!(output.stderr.is_empty());
    assert!(!launch_dir.join("quota-notice").exists());
    for pid in direct_pids {
        assert_eq!(unsafe { libc::kill(pid, 0) }, -1);
    }
    wait_until(
        || {
            grandchild_pids
                .iter()
                .all(|&pid| unsafe { libc::kill(pid, 0) } == -1)
        },
        "auth child process group killed",
    );

    let mut follow_up = sandbox.command();
    follow_up
        .env("DUOLANE_LAUNCH", &launch)
        .args(["accounts", "quota-hook"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut follow_child = follow_up.spawn().unwrap();
    follow_child
        .stdin
        .take()
        .unwrap()
        .write_all(br#"{"hook_event_name":"Stop"}"#)
        .unwrap();
    let follow_out = tokio::task::spawn_blocking(move || follow_child.wait_with_output().unwrap())
        .await
        .unwrap();
    assert!(follow_out.status.success());
    let warned: serde_json::Value = serde_json::from_slice(&follow_out.stdout).unwrap();
    assert_eq!(
        warned["systemMessage"],
        "Profile default is near its limit (5H 91%). Switch with: ! duolane accounts switch --here backup   (5H 10%, 7D 20%)"
    );

    unsafe {
        libc::kill(i32::try_from(claude.id()).unwrap(), libc::SIGTERM);
    }
    let _ = tokio::task::spawn_blocking(move || claude.wait().unwrap())
        .await
        .unwrap();
    assert!(!launch_dir.exists());
}
