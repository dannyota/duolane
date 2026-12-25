use super::hold::{hold, read_line};
use super::support::{Gate, busy, gone, identity, pty, wait_free};
use super::{FUTURE, Fixture, Run, SECRET, WATCHDOG, chmod, login, private_dir, private_file};
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Instant;

const CONFIG: &str = "cli_auth_credentials_store = \"file\"\n";

fn fixture(email: &str, account: &str) -> Fixture {
    let fixture = Fixture::new();
    fixture.next_login(&login(email, account, FUTURE, SECRET));
    fixture
}

fn mode(path: &Path) -> u32 {
    std::fs::metadata(path).unwrap().permissions().mode() & 0o7777
}

fn ready(fixture: &Fixture, name: &str) -> bool {
    fixture.store().join(name).join(".duolane-ready").exists()
}

fn not_saved(run: &Run, home: &Path) {
    assert!(run.code == Some(1) && run.out.is_empty());
    assert!(
        run.err
            == format!(
                "Codex CLI did not save a private ChatGPT login in {home:?}; the account was not registered\n"
            )
    );
}

#[test]
fn login_creates_a_private_home_and_registers_it_last() {
    let fixture = fixture("a@x.test", "one");
    let marker = "[ ! -e .duolane-ready ] && [ ! -e \"$dir/early\" ] || : > \"$dir/early\"";
    fixture.on("login", marker);
    fixture.on("debug", marker);

    let run = fixture.run_tty(&["login", "work"]);

    assert!(run.code == Some(0));
    assert!(run.out.starts_with("Signed in to work as a@x.test.\n"));
    assert!(
        run.out
            .contains("Run `duolane codex accounts use work` to select it.\n")
    );
    assert!(
        run.out
            .contains("work uses the built-in models until Codex CLI writes a model list.\n")
    );
    assert!(fixture.calls() == ["login", "debug models"]);
    assert!(!fixture.fake().join("early").exists());
    let home = fixture.store().join("work");
    assert!(mode(&fixture.store()) == 0o700 && mode(&home) == 0o700);
    assert!(mode(&home.join("auth.json")) == 0o600);
    assert!(std::fs::read(home.join(".duolane-ready")).unwrap() == b"ready\n");
    for command in ["login", "debug"] {
        let seen = std::fs::read_to_string(fixture.fake().join(format!("config.{command}")));
        assert!(seen.unwrap() == CONFIG);
    }
}

#[test]
fn codex_runs_in_the_home_with_a_stripped_environment() {
    let fixture = fixture("a@x.test", "one");
    let env = [
        ("CODEX_SQLITE_HOME", "/elsewhere"),
        ("CODEX_CA_CERTIFICATE", "/toy/ca.pem"),
        ("OPENAI_API_KEY", "toy-key"),
        ("DUOLANE_CODEX_AUTH_FILE", "/elsewhere/auth.json"),
        ("KEPT", "yes"),
    ];

    let run = fixture.tty(&["login", "work"], &env).finish();

    assert!(run.code == Some(0));
    assert!(run.err.contains(
        "warning: DUOLANE_CODEX_AUTH_FILE is set, so duolane ignores the selected account\n"
    ));
    let read = |name: &str| std::fs::read_to_string(fixture.fake().join(name)).unwrap();
    let home = fixture.store().join("work");
    let mut names: Vec<String> = read("env")
        .lines()
        .filter(|line| {
            ["CODEX_", "OPENAI_", "DUOLANE_", "KEPT"]
                .iter()
                .any(|prefix| line.starts_with(prefix))
        })
        .map(str::to_owned)
        .collect();
    names.sort();
    assert!(
        names
            == [
                "CODEX_CA_CERTIFICATE=/toy/ca.pem".to_owned(),
                format!("CODEX_HOME={}", home.display()),
                "KEPT=yes".to_owned(),
            ]
    );
    assert!(read("pwd") == format!("{}\n", home.display()));
    assert!(read("umask").trim().ends_with("077"));
}

#[test]
fn login_without_codex_or_for_default_changes_nothing() {
    let fixture = fixture("a@x.test", "one");
    let empty = fixture.root.join("empty");
    private_dir(&empty);
    let env = [("PATH", empty.to_str().unwrap())];
    let run = fixture.tty(&["login", "work"], &env).finish();
    assert!(run.code == Some(1));
    assert!(run.err == "cannot find codex; install Codex CLI or put it on PATH\n");
    let run = fixture.run_tty(&["login", "default"]);
    assert!(run.code == Some(1));
    assert!(run.err == "the default login belongs to Codex CLI; run codex login\n");
    assert!(!fixture.store().exists() && fixture.calls().is_empty());
}

