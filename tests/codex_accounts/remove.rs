use super::hold::{hold, read_line};
use super::recorded_login::recorded;
use super::support::{Gate, busy, identity, wait_free};
use super::{FUTURE, Fixture, SECRET, chmod, login, private_dir, private_file};
use std::os::unix::fs::symlink;
use std::path::PathBuf;

fn auth() -> Vec<u8> {
    login("a@x.test", "one", FUTURE, SECRET)
}

fn alone() -> String {
    recorded(&[Some("one"), Some("a@x.test"), None])
}

fn confirmed<'a>(identity: &'a str, login: &'a str) -> [&'a str; 7] {
    [
        "remove",
        "work",
        "--yes",
        "--expect",
        identity,
        "--expect-login",
        login,
    ]
}

fn account(name: &str) -> (Fixture, PathBuf) {
    let fixture = Fixture::new();
    let home = fixture.account(name, Some(&auth()));
    fixture.fake();
    (fixture, home)
}

#[test]
fn remove_asks_first_and_signs_out_before_deleting() {
    let (fixture, home) = account("work");
    let mut tty = fixture.tty(&["remove", "work"], &[]);
    tty.wait_for("Type yes to confirm: ");
    tty.answer("no\n");
    let run = tty.finish();
    assert!(run.code == Some(0) && run.out == "Kept work.\n");
    assert!(home.join("auth.json").exists() && fixture.calls().is_empty());

    let mut tty = fixture.tty(&["remove", "work"], &[]);
    tty.wait_for("Type yes to confirm: ");
    tty.answer("yes\n");
    let run = tty.finish();
    assert!(run.code == Some(0) && run.out == "Removed work.\n");
    assert!(!home.exists() && fixture.calls() == ["logout"]);
}

#[test]
fn remove_refuses_default_and_an_unknown_account() {
    let (fixture, _) = account("work");
    let run = fixture.run_tty(&["remove", "default", "--yes"]);
    assert!(
        run.code == Some(1)
            && run.err == "default (~/.codex) belongs to Codex CLI and cannot be removed\n"
    );
    let run = fixture.run_tty(&["remove", "gone", "--yes"]);
    assert!(run.code == Some(1) && run.err == "unknown Codex account gone\n");
    let run = Fixture::new().run_tty(&["remove", "gone", "--yes"]);
    assert!(run.code == Some(1) && run.err == "unknown Codex account gone\n");
}

#[test]
fn remove_keeps_the_account_when_logout_fails() {
    let (fixture, home) = account("work");
    fixture.on("logout", "exit 1");
    fixture.selected(b"work\n");
    let run = fixture.run_tty(&["remove", "work", "--yes"]);
    assert!(run.code == Some(1) && run.err == "Codex logout failed; account kept\n");
    assert!(home.join(".duolane-ready").exists() && fixture.saved() == b"work\n");
}

#[test]
fn remove_deletes_a_home_of_another_mode_and_an_unregistered_one() {
    let (fixture, home) = account("work");
    std::fs::remove_file(home.join(".duolane-ready")).unwrap();
    chmod(&home, 0o755);
    let run = fixture.run_tty(&["remove", "work", "--yes"]);
    assert!(run.code == Some(0) && !home.exists());
    assert!(run.err.contains(&format!(
        "skipped codex logout because {home:?} is unsafe\n"
    )));
    assert!(fixture.calls().is_empty());

    let home = fixture.account("work", None);
    std::fs::remove_file(home.join("auth.json.duolane.lock")).unwrap();
    private_dir(&home.join("sessions"));
    private_file(&home.join("sessions/one"), b"");
    chmod(&home.join("sessions"), 0o500);
    chmod(&home, 0o500);
    let run = fixture.run_tty(&["remove", "work", "--yes"]);
    assert!(run.code == Some(0) && !home.exists() && !run.err.contains("skipped"));
}

#[test]
fn remove_needs_codex_only_to_sign_out() {
    let (fixture, home) = account("work");
    let empty = fixture.root.join("empty");
    private_dir(&empty);
    let env = [("PATH", empty.to_str().unwrap())];
    let run = fixture.tty(&["remove", "work", "--yes"], &env).finish();
    assert!(run.code == Some(1) && run.err.starts_with("cannot find codex;"));
    assert!(home.join("auth.json").exists());
    std::fs::remove_file(home.join("auth.json")).unwrap();
    let run = fixture.tty(&["remove", "work", "--yes"], &env).finish();
    assert!(run.code == Some(0) && !home.exists());
}

