use super::recorded_login::recorded;
use super::support::identity;
use super::{FUTURE, Fixture, SECRET, login, private_file};
use std::path::{Path, PathBuf};

const REFUSED: &str = "account changed or identity unknown; reload and retry\n";

fn alice() -> Vec<u8> {
    login("Alice@x.test", "one", FUTURE, SECRET)
}

fn bob() -> Vec<u8> {
    login("bob@x.test", "two", FUTURE, SECRET)
}

fn digest(account: &str, email: &str) -> String {
    recorded(&[Some(account), Some(email), None])
}

fn account(auth: Option<&[u8]>) -> (Fixture, PathBuf) {
    let fixture = Fixture::new();
    let home = fixture.account("work", auth);
    fixture.next_login(&bob());
    (fixture, home)
}

fn args<'a>(command: &'a str, home: &'a str, login: &'a str) -> Vec<&'a str> {
    let mut args = vec![command, "work", "--expect", home, "--expect-login", login];
    if command == "remove" {
        args.push("--yes");
    }
    args
}

fn holds(home: &Path, auth: &[u8]) -> bool {
    std::fs::read(home.join("auth.json")).is_ok_and(|saved| saved == auth)
}

#[test]
fn a_login_signed_in_while_the_command_waits_is_kept() {
    for command in ["login", "remove"] {
        for confirmed in [digest("one", "alice@x.test"), "absent".to_owned()] {
            let (fixture, home) = account(Some(&alice()));
            let expected = identity(&home);
            fixture.on("login", "echo sign-in started >&2; read line");
            let mut other = fixture.tty(&["login", "work"], &[]);
            other.wait_for("sign-in started");
            let mut waiting = fixture.tty(&args(command, &expected, &confirmed), &[]);
            waiting.wait_for("waiting for another sign-in");
            other.answer("done\n");
            assert!(other.finish().code == Some(0));
            let run = waiting.finish();
            assert!(run.code == Some(1) && run.err.ends_with(REFUSED));
            assert!(fixture.calls() == ["logout", "login", "debug models"]);
            assert!(holds(&home, &bob()) && home.join(".duolane-ready").exists());
        }
    }
}

#[test]
fn the_confirmed_login_or_its_absence_is_acted_on() {
    let present = digest("one", "alice@x.test");
    for command in ["login", "remove"] {
        for (auth, confirmed, other) in [
            (Some(alice()), present.as_str(), "absent"),
            (None, "absent", present.as_str()),
            (Some(b"{".to_vec()), "unreadable", "absent"),
        ] {
            let (fixture, home) = account(auth.as_deref());
            let expected = identity(&home);
            let run = fixture.run_tty(&args(command, &expected, other));
            assert!(run.code == Some(1) && run.err == REFUSED);
            assert!(fixture.calls().is_empty() && home.join(".duolane-ready").exists());
            let run = fixture.run_tty(&args(command, &expected, confirmed));
            assert!(run.code == Some(0));
        }
    }
}

#[test]
fn an_expected_identity_needs_its_login() {
    let (fixture, home) = account(Some(&alice()));
    let expected = identity(&home);
    for command in ["login", "remove"] {
        let run = fixture.run_tty(&[command, "work", "--expect", &expected]);
        assert!(run.code == Some(2));
        let run = fixture.run_tty(&[command, "work", "--expect-login", "absent"]);
        assert!(run.code == Some(2));
    }
    assert!(fixture.calls().is_empty() && holds(&home, &alice()));
}

#[test]
fn a_new_account_never_signs_out_an_unregistered_login() {
    let (fixture, home) = account(Some(&alice()));
    std::fs::remove_file(home.join(".duolane-ready")).unwrap();
    let run = fixture.run_tty(&["login", "work", "--expect-absent"]);
    assert!(run.code == Some(1) && run.err == REFUSED);
    assert!(fixture.calls().is_empty() && holds(&home, &alice()));
    std::fs::remove_file(home.join("auth.json")).unwrap();
    let run = fixture.run_tty(&["login", "work", "--expect-absent"]);
    assert!(run.code == Some(0));
}

#[test]
fn the_remove_prompt_confirms_only_the_login_it_named() {
    for changed in [true, false] {
        let (fixture, home) = account(Some(&alice()));
        let mut tty = fixture.tty(&["remove", "work"], &[]);
        tty.wait_for("Type yes to confirm: ");
        if changed {
            private_file(&home.join("auth.json"), &bob());
        }
        tty.answer("yes\n");
        let run = tty.finish();
        assert!(run.code == Some(i32::from(changed)));
        assert!(run.err.ends_with(REFUSED) == changed);
        assert!(home.exists() == changed && fixture.calls().is_empty() == changed);
    }
}
