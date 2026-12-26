#![cfg(any(target_os = "macos", target_os = "linux"))]

#[path = "support/hermetic.rs"]
mod hermetic;

#[path = "support/recorded_login.rs"]
mod recorded_login;

#[path = "codex_accounts/confirmed.rs"]
mod confirmed;
#[path = "support/fifos.rs"]
mod fifos;
#[path = "support/hold.rs"]
mod hold;
#[path = "codex_accounts/login.rs"]
mod login;
#[path = "codex_accounts/remove.rs"]
mod remove;
#[path = "codex_accounts/support.rs"]
mod support;

use assert_cmd::cargo::CommandCargoExt;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::{Value, json};
use std::fs::{File, Permissions};
use std::io::{BufRead, BufReader};
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

const PAST: u64 = 1_000_000_000;
const FUTURE: u64 = 4_000_000_000;
const SECRET: &str = "toy-refresh-secret";
const WATCHDOG: Duration = Duration::from_secs(60);

struct Fixture {
    _temp: tempfile::TempDir,
    root: PathBuf,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fifos::release(&self.root);
    }
}

struct Run {
    code: Option<i32>,
    out: String,
    err: String,
}

fn chmod(path: &Path, mode: u32) {
    std::fs::set_permissions(path, Permissions::from_mode(mode)).unwrap();
}

fn private_dir(path: &Path) {
    std::fs::create_dir_all(path).unwrap();
    chmod(path, 0o700);
}

fn private_file(path: &Path, bytes: &[u8]) {
    std::fs::write(path, bytes).unwrap();
    chmod(path, 0o600);
}

fn jwt(claims: Value) -> String {
    format!(
        "e30.{}.sig",
        URL_SAFE_NO_PAD.encode(serde_json::to_vec(&claims).unwrap())
    )
}

fn login(email: &str, account: &str, expires: u64, refresh: &str) -> Vec<u8> {
    serde_json::to_vec(&json!({"tokens": {
        "access_token": jwt(json!({"exp": expires})),
        "id_token": jwt(json!({"email": email, "chatgpt_account_id": account})),
        "refresh_token": refresh,
    }}))
    .unwrap()
}

fn row(marker: &str, name: &str, account: &str, state: &str) -> String {
    format!(" {marker} {name} {account} {state}")
}

fn squeeze(text: &str) -> Vec<String> {
    text.lines()
        .map(|line| {
            let marker = if line.starts_with(" ●") { "●" } else { " " };
            let words: Vec<&str> = line.split_whitespace().filter(|w| *w != "●").collect();
            format!(" {marker} {}", words.join(" "))
        })
        .collect()
}

impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        private_dir(&root.join("home"));
        private_dir(&root.join("config"));
        Self { _temp: temp, root }
    }

    fn home(&self) -> PathBuf {
        self.root.join("home")
    }

    fn config(&self) -> PathBuf {
        self.root.join("config")
    }

    fn store(&self) -> PathBuf {
        self.config().join("codex-accounts")
    }

    fn account(&self, name: &str, auth: Option<&[u8]>) -> PathBuf {
        private_dir(&self.store());
        let dir = self.store().join(name);
        private_dir(&dir);
        private_file(&dir.join(".duolane-ready"), b"ready\n");
        private_file(&dir.join("auth.json.duolane.lock"), b"");
        if let Some(auth) = auth {
            private_file(&dir.join("auth.json"), auth);
        }
        dir
    }

    fn selected(&self, value: &[u8]) {
        private_dir(&self.store());
        private_file(&self.store().join(".selected"), value);
    }

    fn saved(&self) -> Vec<u8> {
        std::fs::read(self.store().join(".selected")).unwrap_or_default()
    }

    fn command(&self, args: &[&str], env: &[(&str, &str)]) -> Command {
        let mut command = Command::cargo_bin("duolane").unwrap();
        command
            .args(args)
            .env_clear()
            .env("HOME", self.home())
            .env("DUOLANE_CONFIG_DIR", self.config())
            .env("DUOLANE_STATE_DIR", self.root.join("state"))
            .envs(env.iter().copied())
            .stdin(Stdio::null());
        command
    }

    fn run(&self, args: &[&str], env: &[(&str, &str)]) -> Run {
        let output = self.command(args, env).output().unwrap();
        let out = String::from_utf8(output.stdout).unwrap();
        let err = String::from_utf8(output.stderr).unwrap();
        assert!(!out.contains(SECRET) && !err.contains(SECRET));
        assert!(!out.contains("e30.") && !err.contains("e30."));
        Run {
            code: output.status.code(),
            out,
            err,
        }
    }

    fn accounts(&self, args: &[&str]) -> Run {
        self.run(&[&["codex", "accounts"], args].concat(), &[])
    }
}

