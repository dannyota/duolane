use super::action_support::Rig;
use super::test_support::*;
use super::usage_mock::*;
use crate::account_store::recorded_login::RecordedLogin;
use crate::codex_accounts::test_support::{chmod, jwt, login, private_file};
use crate::tui::MonitorPhase;
use crate::tui::actions::Finished;
use crate::tui::input::script::{Script, interrupt, key};
use crossterm::event::{Event, KeyCode};
use serde_json::{Value, json};
use std::fs::File;
use std::os::unix::fs::PermissionsExt;
use std::time::Duration;

const CHANGED: &str = "! account changed or identity unknown; reload and retry";

fn other_login() -> Value {
    login("other", Some("acct-other"), Some("other@example.com"))
}

fn held(path: &std::path::Path) -> File {
    if !path.exists() {
        private_file(path, b"");
    }
    let file = File::open(path).unwrap();
    file.try_lock().unwrap();
    file
}

fn runner_is_idle(rig: &mut Rig) -> bool {
    rig.handoff(true).is_none()
}

#[test]
fn use_refuses_changed_selection() {
    for polled in [false, true] {
        let mut rig = Rig::standard();
        rig.focus("backup");
        rig.press(KeyCode::Enter);
        rig.fixture.select("default");
        if polled {
            rig.poll();
        }
        rig.confirm();
        assert!(
            rig.message() == "! Selection not saved; reload and retry",
            "{polled}"
        );
        assert!(rig.selected() == b"default\n" && !rig.open());

        rig.press(KeyCode::Enter);
        rig.confirm();
        assert!(rig.message() == "✓ Codex requests now use backup.");
        assert!(rig.selected() == b"backup\n");
    }
}

#[test]
fn actions_refuse_changed_account() {
    for polled in [false, true] {
        for key in [KeyCode::Enter, KeyCode::Char('l'), KeyCode::Char('d')] {
            let mut rig = Rig::standard();
            rig.focus("backup");
            rig.press(key);
            assert!(rig.open());
            rig.replace_home("backup");
            if polled {
                rig.poll();
            }
            rig.confirm();
            assert!(rig.message() == CHANGED, "{polled} {key:?}");
            assert!(rig.selected() == b"work\n" && runner_is_idle(&mut rig));
        }
    }
    for key in ['l', 'd'] {
        let mut rig = Rig::standard();
        rig.focus("backup");
        rig.key(key);
        chmod(&rig.home_path("backup"), 0o755);
        rig.confirm();
        assert!(rig.message() == CHANGED, "{key}");
        assert!(runner_is_idle(&mut rig));
    }
}

#[test]
fn keys_waiting_when_a_confirmation_is_first_drawn_do_not_confirm_it() {
    let enter = key(KeyCode::Enter);
    let [a, d, l, x] = ['a', 'd', 'l', 'x'].map(|code| key(KeyCode::Char(code)));
    let mut rig = Rig::standard();
    rig.focus("backup");
    for opener in [d.clone(), l] {
        rig.burst(&[opener.clone(), enter.clone(), opener.clone(), enter.clone()]);
        assert!(rig.open() && runner_is_idle(&mut rig));
        rig.burst(&[enter.clone(), d.clone(), enter.clone()]);
        let (label, _) = rig.handoff(true).unwrap();
        assert!(label.ends_with(" ChatGPT backup") && rig.message().starts_with("✓ "));
    }
    rig.burst(&[a.clone(), x.clone(), enter.clone(), enter.clone()]);
    assert!(rig.open() && !rig.app.accounts.typing() && runner_is_idle(&mut rig));
    rig.press(KeyCode::Esc);

    rig.burst(&[enter.clone(), enter.clone(), enter.clone()]);
    assert!(rig.open() && rig.selected() == b"work\n");
    rig.burst(std::slice::from_ref(&enter));
    assert!(rig.selected() == b"backup\n");
    rig.focus("default");
    rig.burst(&[d.clone(), enter.clone(), enter.clone()]);
    assert!(rig.open() && rig.selected() == b"backup\n");
    rig.press(KeyCode::Esc);

    for _ in 0..12 {
        rig.press(KeyCode::Up);
    }
    rig.press(KeyCode::Down);
    rig.burst(&[d.clone(), enter.clone(), d.clone(), enter.clone()]);
    assert!(rig.open() && !rig.app.accounts.action_busy());
    rig.press(KeyCode::Esc);
    rig.burst(&[enter.clone(), enter.clone()]);
    assert!(rig.open());

    rig.press(KeyCode::Esc);
    rig.focus("work");
    rig.burst(&[d.clone(), enter.clone(), interrupt(), enter.clone()]);
    assert!(rig.app.phase == crate::tui::MonitorPhase::ShuttingDown);
    assert!(rig.handoff(true).is_none());
}

