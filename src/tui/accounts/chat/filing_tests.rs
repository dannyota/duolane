use super::test_support::*;
use super::usage_mock::*;
use crate::codex_accounts::test_support::{chmod, jwt, login, private_file};
use crate::codex_accounts::view::State;
use serde_json::json;

const OVERRIDE: &str = "(override)";

fn override_beside_default(fixture: &Fixture, default: &serde_json::Value) {
    fixture.standard();
    fixture.default(default);
    let path = fixture.root.join("home/.codex/other.json");
    private_file(
        &path,
        login("override", Some("acct-over"), Some("over@example.com"))
            .to_string()
            .as_bytes(),
    );
    unsafe { std::env::set_var("DUOLANE_CODEX_AUTH_FILE", &path) };
}

#[test]
fn rejection_is_filed_under_the_login_that_was_sent() {
    let fixture = Fixture::new();
    fixture.standard();
    let mock = Mock::serve();
    mock.refuse("toy-backup");
    mock.refuse("toy-renewed-*");
    let mut accounts = mock.production(&fixture);
    fixture.select("backup");
    overview(&mut accounts);
    drain(&mut accounts);
    assert!(mock.asked() == ["acct-backup", "acct-backup"]);

    poll(&mut accounts);
    quiet(&mut accounts);
    assert!(shows(&mut accounts, "backup", "login rejected"));
    assert!(!shows(&mut accounts, "work", "login rejected"));
    accounts.open_live();
    assert!(until(&mut accounts, |accounts| shows(
        accounts,
        "work",
        "available"
    )));
    assert!(mock.count("acct-work") == 1);
}

#[test]
fn attempt_that_read_no_login_shows_why_and_files_no_value() {
    let fixture = Fixture::new();
    fixture.standard();
    fixture.select("default");
    let path = fixture.root.join("home/.codex/auth.json");
    let kept = std::fs::read(&path).unwrap();
    for (unread, reason) in [("{", "not available"), ("{}", "signed out")] {
        let mock = Mock::serve();
        let mut accounts = mock.production(&fixture);
        private_file(&path, unread.as_bytes());
        overview(&mut accounts);
        drain(&mut accounts);
        private_file(&path, &kept);
        poll(&mut accounts);
        assert!(shows(
            &mut accounts,
            "default",
            &format!("unknown · {reason}")
        ));
        assert!(mock.asked().is_empty());
        accounts.live.as_mut().unwrap().expire_chat_floors();
        quiet(&mut accounts);
        assert!(shows(&mut accounts, "default", "available"));
    }
}

#[test]
fn success_of_another_login_keeps_the_rejection() {
    let fixture = Fixture::new();
    fixture.standard();
    let mock = Mock::serve();
    mock.refuse("toy-work");
    mock.refuse("toy-renewed-*");
    let mut accounts = mock.production(&fixture);
    overview(&mut accounts);
    drain(&mut accounts);
    poll(&mut accounts);
    quiet(&mut accounts);
    assert!(shows(&mut accounts, "work", "login rejected"));

    fixture.select("backup");
    later(&mut accounts);
    accounts.live.as_mut().unwrap().ask_by_key();
    drain(&mut accounts);
    assert!(mock.count("acct-backup") == 1);
    poll(&mut accounts);
    quiet(&mut accounts);
    assert!(shows(&mut accounts, "work", "login rejected"));
    assert!(shows(&mut accounts, "backup", "available"));
}

#[test]
fn mark_outlives_another_login_file_in_its_directory() {
    let fixture = Fixture::new();
    override_beside_default(&fixture, &lapsed("acct-default", "dev@example.com", true));
    let mock = Mock::serve();
    mock.refuse("toy-override");
    mock.refuse("toy-renewed-*");
    let mut accounts = mock.production(&fixture);
    overview(&mut accounts);
    drain(&mut accounts);
    poll(&mut accounts);
    assert!(shows(&mut accounts, OVERRIDE, "login rejected"));
    later(&mut accounts);
    quiet(&mut accounts);
    assert!(mock.count("acct-over") == 2 && mock.refreshes() == 1);
}

#[test]
fn success_of_another_login_file_keeps_the_mark() {
    let fixture = Fixture::new();
    override_beside_default(
        &fixture,
        &login("default", Some("acct-default"), Some("dev@example.com")),
    );
    let mock = Mock::serve();
    mock.refuse("toy-override");
    mock.refuse("toy-renewed-*");
    let mut accounts = mock.production(&fixture);
    overview(&mut accounts);
    drain(&mut accounts);
    accounts.open_live();
    drain(&mut accounts);
    assert!(mock.count("acct-default") == 1);
    poll(&mut accounts);
    assert!(shows(&mut accounts, OVERRIDE, "login rejected"));
}