fn exclusive(path: &Path) -> File {
    private_file(path, b"");
    let file = File::options().read(true).write(true).open(path).unwrap();
    file.try_lock().unwrap();
    file
}

#[test]
fn list_shows_each_login_state_in_name_order_and_changes_nothing() {
    let fixture = Fixture::new();
    private_dir(&fixture.home().join("real-codex"));
    std::fs::write(
        fixture.home().join("real-codex/target.json"),
        login("me@example.test", "acct-default", FUTURE, SECRET),
    )
    .unwrap();
    symlink("target.json", fixture.home().join("real-codex/auth.json")).unwrap();
    symlink("real-codex", fixture.home().join(".codex")).unwrap();
    fixture.account(
        "active",
        Some(&login("a@example.test", "one", FUTURE, SECRET)),
    );
    fixture.account(
        "busy",
        Some(&login("b@example.test", "two", FUTURE, SECRET)),
    );
    fixture.account("gone", Some(&login("c@example.test", "three", PAST, "")));
    fixture.account(
        "later",
        Some(&login("d@example.test", "four", PAST, SECRET)),
    );
    fixture.account("none", None);
    let unready = fixture.account("unready", Some(&login("e@x.test", "five", FUTURE, SECRET)));
    std::fs::remove_file(unready.join(".duolane-ready")).unwrap();
    let public = fixture.account("public", Some(&login("f@x.test", "six", FUTURE, SECRET)));
    chmod(&public.join("auth.json"), 0o644);
    fixture.account("broken", Some(b"{"));
    private_dir(&fixture.store().join("Not.A.Name"));
    fixture.selected(b"later\n");
    let _held = exclusive(&fixture.store().join(".account-busy.lock"));

    let run = fixture.accounts(&["list"]);

    assert!(run.code == Some(0) && run.err.is_empty());
    let expected = [
        row(" ", "NAME", "ACCOUNT", "LOGIN"),
        row(" ", "default", "me@example.test", "signed in"),
        row(" ", "active", "a@example.test", "signed in"),
        row(" ", "broken", "unknown", "file error"),
        row(" ", "busy", "unknown", "busy"),
        row(" ", "gone", "c@example.test", "expired"),
        row("●", "later", "d@example.test", "signed in (idle)"),
        row(" ", "none", "unknown", "not signed in"),
        row(" ", "public", "unknown", "file error"),
        row(" ", "unready", "e@x.test", "not signed in"),
    ];
    let lines = squeeze(&run.out);
    assert!(lines[..expected.len()] == expected);
    let named: Vec<bool> = ["broken: ", "public: "]
        .iter()
        .zip(run.out.lines().skip(expected.len()))
        .map(|(prefix, line)| line.starts_with(prefix))
        .collect();
    assert!(lines.len() == expected.len() + 2 && named == [true, true]);
    assert!(fixture.saved() == b"later\n");
    let mode = std::fs::metadata(public.join("auth.json")).unwrap();
    assert!(mode.permissions().mode() & 0o777 == 0o644);
    assert!(!unready.join(".duolane-ready").exists());
}

