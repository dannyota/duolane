use super::test_support::*;
use super::usage_mock::*;
use crate::codex_accounts::test_support::{jwt, login};
use serde_json::json;
use std::time::SystemTime;

fn open_and_read(accounts: &mut crate::tui::accounts::Accounts, names: &[&str]) -> bool {
    open_usage(accounts);
    until(accounts, |accounts| {
        names.iter().all(|name| shows(accounts, name, "available"))
    })
}

fn starred(accounts: &mut crate::tui::accounts::Accounts) -> Vec<String> {
    chat(&render(accounts, 120, 30))
        .iter()
        .skip(1)
        .filter(|line| line.contains('★'))
        .map(|line| {
            line.trim_start_matches(['│', ' ', '●', '★'])
                .split_whitespace()
                .next()
                .unwrap_or_default()
                .to_owned()
        })
        .collect()
}

fn line(accounts: &crate::tui::accounts::Accounts, keyed: bool) -> String {
    let mut snapshot: crate::monitor::snapshot::MonitorSnapshot =
        crate::monitor::mock_state().into();
    snapshot.active.clear();
    snapshot.recent.truncate(1);
    for row in &mut snapshot.recent {
        row.codex_source = keyed.then(|| "api key".into());
    }
    accounts
        .codex_card(&snapshot, SystemTime::now())
        .extra_line
        .unwrap_or_default()
}

fn card_numbers(accounts: &crate::tui::accounts::Accounts) -> bool {
    let card = accounts.codex_card(&crate::monitor::mock_state().into(), SystemTime::now());
    matches!(
        card.content,
        crate::tui::accounts::cards::CardContent::Windows { .. }
    )
}

fn reject_backup_then_allow(mock: &Mock, accounts: &mut crate::tui::accounts::Accounts) {
    mock.refuse("toy-backup");
    open_usage(accounts);
    assert!(until(accounts, |accounts| shows(
        accounts,
        "backup",
        "login rejected"
    )));
    quiet(accounts);
    mock.allow();
    accounts.live.as_mut().unwrap().expire_chat_floors();
    accounts.refresh_by_key();
    drain(accounts);
}

fn twin_of_work(fixture: &Fixture) {
    fixture.standard();
    fixture.default(&login(
        "default",
        Some("acct-work"),
        Some("ops@example.com"),
    ));
}

fn open_usage(accounts: &mut crate::tui::accounts::Accounts) {
    accounts.open_live();
}

#[test]
fn overview_reads_login_in_use_and_usage_reads_all() {
    let fixture = Fixture::new();
    fixture.standard();
    let mock = Mock::serve();
    let mut accounts = mock.production(&fixture);
    overview(&mut accounts);
    assert!(until(&mut accounts, |accounts| shows(
        accounts,
        "work",
        "available"
    )));
    quiet(&mut accounts);
    assert!(mock.asked() == ["acct-work"]);

    assert!(open_and_read(&mut accounts, &["default", "backup", "work"]));
    quiet(&mut accounts);
    let mut asked = mock.asked();
    asked.sort();
    assert!(asked == ["acct-backup", "acct-default", "acct-work"]);
}

#[test]
fn unselected_login_near_expiry_is_not_refreshed() {
    let fixture = Fixture::new();
    fixture.standard();
    let near = jwt(&json!({"exp": now_secs() + 60}));
    let saved = entry("acct-backup", "lab@example.com", near.clone());
    save(&fixture, "backup", &saved);
    let mock = Mock::serve();
    let mut accounts = mock.production(&fixture);
    assert!(open_and_read(&mut accounts, &["backup"]));
    quiet(&mut accounts);
    assert!(mock.sent_as(&near) == 1);
    assert!(mock.refreshes() == 0);
    let kept = std::fs::read(fixture.root.join("config/codex-accounts/backup/auth.json")).unwrap();
    assert!(kept == saved.to_string().as_bytes());
}

#[test]
fn unselected_refreshes_on_use_account_sends_no_request() {
    let fixture = Fixture::new();
    fixture.standard();
    let path = fixture.root.join("config/codex-accounts/team/auth.json");
    let kept = std::fs::read(&path).unwrap();
    let mock = Mock::serve();
    let mut accounts = mock.production(&fixture);
    assert!(open_and_read(&mut accounts, &["default", "backup", "work"]));
    later(&mut accounts);
    quiet(&mut accounts);
    assert!(mock.count("acct-team") == 0 && mock.refreshes() == 0);
    assert!(std::fs::read(&path).unwrap() == kept);
    assert!(shows(&mut accounts, "team", "signed in (idle)"));
}