#[test]
fn a_confirmation_needs_a_key_after_a_quiet_moment() {
    let enter = || key(KeyCode::Enter);
    let mut rig = Rig::standard();
    rig.focus("backup");
    rig.play(&[(0, key(KeyCode::Char('d'))), (100, enter()), (240, enter())]);
    assert!(rig.open() && runner_is_idle(&mut rig));
    rig.press(KeyCode::Esc);
    let paste = Event::Paste("x".into());
    rig.play(&[(0, key(KeyCode::Char('d'))), (100, paste), (240, enter())]);
    assert!(rig.open() && runner_is_idle(&mut rig));
    rig.press(KeyCode::Esc);

    let moved = Event::FocusGained;
    rig.play(&[
        (0, key(KeyCode::Char('d'))),
        (100, enter()),
        (240, moved),
        (251, enter()),
    ]);
    assert!(!rig.open() && rig.handoff(true).is_some());

    for (stop, phase) in [
        (key(KeyCode::Esc), MonitorPhase::Running),
        (interrupt(), MonitorPhase::ShuttingDown),
    ] {
        rig.focus("backup");
        let mut input = Script::new([(0, key(KeyCode::Char('d'))), (10, stop)]);
        for _ in 0..2 {
            rig.step(&mut input);
        }
        assert!(input.elapsed() == Duration::from_millis(10));
        assert!(rig.app.phase == phase && (phase != MonitorPhase::Running || !rig.open()));
    }
}

#[test]
fn input_that_never_stops_closes_the_confirmation() {
    let closed = "Confirmation closed: keys kept arriving; nothing ran";
    let enter = || key(KeyCode::Enter);
    let mut rig = Rig::standard();
    rig.app.accounts.read_details();
    for (name, opener) in [("backup", 'd'), ("", 'd'), ("", 'q')] {
        rig.focus("backup");
        if name.is_empty() {
            for _ in 0..3 {
                rig.press(KeyCode::Up);
            }
            rig.press(KeyCode::Down);
        }
        rig.key(opener);
        let keys = (0..1500).map(|at| (at, enter()));
        let mut input = Script::new(keys.chain([(1600, enter())]));
        rig.step(&mut input);
        assert!(input.elapsed() <= Duration::from_millis(1010));
        assert!(!rig.open() && rig.app.phase == MonitorPhase::Running);
        while rig.step(&mut input) {}
        assert!(!rig.open() && runner_is_idle(&mut rig) && !rig.app.accounts.action_busy());
        let screen = rig.screen(120);
        let said = |title| {
            table(&screen, title)
                .iter()
                .any(|line| line.contains(closed))
        };
        let owners = (said("Claude profiles"), said("ChatGPT accounts"));
        assert!(owners == (name.is_empty(), !name.is_empty()) || opener == 'q');
        rig.app.accounts.clear_chat_result();
    }
    rig.play(&[(0, key(KeyCode::Char('d')))]);
    assert!(rig.open());
}

#[test]
fn a_confirmation_uncovered_by_help_or_setup_counts_as_newly_shown() {
    let [enter, escape] = [KeyCode::Enter, KeyCode::Esc].map(key);
    for cover in ['?', 'b'] {
        let mut rig = Rig::standard();
        rig.focus("backup");
        rig.play(&[(0, key(KeyCode::Char('d')))]);
        rig.play(&[(0, key(KeyCode::Char(cover)))]);
        rig.burst(&[escape.clone(), enter.clone()]);
        assert!(rig.open() && runner_is_idle(&mut rig), "{cover}");
        rig.burst(std::slice::from_ref(&enter));
        assert!(!rig.open() && rig.handoff(true).is_some(), "{cover}");
    }
}