#[test]
fn list_marks_same_account_only_when_account_and_email_match() {
    let fixture = Fixture::new();
    for (name, email, account) in [
        ("first", "Same@example.test", "one"),
        ("second", "same@example.test", "one"),
        ("third", "other@example.test", "one"),
        ("zed", "same@example.test", "two"),
    ] {
        fixture.account(name, Some(&login(email, account, FUTURE, SECRET)));
    }
    let run = fixture.accounts(&["list"]);
    let noted: Vec<bool> = squeeze(&run.out)
        .iter()
        .skip(2)
        .map(|line| line.ends_with("same as first"))
        .collect();
    assert!(noted == [false, true, false, false]);
    assert!(run.out.matches("same as").count() == 1);
}

#[test]
fn use_saves_only_a_usable_account_and_repairs_an_invalid_selection() {
    let fixture = Fixture::new();
    let run = fixture.accounts(&["use", "default"]);
    assert!(run.code == Some(0) && run.out == "Codex requests now use default.\n");
    assert!(!fixture.store().exists());

    fixture.account("active", Some(&login("a@x.test", "one", FUTURE, SECRET)));
    fixture.account("later", Some(&login("b@x.test", "two", PAST, SECRET)));
    fixture.account("gone", Some(&login("c@x.test", "three", PAST, "")));
    fixture.account("none", None);
    fixture.selected(b"Broken");
    for name in ["active", "later", "default"] {
        let run = fixture.accounts(&["use", name]);
        assert!(run.code == Some(0));
        assert!(run.out == format!("Codex requests now use {name}.\n"));
        assert!(fixture.saved() == format!("{name}\n").into_bytes());
    }
    for name in ["gone", "none", "absent"] {
        let run = fixture.accounts(&["use", name]);
        assert!(run.code == Some(1) && run.out.is_empty());
        let reason = if name == "gone" {
            "login expired"
        } else {
            "is not signed in"
        };
        assert!(
            run.err
                == format!(
                    "Codex account {name} {reason}; run duolane codex accounts login {name}\n"
                )
        );
        assert!(fixture.saved() == b"default\n");
    }
    chmod(&fixture.store().join(".selected"), 0o644);
    let run = fixture.accounts(&["use", "active"]);
    assert!(run.code == Some(1) && run.err.contains(".selected"));
    let hint = format!(
        "chmod -- 600 '{}'",
        fixture.store().join(".selected").display()
    );
    assert!(run.err.contains(&hint));
    assert!(fixture.saved() == b"default\n");
}

#[test]
fn use_requires_the_file_lock_and_a_private_home() {
    let fixture = Fixture::new();
    let dir = fixture.account("work", Some(&login("a@x.test", "one", FUTURE, SECRET)));
    chmod(&dir, 0o755);
    let run = fixture.accounts(&["use", "work"]);
    let hint = format!("chmod -- 700 '{}'", dir.display());
    assert!(run.code == Some(1) && run.err.contains(&hint));
    chmod(&dir, 0o700);
    std::fs::remove_file(dir.join("auth.json.duolane.lock")).unwrap();
    let run = fixture.accounts(&["use", "work"]);
    assert!(run.code == Some(1) && run.err.contains("auth.json.duolane.lock"));
    assert!(!dir.join("auth.json.duolane.lock").exists());
    assert!(fixture.saved().is_empty());
}

#[test]
fn a_held_account_lock_makes_use_fail() {
    let fixture = Fixture::new();
    fixture.account("work", Some(&login("a@x.test", "one", FUTURE, SECRET)));
    let held = exclusive(&fixture.store().join(".account-work.lock"));
    let run = fixture.accounts(&["use", "work"]);
    assert!(run.code == Some(1));
    assert!(
        run.err
            == "another sign-in, removal, or token refresh is running for work; retry when it finishes\n"
    );
    drop(held);
    assert!(fixture.accounts(&["use", "work"]).code == Some(0));
}

