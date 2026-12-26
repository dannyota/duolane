use super::action_support::Rig;
use super::usage_mock::*;
use crate::codex_accounts::test_support::login;
use crossterm::event::KeyCode;
use std::time::Duration;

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
fn a_finished_sign_in_asks_its_account_once() {
    let mut rig = Rig::standard();
    let again = login("again", Some("acct-backup"), Some("lab@example.com"));
    rig.focus("backup");
    rig.key('l');
    rig.confirm();
    save(&rig.fixture, "backup", &again);
    rig.handoff(true);
    quiet(&mut rig.app.accounts);
    assert!(rig.mock.count("acct-backup") == 2 && rig.mock.sent_as("toy-again") == 1);

    rig.key('a');
    rig.write("lab-2");
    rig.press(KeyCode::Enter);
    rig.confirm();
    let added = login("added", Some("acct-backup"), Some("lab@example.com"));
    rig.fixture.home("lab-2", &added);
    rig.handoff(true);
    quiet(&mut rig.app.accounts);
    assert!(rig.mock.count("acct-backup") == 3 && rig.mock.sent_as("toy-added") == 1);
    assert!(rig.mock.count("acct-work") == 1 && rig.mock.count("acct-default") == 1);
    assert!(shows(&mut rig.app.accounts, "lab-2", "available"));
}

#[test]
fn a_kept_request_ends_in_one_call_after_a_sign_in() {
    for ok in [false, true] {
        let mut rig = Rig::standard();
        let live = rig.app.accounts.live.as_mut().unwrap();
        live.age_asks(Duration::from_secs(6));
        rig.mock.hold(true);
        rig.app.accounts.refresh_by_key();
        assert!(rig.mock.count("acct-backup") == 1, "{ok}");
        rig.focus("backup");
        rig.key('l');
        rig.confirm();
        rig.handoff(ok);
        rig.mock.hold(false);
        quiet(&mut rig.app.accounts);
        assert!(rig.mock.count("acct-backup") == 2, "{ok}");
        assert!(shows(&mut rig.app.accounts, "backup", "available"), "{ok}");
    }
}