#[test]
fn login_in_use_retries_one_401_after_refresh() {
    let fixture = Fixture::new();
    fixture.standard();
    let mock = Mock::serve();
    mock.refuse("toy-work");
    let mut accounts = mock.production(&fixture);
    overview(&mut accounts);
    assert!(until(&mut accounts, |accounts| shows(
        accounts,
        "work",
        "available"
    )));
    quiet(&mut accounts);
    assert!(mock.refreshes() == 1);
    assert!(mock.sent_as("toy-work") == 1 && mock.sent_as("toy-renewed-1") == 1);
    assert!(mock.asked().len() == 2);
}

#[test]
fn read_only_account_never_retries_a_401() {
    let fixture = Fixture::new();
    fixture.standard();
    let mock = Mock::serve();
    mock.refuse("toy-backup");
    let mut accounts = mock.production(&fixture);
    assert!(open_and_read(&mut accounts, &["default", "work"]));
    assert!(until(&mut accounts, |accounts| shows(
        accounts,
        "backup",
        "login rejected"
    )));
    quiet(&mut accounts);
    assert!(mock.count("acct-backup") == 1 && mock.refreshes() == 0);
}

#[test]
fn rejected_login_is_asked_only_by_key_or_button() {
    let fixture = Fixture::new();
    fixture.standard();
    let mock = Mock::serve();
    mock.refuse("toy-work");
    mock.refuse("toy-renewed-*");
    let mut accounts = mock.production(&fixture);
    overview(&mut accounts);
    assert!(until(&mut accounts, |accounts| shows(
        accounts,
        "work",
        "login rejected"
    )));
    quiet(&mut accounts);
    let after = mock.count("acct-work");
    assert!(after == 2);

    let card = |accounts: &crate::tui::accounts::Accounts| {
        accounts.codex_card(&crate::monitor::mock_state().into(), SystemTime::now())
    };
    let shown = card(&accounts);
    assert!(matches!(
        shown.content,
        crate::tui::accounts::cards::CardContent::Unusable(ref text) if text == "login rejected"
    ));
    assert!(shown.refresh_source.is_some());

    later(&mut accounts);
    quiet(&mut accounts);
    open_usage(&mut accounts);
    quiet(&mut accounts);
    fixture.select("backup");
    poll(&mut accounts);
    quiet(&mut accounts);
    fixture.select("work");
    later(&mut accounts);
    poll(&mut accounts);
    quiet(&mut accounts);
    assert!(mock.count("acct-work") == after);

    accounts.close();
    later(&mut accounts);
    quiet(&mut accounts);
    accounts.refresh_codex_card();
    assert!(until(&mut accounts, |_| mock.count("acct-work") > after));
    quiet(&mut accounts);
    let button = mock.count("acct-work");

    open_usage(&mut accounts);
    later(&mut accounts);
    accounts.refresh_by_key();
    assert!(until(&mut accounts, |_| mock.count("acct-work") > button));
}

#[test]
fn new_credential_clears_rejection() {
    let fixture = Fixture::new();
    fixture.standard();
    let mock = Mock::serve();
    mock.refuse("toy-backup");
    let mut accounts = mock.production(&fixture);
    open_usage(&mut accounts);
    assert!(until(&mut accounts, |accounts| shows(
        accounts,
        "backup",
        "login rejected"
    )));
    quiet(&mut accounts);

    save(
        &fixture,
        "backup",
        &login("backup-again", Some("acct-backup"), Some("lab@example.com")),
    );
    poll(&mut accounts);
    assert!(!shows(&mut accounts, "backup", "login rejected"));
    later(&mut accounts);
    assert!(until(&mut accounts, |accounts| shows(
        accounts,
        "backup",
        "available"
    )));
    assert!(mock.sent_as("toy-backup-again") == 1);
}