#[test]
fn an_override_warns_and_an_empty_one_is_ignored() {
    let fixture = Fixture::new();
    fixture.account("work", Some(&login("a@x.test", "one", FUTURE, SECRET)));
    for variable in ["CODEX_HOME", "DUOLANE_CODEX_AUTH_FILE"] {
        let sentence = format!("{variable} is set, so duolane ignores the selected account");
        let env = [(variable, "/nonexistent")];
        let used = fixture.run(&["codex", "accounts", "use", "work"], &env);
        assert!(used.code == Some(0) && used.err == format!("warning: {sentence}\n"));
        let saved = format!(
            "Saved work; it takes effect when {variable} is no longer set for duolane serve.\n"
        );
        assert!(used.out == saved);
        let listed = fixture.run(&["codex", "accounts", "list"], &env);
        assert!(listed.code == Some(0) && listed.out.ends_with(&format!("{sentence}\n")));
        let env = [(variable, "")];
        let used = fixture.run(&["codex", "accounts", "use", "work"], &env);
        assert!(used.code == Some(0) && used.err.is_empty());
        let listed = fixture.run(&["codex", "accounts", "list"], &env);
        assert!(!listed.out.contains("is set"));
    }
}

#[test]
fn list_prints_a_selection_failure_after_its_rows_unless_overridden() {
    let fixture = Fixture::new();
    let invalid =
        "the saved Codex account selection is invalid; run duolane codex accounts use <name>";
    let missing = "Codex account gone is not signed in; run duolane codex accounts login gone";
    for (saved, text) in [(&b"work"[..], invalid), (b"gone\n", missing)] {
        fixture.selected(saved);
        let run = fixture.accounts(&["list"]);
        assert!(run.code == Some(0) && run.out.ends_with(&format!("{text}\n")));
        assert!(!run.out.contains('●'));
        let env = [("CODEX_HOME", "/nonexistent")];
        let run = fixture.run(&["codex", "accounts", "list"], &env);
        assert!(!run.out.contains(text));
    }
}

#[test]
fn an_unsafe_store_and_an_invalid_name_are_refused() {
    let fixture = Fixture::new();
    fixture.account("work", Some(&login("a@x.test", "one", FUTURE, SECRET)));
    chmod(&fixture.store(), 0o755);
    let run = fixture.accounts(&["use", "work"]);
    let hint = format!("chmod -- 700 '{}'", fixture.store().display());
    assert!(run.code == Some(1) && run.err.contains(&hint));
    let run = fixture.accounts(&["list"]);
    assert!(run.code == Some(0) && !run.out.contains("work "));
    assert!(run.out.contains(&hint));
    assert!(fixture.saved().is_empty());
    chmod(&fixture.store(), 0o700);
    let rule =
        "invalid account name: use 1 to 32 of a-z, 0-9, - and _, starting with a letter or digit";
    for name in ["../work", "Work", "_work"] {
        let run = fixture.accounts(&["use", name]);
        assert!(run.code == Some(2) && run.err.contains(rule));
    }
    assert!(fixture.accounts(&["use"]).code == Some(2));
}

#[test]
fn without_a_store_a_loose_config_directory_is_not_a_selection_failure() {
    let fixture = Fixture::new();
    chmod(&fixture.config(), 0o777);
    let status = fixture.run(&["codex", "auth", "status"], &[]);
    let used = fixture.accounts(&["use", "default"]);
    let listed = fixture.accounts(&["list"]);
    chmod(&fixture.config(), 0o700);
    assert!(status.out.starts_with("No Codex credentials"));
    assert!(used.code == Some(0));
    assert!(squeeze(&listed.out).len() == 2);
}