#[test]
fn quit_prompt_needs_a_key_after_a_quiet_moment() {
    let mut rig = Rig::standard();
    let [q, y] = ['q', 'y'].map(|code| key(KeyCode::Char(code)));
    rig.play(&[(0, q), (0, y.clone()), (100, y.clone())]);
    assert!(rig.app.phase == MonitorPhase::ConfirmingShutdown);
    rig.play(&[(0, y)]);
    assert!(rig.app.phase == MonitorPhase::ShuttingDown);
}

#[test]
fn pasted_text_only_fills_a_name() {
    let paste = |text: &str| Event::Paste(text.into());
    let mut rig = Rig::standard();
    rig.focus("backup");
    rig.play(&[(0, paste("d\n")), (400, paste("q\ny"))]);
    assert!(!rig.open() && rig.app.phase == MonitorPhase::Running);
    rig.play(&[(0, key(KeyCode::Char('d'))), (400, paste("\n"))]);
    assert!(rig.open() && runner_is_idle(&mut rig));
    rig.press(KeyCode::Esc);
    for (name, title) in [
        ("backup", "New ChatGPT account name"),
        ("", "New profile name"),
    ] {
        rig.focus(name);
        rig.key('a');
        rig.play(&[(0, paste("New Lab-2\n\u{1b}[31m"))]);
        let shown = rig.popup(80, title);
        assert!(shown.iter().any(|line| line.contains("> ewab-231m_")));
        assert!(rig.app.accounts.typing());
        rig.press(KeyCode::Esc);
    }
}

#[test]
fn interrupted_handoff_stops_the_monitor() {
    let mut rig = Rig::standard();
    rig.app.after_handoff(false);
    assert!(rig.app.phase == MonitorPhase::Running);
    rig.app.after_handoff(true);
    assert!(rig.app.phase == MonitorPhase::ShuttingDown);
}

#[test]
fn small_terminal_keeps_chatgpt_confirmation_unanswered() {
    for (key, sizes) in [
        (KeyCode::Enter, [(24, 44), (80, 6)]),
        (KeyCode::Char('l'), [(7, 44), (80, 6)]),
        (KeyCode::Char('d'), [(7, 44), (80, 6)]),
    ] {
        let mut rig = Rig::standard();
        rig.focus("backup");
        rig.press(key);
        for (width, height) in sizes {
            rig.sized_screen(width, height);
            rig.press(KeyCode::Enter);
            assert!(rig.open(), "{key:?} {width}");
            assert!(rig.selected() == b"work\n" && runner_is_idle(&mut rig));
        }
        rig.confirm();
        assert!(!rig.open(), "{key:?}");
        assert!(rig.selected() == b"backup\n" || rig.handoff(true).is_some());
    }
}

#[test]
fn login_rejected_while_the_confirmation_is_open_stops_use() {
    let mut rig = Rig::standard();
    rig.focus("backup");
    rig.press(KeyCode::Enter);
    rig.mock.refuse("toy-backup");
    later(&mut rig.app.accounts);
    quiet(&mut rig.app.accounts);
    assert!(rig.open());
    rig.confirm();
    let text = "! ChatGPT rejected the login of backup; press l on it";
    assert!(rig.message() == text && rig.selected() == b"work\n");
}

#[test]
fn remove_that_skipped_its_sign_out_says_so() {
    let mut rig = Rig::standard();
    rig.focus("backup");
    rig.key('d');
    rig.confirm();
    let (status, text) = rig.app.accounts.handoff_mode().warning.unwrap();
    assert!(status == crate::codex_accounts::SIGN_OUT_SKIPPED);
    let finished = Finished {
        ok: true,
        warned: true,
        summary: text.into(),
    };
    let run = |_: &str, _: &[String]| Ok(finished);
    rig.app.accounts.run_handoff_with(run).unwrap();
    let shown = "! Remove ChatGPT backup: removed, but its sign-out was skipped";
    assert!(rig.message() == shown);
    rig.key('l');
    rig.confirm();
    assert!(rig.app.accounts.handoff_mode().warning.is_none());
}