#[test]
fn twin_of_a_misfiled_rejection_waits_for_the_floor() {
    let fixture = Fixture::new();
    fixture.standard();
    fixture.default(&login(
        "default",
        Some("acct-backup"),
        Some("lab@example.com"),
    ));
    let mock = Mock::serve();
    mock.refuse("toy-backup");
    mock.refuse("toy-renewed-*");
    let mut accounts = mock.production(&fixture);
    fixture.select("backup");
    overview(&mut accounts);
    drain(&mut accounts);
    poll(&mut accounts);
    accounts.open_live();
    quiet(&mut accounts);
    assert!(mock.sent_as("toy-default") == 0);
}

#[test]
fn another_account_in_the_same_home_is_not_asked_twice() {
    let fixture = Fixture::new();
    fixture.standard();
    let mock = Mock::serve();
    let mut accounts = mock.production(&fixture);
    save(
        &fixture,
        "work",
        &login("other", Some("acct-other"), Some("other@example.com")),
    );
    overview(&mut accounts);
    drain(&mut accounts);
    poll(&mut accounts);
    quiet(&mut accounts);
    assert!(mock.asked() == ["acct-other"]);
    assert!(shows(&mut accounts, "work", "available"));
}

#[test]
fn rejected_refresh_before_the_first_send_is_filed_under_its_login() {
    let fixture = Fixture::new();
    fixture.standard();
    save(
        &fixture,
        "backup",
        &lapsed("acct-backup", "lab@example.com", true),
    );
    let mock = Mock::serve();
    mock.reject_refresh();
    let mut accounts = mock.production(&fixture);
    fixture.select("backup");
    overview(&mut accounts);
    drain(&mut accounts);
    assert!(mock.asked().is_empty() && mock.refreshes() == 1);

    poll(&mut accounts);
    quiet(&mut accounts);
    assert!(shows(&mut accounts, "backup", "login rejected"));
    assert!(!shows(&mut accounts, "work", "login rejected"));
    accounts.open_live();
    assert!(until(&mut accounts, |accounts| shows(
        accounts,
        "work",
        "available"
    )));
    assert!(mock.count("acct-work") == 1);
}

#[test]
fn two_users_of_one_account_in_one_directory_each_keep_a_value() {
    let fixture = Fixture::new();
    fixture.standard();
    let path = fixture.root.join("home/.codex/other.json");
    private_file(
        &path,
        login("second", Some("acct-default"), Some("second@example.com"))
            .to_string()
            .as_bytes(),
    );
    unsafe { std::env::set_var("DUOLANE_CODEX_AUTH_FILE", &path) };
    let mock = Mock::serve();
    let mut accounts = mock.production(&fixture);
    accounts.open_live();
    drain(&mut accounts);
    assert!(mock.sent_as("toy-second") == 1 && mock.sent_as("toy-default") == 1);
    assert!(shows(&mut accounts, OVERRIDE, "available"));
    assert!(shows(&mut accounts, "default", "available"));
}

#[test]
fn user_learned_by_a_refresh_keeps_the_value_and_the_floor() {
    let fixture = Fixture::new();
    fixture.standard();
    let mut unnamed = login("work", Some("acct-work"), None);
    unnamed["tokens"]
        .as_object_mut()
        .unwrap()
        .remove("id_token");
    save(&fixture, "work", &unnamed);
    let mock = Mock::serve();
    mock.refuse("toy-work");
    mock.claims(json!({"email": "ops@example.com"}));
    let mut accounts = mock.production(&fixture);
    overview(&mut accounts);
    drain(&mut accounts);
    poll(&mut accounts);
    quiet(&mut accounts);
    assert!(shows(&mut accounts, "work", "ops@example.com"));
    assert!(shows(&mut accounts, "work", "available"));
    assert!(mock.count("acct-work") == 2);
}