#[test]
fn auth_status_describes_the_selected_login() {
    let fixture = Fixture::new();
    let status = |env: &[(&str, &str)]| fixture.run(&["codex", "auth", "status"], env);
    let dir = fixture.account("work", Some(&login("a@x.test", "one", FUTURE, SECRET)));
    let auth = dir.join("auth.json");

    fixture.selected(b"work\n");
    let run = status(&[]);
    assert!(run.code == Some(0));
    assert!(run.out.starts_with("ChatGPT account: work\nAccount: one\n"));
    assert!(
        run.out
            .contains("/codex-accounts/work/auth.json (Codex CLI)\n")
    );

    let run = status(&[("CODEX_HOME", "/nonexistent")]);
    assert!(
        run.out
            .starts_with("ChatGPT account: work (ignored: CODEX_HOME is set)\n")
    );
    assert!(
        run.out
            .contains("Run `codex login` to create /nonexistent/auth.json")
    );

    std::fs::remove_file(&auth).unwrap();
    let run = status(&[]);
    assert!(run.code == Some(1));
    assert!(
        run.out
            .contains("Run `duolane codex accounts login work` to create ")
    );

    fixture.selected(b"gone\n");
    let run = status(&[]);
    let text = "Codex account gone is not signed in; run duolane codex accounts login gone";
    assert!(run.code == Some(1) && run.err.is_empty());
    assert!(run.out.matches(text).count() == 1);
    assert!(run.out.contains("API key: none\n") && run.out.contains("Order: "));
    assert!(!run.out.contains("Run `codex login`"));

    fixture.selected(b"bad");
    let run = status(&[("CODEX_HOME", "/nonexistent")]);
    assert!(run.out.starts_with("No Codex credentials"));
    assert!(!run.out.contains("selection is invalid"));
}

#[test]
fn auth_login_device_and_logout_print_the_default_or_override_path() {
    let fixture = Fixture::new();
    fixture.selected(b"work\n");
    let default = fixture.home().join(".codex/auth.json");
    for (env, path) in [
        (&[][..], default.to_str().unwrap()),
        (&[("CODEX_HOME", "")][..], default.to_str().unwrap()),
        (&[("CODEX_HOME", "/elsewhere")][..], "/elsewhere/auth.json"),
    ] {
        for command in ["login", "device"] {
            let run = fixture.run(&["codex", "auth", command], env);
            assert!(run.code == Some(2) && run.err.contains(path));
        }
        let run = fixture.run(&["codex", "auth", "logout"], env);
        assert!(run.code == Some(0) && run.out.contains(path));
    }
    let login = "For the selected account, run duolane codex accounts login work\n";
    let logout = "To sign out of the selected account and delete it, run duolane codex accounts remove work\n";
    let run = fixture.run(&["codex", "auth", "login"], &[]);
    assert!(run.err.ends_with(login));
    let run = fixture.run(&["codex", "auth", "logout"], &[]);
    assert!(run.out.ends_with(logout));
    for (saved, env) in [
        (&b"default\n"[..], &[][..]),
        (b"work\n", &[("CODEX_HOME", "/elsewhere")][..]),
    ] {
        fixture.selected(saved);
        let login = fixture.run(&["codex", "auth", "login"], env);
        let logout = fixture.run(&["codex", "auth", "logout"], env);
        assert!(!login.err.contains("codex accounts") && !logout.out.contains("codex accounts"));
    }
}

#[test]
fn serve_warns_about_a_selection_failure_and_starts() {
    let fixture = Fixture::new();
    fixture.selected(b"gone\n");
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
        .to_string();
    let mut child = fixture
        .command(&["serve", "--no-monitor", "--port", &port], &[])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let (send, lines) = std::sync::mpsc::channel();
    let streams: [Box<dyn std::io::Read + Send>; 2] = [
        Box::new(child.stdout.take().unwrap()),
        Box::new(child.stderr.take().unwrap()),
    ];
    for stream in streams {
        let send = send.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(stream).lines().map_while(Result::ok) {
                let _ = send.send(line);
            }
        });
    }
    let (mut warned, mut started) = (false, false);
    while !(warned && started) {
        let Ok(line) = lines.recv_timeout(WATCHDOG) else {
            break;
        };
        warned |= line
            == "warning: Codex account gone is not signed in; run duolane codex accounts login gone";
        started |= line.contains(&port);
    }
    let _ = child.kill();
    let _ = child.wait();
    assert!(warned && started);
}