#[test]
fn login_change_stops_use_sign_in_and_remove() {
    for key in [KeyCode::Enter, KeyCode::Char('l'), KeyCode::Char('d')] {
        for changed in [
            other_login(),
            login("backup", Some("acct-other"), Some("lab@example.com")),
            login("backup", Some("acct-backup"), Some("other@example.com")),
        ] {
            let mut rig = Rig::standard();
            rig.focus("backup");
            rig.press(key);
            assert!(rig.open());
            rig.fixture.home("backup", &changed);
            rig.confirm();
            assert!(rig.message() == CHANGED, "{key:?}");
            assert!(rig.selected() == b"work\n" && runner_is_idle(&mut rig));
        }
    }
}

#[test]
fn use_checks_account_and_user_of_default() {
    let mut rig = Rig::standard();
    let directory = rig.fixture.root.join("home/.codex");
    rig.focus("default");
    for changed in [
        login("default", Some("acct-other"), Some("dev@example.com")),
        login("default", Some("acct-default"), Some("other@example.com")),
    ] {
        let kept = std::fs::read(directory.join("auth.json")).unwrap();
        rig.press(KeyCode::Enter);
        assert!(rig.open());
        rig.fixture.default(&changed);
        rig.confirm();
        assert!(rig.message() == CHANGED);
        assert!(rig.selected() == b"work\n");
        private_file(&directory.join("auth.json"), &kept);
        rig.poll();
    }
    rig.press(KeyCode::Enter);
    let kept = std::fs::read(directory.join("auth.json")).unwrap();
    std::fs::rename(&directory, rig.fixture.root.join("home/.codex.old")).unwrap();
    std::fs::create_dir(&directory).unwrap();
    private_file(&directory.join("auth.json"), &kept);
    rig.confirm();
    assert!(rig.message() == "✓ Codex requests now use default.");
    assert!(rig.selected() == b"default\n");
}

#[test]
fn confirmed_use_refuses_a_default_login_that_became_unusable() {
    let unclaimed = |access: &str| json!({"tokens": {"access_token": access}}).to_string();
    let lapsed = unclaimed(&jwt(&json!({"exp": 1})));
    for (content, text) in [
        (
            Some(lapsed.as_str()),
            "! default login expired; run codex login",
        ),
        (None, "! default is not signed in; run codex login"),
        (
            Some("{"),
            "! default: file error; run duolane codex accounts list",
        ),
    ] {
        let mut rig = Rig::standard();
        let path = rig.fixture.root.join("home/.codex/auth.json");
        private_file(&path, unclaimed("toy-default").as_bytes());
        rig.poll();
        rig.focus("default");
        rig.press(KeyCode::Enter);
        assert!(rig.open());
        match content {
            Some(content) => private_file(&path, content.as_bytes()),
            None => std::fs::remove_file(&path).unwrap(),
        }
        rig.confirm();
        assert!(rig.message() == text);
        assert!(rig.selected() == b"work\n");
    }
}

#[test]
fn use_reports_busy_lock_without_waiting() {
    let mut rig = Rig::standard();
    rig.focus("backup");
    for (lock, text) in [
        (
            ".selector.lock",
            "! the account selection is being changed; retry",
        ),
        (
            ".account-backup.lock",
            "! another sign-in, removal, or token refresh is running for backup; retry when it finishes",
        ),
    ] {
        let busy = held(&rig.home_path(lock));
        rig.press(KeyCode::Enter);
        rig.confirm();
        assert!(rig.message() == text, "{lock}");
        assert!(rig.selected() == b"work\n");
        drop(busy);
    }
    let polls = &crate::account_store::store::LOCK_POLLS;
    assert!(polls.load(std::sync::atomic::Ordering::SeqCst) == 0);
    rig.press(KeyCode::Enter);
    rig.confirm();
    assert!(rig.selected() == b"backup\n");
}