#[test]
fn retry_that_learns_the_account_id_keeps_the_value() {
    let fixture = Fixture::new();
    fixture.standard();
    let listed = json!([{"id": "org-toy"}]);
    let mut legacy = login("work", Some("org-toy"), None);
    legacy["tokens"]["id_token"] =
        jwt(&json!({"email": "ops@example.com", "organizations": listed})).into();
    save(&fixture, "work", &legacy);
    let mock = Mock::serve();
    mock.refuse("toy-work");
    mock.claims(json!({
        "email": "ops@example.com",
        "chatgpt_account_id": "acct-real",
        "organizations": listed,
    }));
    let mut accounts = mock.production(&fixture);
    overview(&mut accounts);
    drain(&mut accounts);
    poll(&mut accounts);
    quiet(&mut accounts);
    assert!(shows(&mut accounts, "work", "available"));
    assert!(mock.asked() == ["org-toy", "acct-real"]);
}

#[test]
fn unreadable_store_keeps_rejection_marks() {
    let fixture = Fixture::new();
    fixture.standard();
    let store = fixture.root.join("config/codex-accounts");
    let mock = Mock::serve();
    mock.refuse("toy-backup");
    let mut accounts = mock.production(&fixture);
    accounts.open_live();
    assert!(until(&mut accounts, |accounts| shows(
        accounts,
        "backup",
        "login rejected"
    )));
    quiet(&mut accounts);
    chmod(&store, 0o755);
    poll(&mut accounts);
    assert!(pane_row(&mut accounts, "backup").is_empty());
    chmod(&store, 0o700);
    poll(&mut accounts);
    later(&mut accounts);
    quiet(&mut accounts);
    assert!(mock.count("acct-backup") == 1);
    assert!(shows(&mut accounts, "backup", "login rejected"));
}

#[test]
fn expired_login_reads_expired_over_a_rejection() {
    let fixture = Fixture::new();
    fixture.standard();
    let mock = Mock::serve();
    mock.refuse("toy-backup");
    let mut accounts = mock.production(&fixture);
    accounts.open_live();
    assert!(until(&mut accounts, |accounts| shows(
        accounts,
        "backup",
        "login rejected"
    )));
    quiet(&mut accounts);
    let rows = &mut accounts.chat.as_mut().unwrap().view.rows;
    rows.iter_mut()
        .find(|row| row.name == "backup")
        .unwrap()
        .state = State::Expired;
    assert!(shows(&mut accounts, "backup", "expired"));
    assert!(!shows(&mut accounts, "backup", "login rejected"));
}

#[test]
fn success_filed_beside_a_twin_in_flight_keeps_its_value() {
    let fixture = Fixture::new();
    fixture.standard();
    let mock = Mock::serve();
    let mut accounts = mock.production(&fixture);
    accounts.open_live();
    quiet(&mut accounts);
    later(&mut accounts);
    mock.hold_as(Some("toy-work"));
    fixture.default(&login(
        "default",
        Some("acct-work"),
        Some("ops@example.com"),
    ));
    accounts.live.as_mut().unwrap().ask_by_key();
    assert!(until(&mut accounts, |accounts| {
        accounts.chat.as_mut().unwrap().checked = Some(std::time::Instant::now());
        mock.sent_as("toy-default") == 2 && accounts.live_active_workers() == 1
    }));
    poll(&mut accounts);
    assert!(shows(&mut accounts, "default", "available"));
    assert!(shows(&mut accounts, "work", "refreshing"));
    mock.hold_as(None);
    quiet(&mut accounts);
}

#[test]
fn one_press_asks_one_login_of_an_account() {
    let fixture = Fixture::new();
    fixture.standard();
    fixture.default(&login(
        "default",
        Some("acct-work"),
        Some("ops@example.com"),
    ));
    fixture.select("backup");
    let mock = Mock::serve();
    mock.refuse("toy-default");
    let mut accounts = mock.production(&fixture);
    accounts.open_live();
    quiet(&mut accounts);
    later(&mut accounts);
    quiet(&mut accounts);
    assert!(shows(&mut accounts, "default", "login rejected"));
    assert!(shows(&mut accounts, "work", "available"));
    assert!(mock.sent_as("toy-default") == 1 && mock.sent_as("toy-work") == 1);

    let mut press = || {
        accounts.live.as_mut().unwrap().expire_chat_floors();
        accounts.refresh_by_key();
        quiet(&mut accounts);
        mock.count("acct-work")
    };
    assert!(press() == 3);
    assert!(mock.sent_as("toy-default") == 1);
    mock.refuse("toy-work");
    assert!(press() == 4);
    assert!(press() == 5);
}