#[test]
fn a_home_without_the_ready_marker_cannot_be_selected() {
    let fixture = Fixture::new();
    let dir = fixture.account("work", Some(&login("a@x.test", "one", FUTURE, SECRET)));
    std::fs::remove_file(dir.join(".duolane-ready")).unwrap();
    let text = "Codex account work is not signed in; run duolane codex accounts login work\n";
    let run = fixture.accounts(&["use", "work"]);
    assert!(run.code == Some(1) && run.err == text && fixture.saved().is_empty());
    fixture.selected(b"work\n");
    let run = fixture.run(&["codex", "auth", "status"], &[]);
    assert!(run.code == Some(1) && run.out.contains(text));
}

#[test]
fn account_text_is_filtered_and_cut() {
    let fixture = Fixture::new();
    let long = "a".repeat(80);
    let hostile = format!("\u{1b}\u{202e}{long}");
    fixture.account("work", Some(&login(&hostile, &hostile, FUTURE, SECRET)));
    fixture.selected(b"work\n");
    let listed = fixture.accounts(&["list"]);
    let status = fixture.run(&["codex", "auth", "status"], &[]);
    let cut = "a".repeat(64);
    for out in [&listed.out, &status.out] {
        assert!(!out.contains('\u{1b}') && !out.contains('\u{202e}'));
        assert!(out.contains(&cut) && !out.contains(&format!("{cut}a")));
    }
    assert!(status.out.contains(&format!("Account: {cut}\n")));
}

#[test]
fn a_selection_needs_a_valid_name_in_a_private_file() {
    let fixture = Fixture::new();
    fixture.account("work", Some(&login("a@x.test", "one", FUTURE, SECRET)));
    let commands = [
        &["codex", "accounts", "list"][..],
        &["codex", "auth", "status"],
    ];
    fixture.selected(b"Bad\x1b[2J\n");
    for command in commands {
        let run = fixture.run(command, &[]);
        assert!(
            run.out
                .contains("the saved Codex account selection is invalid")
        );
        assert!(!run.out.contains('\u{1b}') && !run.out.contains("[2J"));
    }
    fixture.selected(b"work\n");
    chmod(&fixture.store().join(".selected"), 0o644);
    let hint = format!(
        "chmod -- 600 '{}'",
        fixture.store().join(".selected").display()
    );
    for command in commands {
        let run = fixture.run(command, &[]);
        assert!(run.out.contains(&hint));
        assert!(!run.out.contains("ChatGPT account: work") && !run.out.contains('●'));
    }
}

#[test]
fn a_busy_selected_home_is_checked_for_its_marker_only() {
    let fixture = Fixture::new();
    let dir = fixture.account("work", Some(b"{"));
    fixture.selected(b"work\n");
    let _held = exclusive(&fixture.store().join(".account-work.lock"));
    let run = fixture.accounts(&["list"]);
    assert!(run.out.ends_with("busy\n"));
    std::fs::remove_file(dir.join(".duolane-ready")).unwrap();
    let run = fixture.accounts(&["list"]);
    assert!(
        run.out.ends_with(
            "Codex account work is not signed in; run duolane codex accounts login work\n"
        )
    );
}

fn listed_email(id_claims: Value, access_claims: Value) -> String {
    let fixture = Fixture::new();
    let auth = serde_json::to_vec(&json!({"tokens": {
        "access_token": jwt(access_claims),
        "id_token": jwt(id_claims),
        "refresh_token": SECRET,
    }}))
    .unwrap();
    fixture.account("work", Some(&auth));
    squeeze(&fixture.accounts(&["list"]).out)
        .pop()
        .unwrap_or_default()
}