#[test]
fn use_repairs_an_invalid_selection() {
    let mut rig = Rig::standard();
    let path = rig.home_path(".selected");
    private_file(&path, b"Bad Name");
    rig.poll();
    rig.focus("work");
    assert!(rig.message().contains("account selection is invalid"));
    rig.press(KeyCode::Enter);
    let popup = rig.popup(80, "Use this ChatGPT account?");
    assert!(popup.len() > 4 && !popup.iter().any(|line| line.contains("Running requests")));
    rig.confirm();
    assert!(rig.message() == "✓ Codex requests now use work.");
    assert!(rig.selected() == b"work\n");

    private_file(&path, b"Bad Name");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
    rig.poll();
    rig.press(KeyCode::Enter);
    rig.confirm();
    let refusal = rig.message();
    assert!(refusal.starts_with("! ") && refusal.contains("codex-accounts"));
    assert!(rig.selected() == b"Bad Name");
}

#[test]
fn chatgpt_actions_pass_recorded_identity() {
    let mut rig = Rig::standard();
    let log = rig.fixture.root.join("log");
    let duolane = rig.fixture.root.join("duolane");
    let script = format!("#!/bin/sh\nprintf '%s\\n' \"$@\" > '{}'\n", log.display());
    std::fs::write(&duolane, script).unwrap();
    chmod(&duolane, 0o700);
    let run = |rig: &mut Rig| {
        let mut shown = String::new();
        rig.app
            .accounts
            .run_handoff_with(|label, args| {
                label.clone_into(&mut shown);
                let status = std::process::Command::new(&duolane).args(args).status()?;
                Ok(Finished {
                    ok: status.success(),
                    warned: false,
                    summary: "finished".into(),
                })
            })
            .unwrap();
        let passed = std::fs::read_to_string(&log).unwrap_or_default();
        let _ = std::fs::remove_file(&log);
        (shown, passed)
    };
    let identity = rig.identity("backup");
    let recorded = RecordedLogin::Present(&[Some("acct-backup"), Some("lab@example.com"), None]);
    let expected = format!(
        "--expect\n{identity}\n--expect-login\n{}\n",
        recorded.digest()
    );
    for (key, label, args) in [
        (
            'l',
            "Sign in to ChatGPT backup",
            format!("codex\naccounts\nlogin\nbackup\n{expected}"),
        ),
        (
            'd',
            "Remove ChatGPT backup",
            format!("codex\naccounts\nremove\nbackup\n--yes\n{expected}"),
        ),
    ] {
        rig.focus("backup");
        rig.key(key);
        rig.poll();
        rig.confirm();
        assert!(run(&mut rig) == (label.to_owned(), args), "{key}");
        assert!(rig.message() == format!("✓ {label}: finished"));
    }
    rig.key('a');
    rig.write("lab-2");
    rig.press(KeyCode::Enter);
    rig.confirm();
    let added = "codex\naccounts\nlogin\nlab-2\n--expect-absent\n";
    assert!(run(&mut rig) == ("Add ChatGPT lab-2".to_owned(), added.to_owned()));
}

#[test]
fn chatgpt_handoff_gives_terminal_as_stderr() {
    let mut rig = Rig::standard();
    rig.key('l');
    rig.confirm();
    assert!(!rig.app.accounts.handoff_mode().terminal_stderr);
    rig.handoff(true);
    for key in ['l', 'd'] {
        rig.focus("backup");
        rig.key(key);
        rig.confirm();
        let mode = rig.app.accounts.handoff_mode();
        assert!(mode.terminal_stderr, "{key}");
        assert!(mode.returns_on_success == (key == 'd'), "{key}");
        rig.handoff(true);
    }
    crate::tui::actions::tests::run_handoff_terminal_probe("handoff_stderr_probe", false, true);
}