#[test]
fn login_again_signs_out_first_and_a_failure_leaves_the_account_signed_out() {
    let fixture = fixture("a@x.test", "one");
    let home = fixture.account("work", Some(&login("old@x.test", "one", FUTURE, SECRET)));
    for name in ["models_cache.json", "auth.json.lock", "auth.lock"] {
        private_file(&home.join(name), b"{}");
    }
    let lock = std::fs::metadata(home.join("auth.json.duolane.lock"))
        .unwrap()
        .ino();
    fixture.selected(b"work\n");
    fixture.on("logout", "exit 1");
    fixture.on("login", "ls > \"$dir/left\"; rm auth.json; exit 1");

    let run = fixture.run_tty(&["login", "work"]);

    assert!(run.code == Some(1) && run.err.ends_with("Codex login failed\n"));
    assert!(run.err.contains(
        "warning: work is selected, so Codex requests fail until the sign-in finishes\n"
    ));
    assert!(fixture.calls() == ["logout", "login"]);
    let left = std::fs::read_to_string(fixture.fake().join("left")).unwrap();
    let left: Vec<&str> = left.lines().collect();
    assert!(left.contains(&"auth.json.duolane.lock"));
    for name in ["models_cache.json", "auth.json.lock", "auth.lock"] {
        assert!(!left.contains(&name));
    }
    assert!(!ready(&fixture, "work") && !home.join("auth.json").exists());
    let after = std::fs::metadata(home.join("auth.json.duolane.lock")).unwrap();
    assert!(after.ino() == lock);
}

#[test]
fn login_runs_no_logout_without_a_login_file() {
    let fixture = fixture("a@x.test", "one");
    fixture.account("work", None);
    assert!(fixture.run_tty(&["login", "work"]).code == Some(0));
    assert!(fixture.calls() == ["login", "debug models"]);
}

#[test]
fn login_does_not_register_a_missing_public_or_tokenless_login() {
    for script in [
        "rm auth.json",
        "chmod 644 auth.json",
        "echo '{\"tokens\":{\"access_token\":\"toy\"}}' > auth.json",
    ] {
        let fixture = fixture("a@x.test", "one");
        fixture.on("login", script);
        let run = fixture.run_tty(&["login", "work"]);
        not_saved(&run, &fixture.store().join("work"));
        assert!(!ready(&fixture, "work") && fixture.calls() == ["login"]);
    }
}

#[test]
fn login_does_not_register_a_replaced_home() {
    let fixture = fixture("a@x.test", "one");
    fixture.on(
        "login",
        "mv ../work ../moved && mkdir -m 700 ../work && cp -p auth.json ../work/",
    );
    let run = fixture.run_tty(&["login", "work"]);
    not_saved(&run, &fixture.store().join("work"));
    assert!(!ready(&fixture, "work"));
}

#[test]
fn a_failing_model_list_does_not_stop_login() {
    let fixture = fixture("a@x.test", "one");
    fixture.on("debug", "exit 7");
    let run = fixture.run_tty(&["login", "work"]);
    assert!(run.code == Some(0) && ready(&fixture, "work"));
}

#[test]
fn background_codex_runs_get_no_input_and_show_no_output() {
    let fixture = fixture("a@x.test", "one");
    fixture.account("work", Some(&login("a@x.test", "one", FUTURE, SECRET)));
    let script = "[ ! -t 0 ] || : > \"$dir/input\"; echo e30.leak; echo e30.leak >&2";
    fixture.on("logout", script);
    fixture.on("debug", script);
    assert!(fixture.run_tty(&["login", "work"]).code == Some(0));
    assert!(fixture.calls() == ["logout", "login", "debug models"]);
    assert!(!fixture.fake().join("input").exists());
}

#[test]
fn login_reports_the_email_the_twin_and_the_model_list() {
    let fixture = fixture("", "one");
    fixture.on("debug", "echo '{}' > models_cache.json");
    let run = fixture.run_tty(&["login", "work"]);
    assert!(run.out.starts_with("Signed in to work.\n"));
    assert!(!run.out.contains("built-in models"));
    fixture.next_login(&login("a@x.test", "one", FUTURE, SECRET));
    assert!(fixture.run_tty(&["login", "first"]).code == Some(0));
    let run = fixture.run_tty(&["login", "work"]);
    assert!(
        run.err
            .contains("warning: work is the same ChatGPT account as first. To add another account, run duolane codex accounts login work again and open its sign-in link in a private browser window.\n")
    );
    assert!(!run.out.contains("to select it"));
    fixture.next_login(&login("b@x.test", "two", FUTURE, SECRET));
    fixture.selected(b"work\n");
    let run = fixture.run_tty(&["login", "work"]);
    assert!(!run.err.contains("same account") && !run.out.contains("to select it"));
}