#[test]
fn the_email_may_come_from_the_profile_claim() {
    let profile = json!({"https://api.openai.com/profile": {"email": "p@x.test"}});
    let line = listed_email(profile, json!({"exp": FUTURE}));
    assert!(line == row(" ", "work", "p@x.test", "signed in"));
}

#[test]
fn the_email_may_come_from_the_access_token() {
    let line = listed_email(json!({}), json!({"exp": FUTURE, "email": "t@x.test"}));
    assert!(line == row(" ", "work", "t@x.test", "signed in"));
}

#[test]
fn an_oversized_default_login_is_unsafe() {
    let fixture = Fixture::new();
    private_dir(&fixture.home().join(".codex"));
    let mut auth = login("me@x.test", "one", FUTURE, SECRET);
    auth.resize(256 * 1024 + 1, b' ');
    private_file(&fixture.home().join(".codex/auth.json"), &auth);
    let run = fixture.accounts(&["list"]);
    assert!(squeeze(&run.out)[1] == row("●", "default", "unknown", "file error"));
}

#[test]
fn list_names_every_file_error_once() {
    let fixture = Fixture::new();
    private_dir(&fixture.home().join(".codex"));
    private_file(&fixture.home().join(".codex/auth.json"), b"{");
    let broken = fixture.account("broken", Some(b"{"));
    let public = fixture.account("public", Some(&login("a@x.test", "one", FUTURE, SECRET)));
    chmod(&public.join("auth.json"), 0o644);
    fixture.account("linked", Some(&login("b@x.test", "two", FUTURE, SECRET)));
    symlink("elsewhere", fixture.store().join(".account-linked.lock")).unwrap();
    fixture.selected(b"broken\n");

    let run = fixture.accounts(&["list"]);

    for name in ["default", "broken", "public", "linked"] {
        let prefix = format!("{name}: ");
        let named = run.out.lines().filter(|line| line.starts_with(&prefix));
        assert!(named.count() == 1);
    }
    let invalid = format!("{:?} is not valid JSON", broken.join("auth.json"));
    assert!(run.out.matches(&invalid).count() == 1);
    let hint = format!("chmod -- 600 '{}'", public.join("auth.json").display());
    assert!(run.out.contains(&hint));
}

#[test]
fn a_chmod_hint_quotes_the_path_for_a_shell() {
    let fixture = Fixture::new();
    let config = fixture.root.join("it's here");
    let store = config.join("codex-accounts");
    private_dir(&config);
    private_dir(&store);
    chmod(&store, 0o755);
    let env = [("DUOLANE_CONFIG_DIR", config.to_str().unwrap())];
    let run = fixture.run(&["codex", "accounts", "list"], &env);
    let quoted = format!("'{}/it'\\''s here/codex-accounts'", fixture.root.display());
    assert!(run.out.contains(&format!("chmod -- 700 {quoted}")));
}

#[test]
fn use_default_warns_when_it_has_no_usable_login() {
    let fixture = Fixture::new();
    let used = || {
        let run = fixture.accounts(&["use", "default"]);
        assert!(run.code == Some(0) && run.out == "Codex requests now use default.\n");
        run.err
    };
    assert!(used() == "warning: default is not signed in; run codex login\n");
    private_dir(&fixture.home().join(".codex"));
    let path = fixture.home().join(".codex/auth.json");
    private_file(&path, &login("me@x.test", "one", PAST, ""));
    assert!(used() == "warning: default login expired; run codex login\n");
    private_file(&path, b"{");
    let broken = used();
    assert!(broken.starts_with("warning: cannot read ") && broken.contains("auth.json"));
    for expires in [FUTURE, PAST] {
        private_file(&path, &login("me@x.test", "one", expires, SECRET));
        assert!(used().is_empty());
    }
}