#[test]
fn the_card_button_asks_the_login_in_use_beside_a_usable_twin() {
    let fixture = Fixture::new();
    fixture.standard();
    fixture.default(&login(
        "default",
        Some("acct-work"),
        Some("ops@example.com"),
    ));
    let mock = Mock::serve();
    mock.refuse("toy-work");
    mock.refuse("toy-renewed-*");
    let mut accounts = mock.production(&fixture);
    accounts.open_live();
    quiet(&mut accounts);
    poll(&mut accounts);
    assert!(shows(&mut accounts, "work", "login rejected"));
    accounts.close();
    mock.allow();
    accounts.live.as_mut().unwrap().expire_chat_floors();
    accounts.refresh_codex_card();
    quiet(&mut accounts);
    assert!(mock.sent_as("toy-default") == 0);
    assert!(shows(&mut accounts, "work", "available"));
}

fn focus(accounts: &mut crate::tui::accounts::Accounts, name: Option<&str>) {
    accounts.focus = name.map_or(0, |_| accounts.names.len());
    accounts.chat.as_mut().unwrap().focus = name.map(str::to_owned);
}

fn press(accounts: &mut crate::tui::accounts::Accounts) {
    accounts.live.as_mut().unwrap().expire_chat_floors();
    accounts.refresh_by_key();
}

#[test]
fn r_asks_the_focused_login_also_when_it_waits() {
    let fixture = Fixture::new();
    fixture.standard();
    fixture.home(
        "zulu",
        &login("zulu", Some("acct-work"), Some("ops@example.com")),
    );
    fixture.select("default");
    let mock = Mock::serve();
    mock.refuse("toy-zulu");
    let mut accounts = mock.production(&fixture);
    accounts.open_live();
    quiet(&mut accounts);
    assert!(mock.sent_as("toy-work") == 1 && mock.sent_as("toy-zulu") == 0);

    focus(&mut accounts, Some("zulu"));
    press(&mut accounts);
    quiet(&mut accounts);
    assert!(mock.count("acct-work") == 2 && mock.sent_as("toy-zulu") == 1);
    assert!(shows(&mut accounts, "zulu", "login rejected"));
    assert!(shows(&mut accounts, "work", "not checked"));
    accounts.live.as_mut().unwrap().expire_chat_floors();
    quiet(&mut accounts);
    assert!(mock.count("acct-work") == 3 && shows(&mut accounts, "work", "available"));

    mock.hold(true);
    focus(&mut accounts, Some("work"));
    press(&mut accounts);
    assert!(shows(&mut accounts, "work", "refreshing"));
    assert!(!shows(&mut accounts, "zulu", "refreshing"));
    mock.hold(false);
    quiet(&mut accounts);
    assert!(mock.count("acct-work") == 4 && mock.sent_as("toy-zulu") == 1);

    mock.allow();
    mock.hold(true);
    focus(&mut accounts, Some("zulu"));
    press(&mut accounts);
    assert!(until(&mut accounts, |_| mock.most_flying() == 2));
    focus(&mut accounts, None);
    assert!(mock.count("acct-work") == 4);
    assert!(shows(&mut accounts, "zulu", "refreshing"));
    assert!(shows(&mut accounts, "work", "refreshing"));
    mock.hold(false);
    quiet(&mut accounts);
    assert!(mock.count("acct-work") == 5 && mock.sent_as("toy-zulu") == 2);
    assert!(shows(&mut accounts, "zulu", "available"));
    assert!(shows(&mut accounts, "work", "available"));
}

#[test]
fn r_in_usage_asks_a_rejected_login_in_use_without_its_focus() {
    let fixture = Fixture::new();
    fixture.standard();
    fixture.default(&login(
        "default",
        Some("acct-work"),
        Some("ops@example.com"),
    ));
    let mock = Mock::serve();
    mock.refuse("toy-work");
    mock.refuse("toy-renewed-*");
    let mut accounts = mock.production(&fixture);
    accounts.open_live();
    quiet(&mut accounts);
    poll(&mut accounts);
    accounts.live.as_mut().unwrap().expire_chat_floors();
    quiet(&mut accounts);
    assert!(shows(&mut accounts, "work", "login rejected"));
    assert!(shows(&mut accounts, "default", "available"));

    mock.allow();
    focus(&mut accounts, None);
    let calls = mock.count("acct-work");
    press(&mut accounts);
    quiet(&mut accounts);
    assert!(mock.count("acct-work") == calls + 1);
    assert!(shows(&mut accounts, "work", "available"));
    assert!(shows(&mut accounts, "default", "available"));
}