#[test]
fn remove_does_not_follow_links() {
    let (fixture, home) = account("work");
    let outside = fixture.root.join("outside");
    private_dir(&outside);
    private_file(&outside.join("keep"), b"keep");
    symlink(&outside, home.join("linked")).unwrap();
    let run = fixture.run_tty(&["remove", "work", "--yes"]);
    assert!(run.code == Some(0) && !home.exists());
    assert!(run.err.contains(&format!(
        "skipped codex logout because {:?} is unsafe\n",
        home.join("linked")
    )));
    assert!(fixture.calls().is_empty() && outside.join("keep").exists());

    private_file(&outside.join(".duolane-ready"), b"ready\n");
    fixture.selected(b"work\n");
    symlink(&outside, &home).unwrap();
    let run = fixture.run_tty(&["remove", "work", "--yes"]);
    assert!(run.code == Some(1) && outside.join("keep").exists());
    assert!(outside.join(".duolane-ready").exists() && fixture.saved() == b"work\n");
}

#[test]
fn remove_refuses_an_unsafe_selection_file_before_logout() {
    let (fixture, home) = account("work");
    fixture.selected(b"work\n");
    chmod(&fixture.store().join(".selected"), 0o644);
    let run = fixture.run_tty(&["remove", "work", "--yes"]);
    let hint = format!(
        "chmod -- 600 '{}'",
        fixture.store().join(".selected").display()
    );
    assert!(run.code == Some(1) && run.err.contains(&hint));
    assert!(fixture.calls().is_empty() && home.join("auth.json").exists());
}

#[test]
fn remove_resets_only_its_own_selection() {
    let (fixture, _) = account("work");
    for (saved, after, text) in [
        (&b"other\n"[..], &b"other\n"[..], ""),
        (b"Broken", b"Broken", ""),
        (b"work\n", b"default\n", "default is now selected.\n"),
    ] {
        fixture.account("work", Some(&auth()));
        fixture.selected(saved);
        let run = fixture.run_tty(&["remove", "work", "--yes"]);
        assert!(run.code == Some(0) && run.out == format!("Removed work.\n{text}"));
        assert!(fixture.saved() == after);
    }
}

#[test]
fn remove_checks_the_expected_identity() {
    let (fixture, home) = account("work");
    let run = fixture.run_tty(&confirmed("1:2:3:4", &alone()));
    assert!(run.code == Some(1));
    assert!(run.err == "account changed or identity unknown; reload and retry\n");
    assert!(home.join("auth.json").exists() && fixture.calls().is_empty());
    let current = identity(&home);
    let run = fixture.run_tty(&confirmed(&current, &alone()));
    assert!(run.code == Some(0) && !home.exists());
}

#[test]
fn remove_refuses_a_home_replaced_during_the_prompt() {
    let (fixture, home) = account("work");
    let mut tty = fixture.tty(&["remove", "work"], &[]);
    tty.wait_for("Type yes to confirm: ");
    std::fs::rename(&home, fixture.root.join("moved")).unwrap();
    fixture.account("work", Some(&auth()));
    tty.answer("yes\n");
    let run = tty.finish();
    assert!(run.code == Some(1));
    assert!(
        run.err
            .contains("account changed or identity unknown; reload and retry\n")
    );
    assert!(home.join(".duolane-ready").exists() && fixture.calls().is_empty());
}

#[test]
fn remove_refuses_a_directory_it_cannot_walk_and_changes_nothing() {
    let (fixture, home) = account("work");
    let closed = home.join("closed");
    private_dir(&closed);
    chmod(&closed, 0);
    let run = fixture.run_tty(&["remove", "work", "--yes"]);
    chmod(&closed, 0o700);
    assert!(run.code == Some(1) && run.err.contains("nothing changed"));
    let mut deep = closed;
    for _ in 0..128 {
        deep.push("d");
    }
    private_dir(&deep);
    let run = fixture.run_tty(&["remove", "work", "--yes"]);
    assert!(run.code == Some(1) && run.err.contains("nothing changed"));
    assert!(home.join("auth.json").exists() && fixture.calls().is_empty());
}

#[cfg(target_os = "macos")]
#[test]
fn remove_refuses_an_allowing_acl_before_logout() {
    let (fixture, home) = account("work");
    let status = std::process::Command::new("/bin/chmod")
        .args(["+a", "everyone allow read"])
        .arg(&home)
        .status()
        .unwrap();
    assert!(status.success());
    let run = fixture.run_tty(&["remove", "work", "--yes"]);
    assert!(run.code == Some(1) && run.err.contains("ACL"));
    assert!(fixture.calls().is_empty() && home.join("auth.json").exists());
    assert!(home.join(".duolane-ready").exists());
}

#[test]
fn a_gate_opens_on_a_line_while_the_writer_stays_open() {
    let fixture = Fixture::new();
    let gate = Gate::new(fixture.root.join("ready"));
    let mut writer = std::process::Command::new("/bin/sh")
        .args(["-c", "exec 3> \"$0\"; echo >&3; exec /bin/sleep 90"])
        .arg(fixture.root.join("ready"))
        .spawn()
        .unwrap();
    let arrived = gate.arrived();
    writer.kill().unwrap();
    writer.wait().unwrap();
    assert!(arrived);
}