#[test]
fn a_signal_during_login_stops_codex_and_registers_nothing() {
    for command in ["login", "debug"] {
        let fixture = fixture("a@x.test", "one");
        let gate = Gate::new(fixture.fake().join("ready"));
        fixture.on(
            command,
            &format!(
                "echo $$ > \"$dir/pid\"; echo > \"$dir/ready\"; exec {} >/dev/null",
                hold("$dir/hold")
            ),
        );
        let tty = fixture.tty(&["login", "work"], &[]);
        gate.wait();
        tty.signal(libc::SIGTERM);
        let run = tty.finish();
        assert!(run.code == Some(1) && run.err.ends_with("interrupted\n"));
        assert!(!ready(&fixture, "work") && gone(&fixture.fake().join("pid")));
        assert!(!busy(&fixture.store().join(".account-work.lock")));
        fixture.on(command, "");
        assert!(fixture.run_tty(&["login", "work"]).code == Some(0));
    }
}

#[test]
fn login_holds_both_locks_and_a_killed_duolane_leaves_them_with_codex() {
    let fixture = fixture("a@x.test", "one");
    let home = fixture.account("work", None);
    let locks: [PathBuf; 2] = [
        fixture.store().join(".account-work.lock"),
        home.join("auth.json.duolane.lock"),
    ];
    let started = Gate::new(fixture.fake().join("ready"));
    let go = Gate::new(fixture.fake().join("go"));
    fixture.on(
        "login",
        &format!("echo > \"$dir/ready\"; {}", read_line("$dir/go")),
    );
    let tty = fixture.tty(&["login", "work"], &[]);
    started.wait();

    let busy_text =
        "another sign-in, removal, or token refresh is running for work; retry when it finishes\n";
    let used = fixture.accounts(&["use", "work"]);
    assert!(used.code == Some(1) && used.err == busy_text);
    let listed = fixture.accounts(&["list"]);
    assert!(super::squeeze(&listed.out).contains(&super::row(" ", "work", "unknown", "busy")));
    assert!(locks.iter().all(|lock| busy(lock)));
    tty.kill();
    assert!(locks.iter().all(|lock| busy(lock)));
    go.open();
    for lock in &locks {
        wait_free(lock);
    }
}

#[test]
fn login_releases_locks_that_a_descendant_still_holds() {
    let fixture = fixture("a@x.test", "one");
    let go = Gate::new(fixture.fake().join("go"));
    fixture.on(
        "login",
        &format!("({}) >/dev/null 2>&1 </dev/null &", read_line("$dir/go")),
    );
    let run = fixture.run_tty(&["login", "work"]);
    assert!(run.code == Some(0));
    assert!(!busy(&fixture.store().join(".account-work.lock")));
    assert!(!busy(&fixture.store().join("work/auth.json.duolane.lock")));
    go.open();
}

#[test]
fn login_honors_the_expected_identity_and_absence() {
    let fixture = fixture("a@x.test", "one");
    let refused = "account changed or identity unknown; reload and retry\n";
    let run = fixture.run_tty(&["login", "work", "--expect", "1:2:3:4"]);
    assert!(run.code == Some(1) && run.err == refused);
    assert!(!fixture.store().join("work").exists());
    assert!(fixture.run_tty(&["login", "work", "--expect-absent"]).code == Some(0));
    for args in [
        &["login", "work", "--expect-absent"][..],
        &["login", "work", "--expect", "1:2:3:4"],
    ] {
        let run = fixture.run_tty(args);
        assert!(run.code == Some(1) && run.err == refused);
        assert!(ready(&fixture, "work"));
    }
    let identity = identity(&fixture.store().join("work"));
    let run = fixture.run_tty(&["login", "work", "--expect", &identity]);
    assert!(run.code == Some(0));
}

#[test]
fn login_refuses_a_link_in_the_home_before_changing_anything() {
    let fixture = fixture("a@x.test", "one");
    let outside = fixture.root.join("outside");
    private_file(&outside, b"keep");
    let home = fixture.account("work", None);
    for (name, hard) in [("auth.json", false), ("stray", false), ("stray", true)] {
        let link = home.join(name);
        if hard {
            std::fs::hard_link(&outside, &link).unwrap();
        } else {
            symlink(&outside, &link).unwrap();
        }
        let run = fixture.run_tty(&["login", "work"]);
        assert!(run.code == Some(1) && run.err.contains(&format!("{link:?}")));
        assert!(fixture.calls().is_empty() && ready(&fixture, "work"));
        assert!(!home.join("config.toml").exists());
        assert!(std::fs::read(&outside).unwrap() == b"keep");
        std::fs::remove_file(&link).unwrap();
    }
    private_dir(&home.join("tmp"));
    symlink(&outside, home.join("tmp/codex")).unwrap();
    assert!(fixture.run_tty(&["login", "work"]).code == Some(0));
}