#[test]
fn a_chmod_hint_is_only_for_a_directory_or_a_single_link_file() {
    let fixture = Fixture::new();
    let listed = || fixture.accounts(&["list"]).out;
    private_dir(&fixture.config().join("codex-accounts"));
    let dir = fixture.account("work", None);
    std::fs::create_dir(dir.join("auth.json")).unwrap();
    let out = listed();
    assert!(out.contains("work: ") && !out.contains("chmod"));
    std::fs::remove_dir(dir.join("auth.json")).unwrap();
    private_file(&dir.join("auth.json"), b"{}");
    chmod(&dir.join("auth.json"), 0o644);
    std::fs::hard_link(dir.join("auth.json"), fixture.root.join("other-name")).unwrap();
    let out = listed();
    assert!(out.contains("work: ") && !out.contains("chmod"));

    std::fs::remove_dir_all(fixture.store()).unwrap();
    private_dir(&fixture.store());
    std::fs::write(fixture.store().join("work"), b"").unwrap();
    let run = fixture.accounts(&["use", "work"]);
    assert!(run.code == Some(1) && !run.err.contains("chmod"));
    std::fs::remove_dir_all(fixture.store()).unwrap();
    std::fs::write(fixture.store(), b"").unwrap();
    assert!(!listed().contains("chmod"));
}

#[test]
fn a_chmod_hint_is_left_out_for_a_path_with_hidden_characters() {
    let fixture = Fixture::new();
    for hidden in ['\u{1b}', '\n', '\u{202e}', '\u{200b}'] {
        let config = fixture.root.join(format!("a{hidden}b"));
        let store = config.join("codex-accounts");
        private_dir(&config);
        private_dir(&store);
        chmod(&store, 0o755);
        let env = [("DUOLANE_CONFIG_DIR", config.to_str().unwrap())];
        let run = fixture.run(&["codex", "accounts", "list"], &env);
        assert!(run.out.contains("unsafe directory permissions") && !run.out.contains("chmod"));
    }
}

#[test]
fn a_home_with_a_missing_or_unsafe_file_lock_reads_file_error() {
    let fixture = Fixture::new();
    let lost = fixture.account("lost", Some(&login("a@x.test", "one", FUTURE, SECRET)));
    std::fs::remove_file(lost.join("auth.json.duolane.lock")).unwrap();
    let open = fixture.account("open", Some(&login("b@x.test", "two", FUTURE, SECRET)));
    chmod(&open.join("auth.json.duolane.lock"), 0o644);
    let run = fixture.accounts(&["list"]);
    let lines = squeeze(&run.out);
    assert!(lines[2] == row(" ", "lost", "a@x.test", "file error"));
    assert!(lines[3] == row(" ", "open", "b@x.test", "file error"));
    let failed: Vec<&str> = run.out.lines().skip(4).collect();
    assert!(failed.len() == 2);
    assert!(failed[0].starts_with("lost: ") && failed[0].ends_with("the lock file is missing"));
    let hint = format!(
        "chmod -- 600 '{}'",
        open.join("auth.json.duolane.lock").display()
    );
    assert!(failed[1].starts_with("open: ") && failed[1].contains(&hint));
}

#[test]
fn use_default_under_codex_home_says_to_unset_it() {
    let fixture = Fixture::new();
    let env = [("CODEX_HOME", "/nonexistent")];
    let used = || {
        fixture
            .run(&["codex", "accounts", "use", "default"], &env)
            .err
    };
    let next = "unset CODEX_HOME, then run codex login\n";
    assert!(used().ends_with(&format!("warning: default is not signed in; {next}")));
    private_dir(&fixture.home().join(".codex"));
    let auth = login("me@x.test", "one", PAST, "");
    private_file(&fixture.home().join(".codex/auth.json"), &auth);
    assert!(used().ends_with(&format!("warning: default login expired; {next}")));
}