#[test]
fn login_and_remove_drop_that_accounts_usage() {
    for key in ['l', 'd'] {
        for rejected in [false, true] {
            let mut rig = Rig::standard();
            if rejected {
                rig.mock.refuse("toy-backup");
                later(&mut rig.app.accounts);
                quiet(&mut rig.app.accounts);
                rig.mock.allow();
            }
            let shown = if rejected {
                "login rejected"
            } else {
                "available"
            };
            assert!(shows(&mut rig.app.accounts, "backup", shown));
            let calls = rig.mock.count("acct-backup");
            rig.focus("backup");
            rig.key(key);
            rig.confirm();
            assert!(rig.handoff(false).is_some());
            assert!(rig.message().starts_with("✗ "));
            assert!(
                shows(&mut rig.app.accounts, "backup", "not checked"),
                "{key} {rejected}"
            );
            assert!(shows(&mut rig.app.accounts, "default", "available"));
            assert!(rig.mock.count("acct-backup") == calls);

            let accounts = &mut rig.app.accounts;
            accounts.live.as_mut().unwrap().expire_chat_floors();
            assert!(until(accounts, |accounts| shows(
                accounts,
                "backup",
                "available"
            )));
            assert!(rig.mock.count("acct-backup") == calls + 1);
        }
    }
}

#[test]
fn override_refuses_use_and_allows_login_and_remove() {
    let fixture = Fixture::new();
    fixture.standard();
    fixture.override_home(&login("over", Some("acct-over"), Some("over@example.com")));
    let mut rig = Rig::new(fixture);
    let sentence = "! CODEX_HOME is set, so duolane ignores the selected account";
    for name in ["(override)", "backup", "work"] {
        rig.focus(name);
        rig.press(KeyCode::Enter);
        assert!(!rig.open() && rig.message() == sentence, "{name}");
    }
    rig.focus("(override)");
    for key in ['l', 'd'] {
        rig.key(key);
        assert!(!rig.open() && rig.message() == sentence, "{key}");
    }
    for (key, label) in [
        ('l', "Sign in to ChatGPT backup"),
        ('d', "Remove ChatGPT backup"),
    ] {
        rig.focus("backup");
        rig.key(key);
        rig.confirm();
        assert!(rig.handoff(true).is_some_and(|(ran, _)| ran == label));
    }
    rig.key('a');
    rig.write("new");
    rig.press(KeyCode::Enter);
    rig.confirm();
    assert!(rig.handoff(true).is_some());

    let mut rig = Rig::standard();
    rig.focus("backup");
    rig.press(KeyCode::Enter);
    rig.fixture.override_home(&other_login());
    rig.confirm();
    assert!(rig.message() == sentence && rig.selected() == b"work\n");
}

#[test]
fn claude_action_blocks_chatgpt_action() {
    let mut rig = Rig::standard();
    rig.app.accounts.read_details();
    rig.press(KeyCode::Down);
    rig.key('d');
    rig.screen(80);
    let (release, gate) = std::sync::mpsc::channel::<()>();
    let names = vec!["default".to_owned(), "backup".to_owned()];
    rig.app
        .accounts
        .confirm_action_with(Some((names, "default".into())), move |_, _| {
            let _ = gate.recv();
            Finished {
                ok: true,
                warned: false,
                summary: "done".into(),
            }
        });
    rig.focus("backup");
    for key in [
        KeyCode::Enter,
        KeyCode::Char('a'),
        KeyCode::Char('l'),
        KeyCode::Char('d'),
    ] {
        rig.press(key);
        assert!(!rig.open() && rig.message() == "! Busy: Remove backup");
        rig.app.accounts.clear_chat_result();
    }
    release.send(()).unwrap();
    assert!(until(&mut rig.app.accounts, |accounts| {
        accounts.poll_action();
        !accounts.action_busy()
    }));
    rig.focus("backup");
    rig.key('l');
    rig.confirm();
    rig.focus("team");
    rig.key('d');
    assert!(!rig.open() && rig.message() == "! Busy: Sign in to ChatGPT backup");
    for _ in 0..4 {
        rig.press(KeyCode::Up);
    }
    rig.key('a');
    assert!(!rig.open());
    assert!(rig.handoff(true).is_some());
    rig.key('a');
    assert!(rig.open());
}