#[test]
fn login_and_remove_need_a_terminal_on_both_ends() {
    let fixture = fixture("a@x.test", "one");
    let home = fixture.account("work", Some(&login("a@x.test", "one", FUTURE, SECRET)));
    let path = format!("{}:/usr/bin:/bin", fixture.fake().display());
    let (_master, slave) = pty();
    for args in [
        &["login", "work"][..],
        &["login", "new"],
        &["remove", "work"],
        &["remove", "work", "--yes"],
    ] {
        for (input, errors) in [(false, false), (true, false), (false, true)] {
            let mut command = fixture.command(&[&["codex", "accounts"], args].concat(), &[]);
            command.env("PATH", &path);
            if input {
                command.stdin(Stdio::from(slave.try_clone().unwrap()));
            }
            command.stdout(Stdio::piped()).stderr(if errors {
                Stdio::from(slave.try_clone().unwrap())
            } else {
                Stdio::piped()
            });
            let output = command.spawn().unwrap().wait_with_output().unwrap();
            assert!(output.status.code() == Some(1) && output.stdout.is_empty());
            let text = String::from_utf8_lossy(&output.stderr);
            assert!(
                errors || text.contains("needs a terminal on standard input and standard error")
            );
        }
    }
    assert!(fixture.calls().is_empty() && home.join("auth.json").exists());
    assert!(ready(&fixture, "work") && !fixture.store().join("new").exists());
    assert!(!fixture.store().join(".account-work.lock").exists());
}

#[test]
fn a_descendant_of_a_stopped_codex_keeps_the_locks() {
    let fixture = fixture("a@x.test", "one");
    let started = Gate::new(fixture.fake().join("ready"));
    let go = Gate::new(fixture.fake().join("go"));
    fixture.on(
        "login",
        &format!(
            "(trap '' TERM; {}) >/dev/null 2>&1 </dev/null & echo > \"$dir/ready\"; exec {} >/dev/null",
            read_line("$dir/go"),
            hold("$dir/hold")
        ),
    );
    let tty = fixture.tty(&["login", "work"], &[]);
    started.wait();
    tty.signal(libc::SIGTERM);
    let run = tty.finish();
    assert!(run.code == Some(1) && run.err.ends_with("interrupted\n"));
    let locks = [
        fixture.store().join(".account-work.lock"),
        fixture.store().join("work/auth.json.duolane.lock"),
    ];
    assert!(locks.iter().all(|lock| busy(lock)));
    go.open();
    for lock in &locks {
        wait_free(lock);
    }
}

#[test]
fn a_codex_that_cannot_start_fails_login_and_remove_with_their_texts() {
    let fixture = fixture("a@x.test", "one");
    super::private_file(&fixture.fake().join("codex"), b"#!/nonexistent\n");
    chmod(&fixture.fake().join("codex"), 0o700);
    fixture.account("work", Some(&login("a@x.test", "one", FUTURE, SECRET)));
    let run = fixture.run_tty(&["remove", "work", "--yes"]);
    assert!(run.code == Some(1));
    assert!(
        run.err
            .starts_with("Codex logout failed; account kept: No such file")
    );
    let run = fixture.run_tty(&["login", "work"]);
    assert!(run.code == Some(1));
    assert!(run.err.starts_with("Codex login failed: No such file"));
}

#[test]
fn the_entry_check_runs_again_before_each_codex_run() {
    let fixture = fixture("a@x.test", "one");
    let home = fixture.account("work", Some(&login("a@x.test", "one", FUTURE, SECRET)));
    fixture.on("logout", "ln -s \"$dir\" stray");
    let run = fixture.run_tty(&["login", "work"]);
    assert!(run.code == Some(1) && run.err.contains(&format!("{:?}", home.join("stray"))));
    assert!(fixture.calls() == ["logout"]);
}

#[test]
fn a_lock_wait_is_announced_once() {
    let fixture = fixture("a@x.test", "one");
    let home = fixture.account("work", None);
    let notice = "waiting for another sign-in, removal, or token refresh of work\n";
    for args in [&["login", "work"][..], &["remove", "work", "--yes"]] {
        let [first, second] = [
            fixture.store().join(".account-work.lock"),
            home.join("auth.json.duolane.lock"),
        ]
        .map(|path| super::exclusive(&path));
        let mut tty = fixture.tty(args, &[]);
        tty.wait_for("token refresh of work");
        drop(first);
        let taken = super::row(" ", "work", "unknown", "busy");
        let deadline = Instant::now() + WATCHDOG;
        while !super::squeeze(&fixture.accounts(&["list"]).out).contains(&taken) {
            assert!(Instant::now() < deadline);
        }
        drop(second);
        let run = tty.finish();
        assert!(run.code == Some(0) && run.err.matches(notice).count() == 1);
    }
}