#[test]
fn same_account_rows_share_one_call_for_each_request() {
    let fixture = Fixture::new();
    fixture.standard();
    fixture.default(&login(
        "default",
        Some("acct-work"),
        Some("OPS@example.com"),
    ));
    let mock = Mock::serve();
    let mut accounts = mock.production(&fixture);
    assert!(open_and_read(&mut accounts, &["default", "backup", "work"]));
    quiet(&mut accounts);
    assert!(mock.count("acct-work") == 1);
    assert!(mock.sent_as("toy-work") == 1 && mock.sent_as("toy-default") == 0);

    mock.week("acct-work", 77.0);
    let live = accounts.live.as_mut().unwrap();
    live.age_asks(std::time::Duration::from_secs(6));
    accounts.refresh_by_key();
    quiet(&mut accounts);
    assert!(mock.count("acct-work") == 2);
    assert!(shows(&mut accounts, "default", "77%"));
    assert!(shows(&mut accounts, "work", "77%"));
}

#[test]
fn reopening_usage_joins_recent_chatgpt_calls_and_asks_again_after_five_seconds() {
    let fixture = Fixture::new();
    fixture.standard();
    fixture.home(
        "zeta",
        &login("zeta", Some("acct-zeta"), Some("zeta@example.com")),
    );
    let mock = Mock::serve();
    mock.hold(true);
    let mut accounts = mock.production(&fixture);
    open_usage(&mut accounts);
    assert!(until(&mut accounts, |_| mock.asked().len() == 2));
    for _ in 0..40 {
        accounts.poll_live();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let mut first = mock.asked();
    first.sort();
    assert!(first == ["acct-default", "acct-work"]);
    mock.hold(false);
    assert!(until(&mut accounts, |_| mock.asked().len() == 4));
    quiet(&mut accounts);
    assert!(mock.most_flying() == 2);

    accounts.close();
    open_usage(&mut accounts);
    quiet(&mut accounts);
    assert!(mock.asked().len() == 4);

    accounts.close();
    let live = accounts.live.as_mut().unwrap();
    live.age_asks(std::time::Duration::from_secs(6));
    mock.hold(true);
    open_usage(&mut accounts);
    assert!(until(&mut accounts, |_| mock.asked().len() == 6));
    for _ in 0..40 {
        accounts.poll_live();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(mock.asked().len() == 6);
    mock.hold(false);
    assert!(until(&mut accounts, |_| mock.asked().len() == 8));
    assert!(mock.most_flying() == 2);
}

#[test]
fn a_queued_request_still_runs_when_another_login_of_the_account_takes_over() {
    let fixture = Fixture::new();
    fixture.standard();
    for name in ["zeta", "zulu"] {
        fixture.home(
            name,
            &login(name, Some("acct-zeta"), Some("zeta@example.com")),
        );
    }
    let mock = Mock::serve();
    let mut accounts = mock.production(&fixture);
    open_usage(&mut accounts);
    assert!(until(&mut accounts, |_| mock.asked().len() == 4));
    quiet(&mut accounts);

    let live = accounts.live.as_mut().unwrap();
    live.age_asks(std::time::Duration::from_secs(6));
    mock.hold(true);
    accounts.refresh_by_key();
    assert!(until(&mut accounts, |_| mock.asked().len() == 6));
    fixture.select("zulu");
    poll(&mut accounts);
    mock.hold(false);
    assert!(until(&mut accounts, |_| mock.count("acct-zeta") == 2));
    quiet(&mut accounts);
    assert!(mock.count("acct-zeta") == 2);
}

#[test]
fn new_selection_is_asked_at_once() {
    let fixture = Fixture::new();
    fixture.standard();
    let mock = Mock::serve();
    let mut accounts = mock.production(&fixture);
    overview(&mut accounts);
    assert!(until(&mut accounts, |accounts| shows(
        accounts,
        "work",
        "available"
    )));
    fixture.select("backup");
    poll(&mut accounts);
    assert!(until(&mut accounts, |accounts| shows(
        accounts,
        "backup",
        "available"
    )));
    accounts.live.as_mut().unwrap().expire_chat_floors();
    fixture.select("work");
    poll(&mut accounts);
    quiet(&mut accounts);
    assert!(mock.asked() == ["acct-work", "acct-backup", "acct-work"]);
}

#[test]
fn closing_usage_cancels_other_accounts_only() {
    let fixture = Fixture::new();
    fixture.standard();
    let mock = Mock::serve();
    mock.hold(true);
    let mut accounts = mock.production(&fixture);
    open_usage(&mut accounts);
    assert!(until(&mut accounts, |_| mock.asked().len() == 2));
    accounts.close();
    mock.hold(false);
    assert!(until(&mut accounts, |accounts| shows(
        accounts,
        "work",
        "available"
    )));
    quiet(&mut accounts);
    assert!(!shows(&mut accounts, "default", "available"));
    assert!(mock.count("acct-backup") == 0);
}

#[test]
fn refreshes_on_use_and_rejected_logins_are_never_suggested() {
    let fixture = Fixture::new();
    fixture.standard();
    let mock = Mock::serve();
    mock.week("acct-default", 70.0);
    mock.week("acct-work", 79.0);
    mock.week("acct-backup", 1.0);
    let mut accounts = mock.production(&fixture);
    assert!(open_and_read(&mut accounts, &["default", "backup", "work"]));
    assert!(starred(&mut accounts) == ["backup"]);

    save(
        &fixture,
        "backup",
        &lapsed("acct-backup", "lab@example.com", true),
    );
    poll(&mut accounts);
    assert!(shows(&mut accounts, "backup", "signed in (idle)"));
    assert!(starred(&mut accounts) == ["default"]);

    mock.refuse("toy-backup-again");
    save(
        &fixture,
        "backup",
        &login("backup-again", Some("acct-backup"), Some("lab@example.com")),
    );
    poll(&mut accounts);
    later(&mut accounts);
    assert!(until(&mut accounts, |accounts| shows(
        accounts,
        "backup",
        "login rejected"
    )));
    assert!(until(&mut accounts, |accounts| shows(
        accounts,
        "default",
        "available"
    )));
    assert!(starred(&mut accounts) == ["default"]);

    fixture.override_home(&login("over", Some("acct-over"), None));
    poll(&mut accounts);
    assert!(starred(&mut accounts).is_empty());
}

#[test]
fn codex_card_summary_names_fullest_other_account() {
    let fixture = Fixture::new();
    fixture.standard();
    let mock = Mock::serve();
    mock.week("acct-default", 70.0);
    mock.week("acct-backup", 88.0);
    mock.week("acct-work", 95.0);
    let mut accounts = mock.production(&fixture);
    overview(&mut accounts);
    assert!(until(&mut accounts, |accounts| shows(
        accounts,
        "work",
        "near limit"
    )));
    assert!(line(&accounts, false) == "3 more accounts · press u to check");
    open_usage(&mut accounts);
    assert!(until(&mut accounts, |accounts| {
        shows(accounts, "backup", "near limit") && shows(accounts, "default", "available")
    }));
    assert!(line(&accounts, false) == "3 more · fullest week 88% backup");
    assert!(line(&accounts, true) == "3 more accounts · API key requests 1");

    for name in ["backup", "team", "work"] {
        if name != "work" {
            std::fs::remove_dir_all(fixture.root.join("config/codex-accounts").join(name)).unwrap();
        }
    }
    std::fs::remove_file(fixture.root.join("home/.codex/auth.json")).unwrap();
    poll(&mut accounts);
    assert!(line(&accounts, false) == "1 more accounts · none fresh");
    assert!(line(&accounts, true) == "1 more accounts · API key requests 1");
}

#[test]
fn rejected_refresh_marks_the_login() {
    let fixture = Fixture::new();
    fixture.standard();
    let mock = Mock::serve();
    mock.refuse("toy-work");
    mock.reject_refresh();
    let mut accounts = mock.production(&fixture);
    overview(&mut accounts);
    drain(&mut accounts);
    poll(&mut accounts);
    assert!(shows(&mut accounts, "work", "login rejected"));
    later(&mut accounts);
    quiet(&mut accounts);
    assert!(mock.count("acct-work") == 1 && mock.refreshes() == 1);
}

#[test]
fn login_changed_during_the_attempt_is_not_retried() {
    let fixture = Fixture::new();
    fixture.standard();
    let mock = Mock::serve();
    mock.refuse("toy-work");
    mock.hold(true);
    let mut accounts = mock.production(&fixture);
    overview(&mut accounts);
    assert!(until(&mut accounts, |_| mock.asked().len() == 1));
    save(
        &fixture,
        "work",
        &login("other", Some("acct-other"), Some("other@example.com")),
    );
    mock.hold(false);
    drain(&mut accounts);
    assert!(mock.asked() == ["acct-work"]);
}

#[test]
fn login_lapsed_since_the_roster_read_sends_nothing() {
    let fixture = Fixture::new();
    fixture.standard();
    let mock = Mock::serve();
    let mut accounts = mock.production(&fixture);
    save(
        &fixture,
        "backup",
        &lapsed("acct-backup", "lab@example.com", true),
    );
    open_usage(&mut accounts);
    drain(&mut accounts);
    assert!(mock.count("acct-default") == 1 && mock.count("acct-work") == 1);
    assert!(mock.count("acct-backup") == 0);
}

#[test]
fn success_clears_the_rejection_mark() {
    let fixture = Fixture::new();
    fixture.standard();
    let mock = Mock::serve();
    let mut accounts = mock.production(&fixture);
    reject_backup_then_allow(&mock, &mut accounts);
    assert!(mock.count("acct-backup") == 2);
    assert!(shows(&mut accounts, "backup", "available"));
}

#[test]
fn success_by_key_is_not_asked_again_before_due() {
    let fixture = Fixture::new();
    fixture.standard();
    let mock = Mock::serve();
    let mut accounts = mock.production(&fixture);
    reject_backup_then_allow(&mock, &mut accounts);
    assert!(mock.count("acct-backup") == 2);
    accounts.live.as_mut().unwrap().expire_chat_floors();
    quiet(&mut accounts);
    assert!(mock.count("acct-backup") == 2);
}

#[test]
fn next_row_of_the_account_sends_after_a_rejection() {
    let fixture = Fixture::new();
    twin_of_work(&fixture);
    fixture.select("backup");
    let mock = Mock::serve();
    mock.refuse("toy-default");
    let mut accounts = mock.production(&fixture);
    open_usage(&mut accounts);
    assert!(until(&mut accounts, |accounts| shows(
        accounts,
        "default",
        "login rejected"
    )));
    quiet(&mut accounts);
    assert!(mock.sent_as("toy-default") == 1 && mock.sent_as("toy-work") == 0);
    later(&mut accounts);
    assert!(until(&mut accounts, |accounts| shows(
        accounts,
        "work",
        "available"
    )));
    quiet(&mut accounts);
    assert!(mock.sent_as("toy-default") == 1 && mock.sent_as("toy-work") == 1);
}

#[test]
fn usable_twin_of_a_rejected_row_can_be_suggested() {
    let fixture = Fixture::new();
    twin_of_work(&fixture);
    fixture.select("backup");
    let mock = Mock::serve();
    mock.refuse("toy-default");
    mock.week("acct-backup", 70.0);
    let mut accounts = mock.production(&fixture);
    open_usage(&mut accounts);
    assert!(until(&mut accounts, |accounts| shows(
        accounts,
        "default",
        "login rejected"
    )));
    quiet(&mut accounts);
    later(&mut accounts);
    assert!(until(&mut accounts, |accounts| {
        shows(accounts, "work", "available") && shows(accounts, "backup", "available")
    }));
    assert!(starred(&mut accounts) == ["work"]);
}

#[test]
fn card_summary_never_names_the_account_in_use() {
    let fixture = Fixture::new();
    twin_of_work(&fixture);
    let mock = Mock::serve();
    mock.week("acct-work", 95.0);
    mock.week("acct-backup", 10.0);
    let mut accounts = mock.production(&fixture);
    open_usage(&mut accounts);
    assert!(until(&mut accounts, |accounts| {
        shows(accounts, "default", "near limit") && shows(accounts, "backup", "available")
    }));
    assert!(line(&accounts, false) == "3 more · fullest week 10% backup");
}

#[test]
fn override_at_the_default_home_keeps_card_numbers_while_refreshing() {
    let fixture = Fixture::new();
    fixture.standard();
    unsafe { std::env::set_var("CODEX_HOME", fixture.root.join("home/.codex")) };
    let mock = Mock::serve();
    let mut accounts = mock.production(&fixture);
    overview(&mut accounts);
    drain(&mut accounts);
    assert!(card_numbers(&accounts));
    mock.hold(true);
    later(&mut accounts);
    assert!(until(&mut accounts, |_| mock.asked().len() == 2));
    assert!(card_numbers(&accounts));
    mock.hold(false);
    drain(&mut accounts);
}