#[test]
fn a_signal_during_logout_keeps_the_account_until_the_next_run() {
    let (fixture, home) = account("work");
    let gate = Gate::new(fixture.fake().join("ready"));
    fixture.on(
        "logout",
        &format!(
            "echo > \"$dir/ready\"; exec {} >/dev/null",
            hold("$dir/hold")
        ),
    );
    let tty = fixture.tty(&["remove", "work", "--yes"], &[]);
    gate.wait();
    tty.signal(libc::SIGINT);
    let run = tty.finish();
    assert!(run.code == Some(1) && run.err.ends_with("interrupted\n"));
    assert!(home.join(".duolane-ready").exists());
    fixture.on("logout", "");
    assert!(fixture.run_tty(&["remove", "work", "--yes"]).code == Some(0));
}

#[test]
fn a_public_login_file_skips_the_logout() {
    let (fixture, home) = account("work");
    chmod(&home.join("auth.json"), 0o644);
    let run = fixture.run_tty(&["remove", "work", "--yes"]);
    assert!(run.code == Some(0) && !home.exists() && fixture.calls().is_empty());
    assert!(run.err.contains(&format!(
        "skipped codex logout because {:?} is unsafe\n",
        home.join("auth.json")
    )));
}

#[test]
fn a_skipped_logout_has_its_own_exit_status_only_with_an_expected_identity() {
    for (entry, skipped) in [("auth.json", true), ("stray", true), ("none", false)] {
        for expected in [false, true] {
            let (fixture, home) = account("work");
            match entry {
                "auth.json" => chmod(&home.join(entry), 0o644),
                "stray" => std::os::unix::fs::symlink("/", home.join(entry)).unwrap(),
                _ => {}
            }
            let current = identity(&home);
            let recorded = if entry == "auth.json" {
                "unreadable".to_owned()
            } else {
                alone()
            };
            let run = if expected {
                fixture.run_tty(&confirmed(&current, &recorded))
            } else {
                fixture.run_tty(&["remove", "work", "--yes"])
            };
            let status = if skipped && expected { 3 } else { 0 };
            assert!(run.code == Some(status), "{entry} {expected}");
            assert!(!home.exists() && run.out == "Removed work.\n");
            assert!(run.err.contains("skipped codex logout") == skipped);
        }
    }
}

#[test]
fn the_remove_prompt_holds_no_lock() {
    let (fixture, home) = account("work");
    let mut tty = fixture.tty(&["remove", "work"], &[]);
    tty.wait_for("Type yes to confirm: ");
    for lock in [
        fixture.store().join(".account-work.lock"),
        fixture.store().join(".selector.lock"),
        home.join("auth.json.duolane.lock"),
    ] {
        assert!(!lock.exists() || !busy(&lock));
    }
    tty.answer("no\n");
    assert!(tty.finish().code == Some(0));
}

#[test]
fn a_killed_remove_leaves_both_locks_with_codex_logout() {
    let (fixture, home) = account("work");
    let locks = [
        fixture.store().join(".account-work.lock"),
        home.join("auth.json.duolane.lock"),
    ];
    let started = Gate::new(fixture.fake().join("ready"));
    let go = Gate::new(fixture.fake().join("go"));
    fixture.on(
        "logout",
        &format!("echo > \"$dir/ready\"; {}", read_line("$dir/go")),
    );
    let tty = fixture.tty(&["remove", "work", "--yes"], &[]);
    started.wait();
    tty.kill();
    assert!(locks.iter().all(|lock| busy(lock)));
    go.open();
    for lock in &locks {
        wait_free(lock);
    }
}

#[test]
fn a_killed_handoff_takes_every_codex_run_and_its_locks_along() {
    for (command, args) in [
        ("logout", &["remove", "work", "--yes"][..]),
        ("debug", &["login", "work"]),
    ] {
        let (fixture, home) = account("work");
        fixture.next_login(&auth());
        let started = Gate::new(fixture.fake().join("ready"));
        fixture.on(
            command,
            &format!("echo > \"$dir/ready\"; {}", read_line("$dir/hold")),
        );
        let tty = fixture.handed_off(args);
        started.wait();
        tty.kill_group();
        for lock in [
            fixture.store().join(".account-work.lock"),
            home.join("auth.json.duolane.lock"),
        ] {
            wait_free(&lock);
        }
    }
}

#[test]
fn the_remove_prompt_names_the_email_when_it_is_known() {
    let fixture = Fixture::new();
    let long = "a".repeat(80);
    let hostile = format!("\u{1b}\u{202e}{long}");
    fixture.account("work", Some(&login(&hostile, "one", FUTURE, SECRET)));
    fixture.account("none", None);
    let cut = "a".repeat(64);
    for (name, shown) in [("work", format!(" ({cut})")), ("none", String::new())] {
        let prompt = format!(
            "Sign out of ChatGPT account {name}{shown} and delete everything duolane saved for it? ~/.codex stays in place. Type yes to confirm: "
        );
        let mut tty = fixture.tty(&["remove", name], &[]);
        tty.wait_for("Type yes to confirm: ");
        tty.answer("no\n");
        let run = tty.finish();
        assert!(run.code == Some(0) && run.err.starts_with(&prompt));
    }
}
