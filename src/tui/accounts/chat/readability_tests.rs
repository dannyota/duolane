use super::test_support::*;
use super::usage_mock::*;
use crate::codex_accounts::test_support::{chmod, login};
use crate::config::codex_auth::AuthSource;
use crate::tui::usage_limits::display::UsageDisplay;
use std::time::{Duration, SystemTime};

fn settled(fixture: &Fixture, usage: &Usage, names: &[&str]) -> crate::tui::accounts::Accounts {
    let mut accounts = fixture.accounts(fixture.provider(usage), usage);
    open(&mut accounts);
    assert!(settle(&mut accounts, |buffer| {
        names
            .iter()
            .all(|name| row_of(&chat(buffer), name).contains("91%"))
    }));
    accounts
}

fn usage() -> Usage {
    Usage::serve(window(91.9, 18_000, 2_520), window(55.0, 604_800, 183_600))
}

fn message(accounts: &mut crate::tui::accounts::Accounts, width: u16) -> String {
    let pane = chat(&render(accounts, width, 30));
    pane[pane.len() - 2].trim_matches(['│', ' ']).to_owned()
}

#[test]
fn message_line_names_the_times_the_columns_drop() {
    let fixture = Fixture::new();
    fixture.standard();
    let usage = usage();
    let mut accounts = settled(&fixture, &usage, &["default", "backup", "work"]);
    for _ in 0..2 {
        accounts.down();
    }
    assert!(message(&mut accounts, 120) == "default · dev@example.com");
    assert!(
        message(&mut accounts, 60) == "dev@example.com · 5H resets in 42m, WEEK 2d3h · seen now"
    );
    assert!(message(&mut accounts, 52) == "dev@example.com · 5H resets in 42m, WEEK 2d3h");
}

#[test]
fn suggested_row_ends_its_message_line_with_the_reason() {
    let fixture = Fixture::new();
    fixture.standard();
    let usage = usage();
    let mut accounts = settled(&fixture, &usage, &["default", "backup", "work"]);
    for _ in 0..5 {
        accounts.down();
    }
    assert!(row_of(&chat(&render(&mut accounts, 120, 30)), "work").starts_with("│●★"));
    assert!(message(&mut accounts, 120) == "work · ops@example.com · ★ suggested: most room");
    assert!(message(&mut accounts, 60) == "5H resets in 42m, WEEK 2d3h · ★ suggested: most room");
}

#[test]
fn legend_names_the_suggestion_only_when_a_row_has_the_mark() {
    let fixture = Fixture::new();
    fixture.standard();
    fixture.select("ghost");
    let usage = usage();
    let mut accounts = fixture.accounts(fixture.provider(&usage), &usage);
    open(&mut accounts);
    let top =
        |accounts: &mut crate::tui::accounts::Accounts| chat(&render(accounts, 120, 30))[0].clone();
    assert!(top(&mut accounts).contains("● Selected: none"));
    assert!(!top(&mut accounts).contains('★'));
    assert!(settle(&mut accounts, |buffer| {
        row_of(&chat(buffer), "default").contains("91%")
    }));
    assert!(top(&mut accounts).contains("● Selected: none  ★ Suggested"));
}

#[test]
fn codex_card_asks_for_u_while_an_account_is_not_fresh() {
    let fixture = Fixture::new();
    fixture.standard();
    let mock = Mock::serve();
    mock.week("acct-backup", 88.0);
    let mut accounts = mock.production(&fixture);
    let line = |accounts: &crate::tui::accounts::Accounts, later: u64| {
        let mut snapshot: crate::monitor::snapshot::MonitorSnapshot =
            crate::monitor::mock_state().into();
        snapshot.active.clear();
        snapshot.recent.clear();
        accounts
            .codex_card(&snapshot, SystemTime::now() + Duration::from_secs(later))
            .extra_line
            .unwrap_or_default()
    };
    overview(&mut accounts);
    drain(&mut accounts);
    assert!(line(&accounts, 0) == "3 more accounts · press u to check");
    accounts.open_live();
    assert!(until(&mut accounts, |accounts| {
        shows(accounts, "backup", "near limit") && shows(accounts, "default", "available")
    }));
    assert!(line(&accounts, 0) == "3 more · fullest week 88% backup");
    assert!(line(&accounts, 16 * 60) == "3 more accounts · press u to check");
    accounts.display = UsageDisplay::Left;
    assert!(line(&accounts, 0) == "3 more · lowest week 12% left backup");
}

#[test]
fn override_marks_its_own_row_and_dims_the_selected_one() {
    let fixture = Fixture::new();
    fixture.standard();
    fixture.override_home(&login("over", Some("acct-over"), Some("over@example.com")));
    let usage = usage();
    let mut accounts = settled(&fixture, &usage, &["(override)", "work"]);
    let buffer = render(&mut accounts, 80, 30);
    let lines = lines(&buffer);
    let dot = |name: &str| {
        let row = row_of(&chat(&buffer), name);
        let y = lines.iter().position(|line| *line == row).unwrap() as u16;
        let cell = &buffer[(1, y)];
        (cell.symbol() != " ").then(|| (cell.symbol().to_owned(), cell.fg))
    };
    assert!(dot("(override)") == Some(("●".to_owned(), crate::tui::GREEN)));
    assert!(dot("work") == Some(("○".to_owned(), crate::tui::DIM)));
    assert!(chat(&buffer)[0].contains("○ Selected: work, ignored"));
    assert!(dot("default").is_none());
    assert!(message(&mut accounts, 60) == "! unset CODEX_HOME and restart duolane serve");
}

#[test]
fn one_line_band_shows_the_override_variable_whole() {
    let fixture = Fixture::new();
    fixture.standard();
    fixture.override_home(&login("over", Some("acct-over"), None));
    let usage = usage();
    let accounts = settled(&fixture, &usage, &["(override)"]);
    let mut app = crate::tui::mouse_tests::app();
    app.accounts = accounts;
    app.accounts.close();
    let state: crate::monitor::snapshot::MonitorSnapshot = crate::monitor::mock_state().into();
    let buffer = crate::tui::tests::draw(100, 30, |frame| {
        crate::tui::render(frame, &mut app, &state);
    });
    assert!(
        lines(&buffer)
            .iter()
            .any(|line| line.contains("Codex · CODEX_HOME "))
    );
}

#[test]
fn override_table_without_focus_describes_the_login_in_use() {
    let fixture = Fixture::new();
    fixture.standard();
    fixture.override_home(&login("over", Some("acct-over"), Some("over@example.com")));
    let usage = usage();
    let mut accounts = settled(&fixture, &usage, &["(override)", "work"]);
    let buffer = render(&mut accounts, 120, 30);
    let pane = chat(&buffer);
    let text = pane[pane.len() - 2].trim_matches(['│', ' ']).to_owned();
    assert!(text == "(override) · over@example.com · ! unset CODEX_HOME and restart duolane serve");
    let y = lines(&buffer)
        .iter()
        .position(|line| line.contains("! unset CODEX_HOME"))
        .unwrap() as u16;
    let x = (0..buffer.area.width)
        .find(|x| buffer[(*x, y)].symbol() == "!")
        .unwrap();
    assert!(buffer[(x, y)].fg == crate::tui::YELLOW);
}

#[test]
fn line_that_still_does_not_fit_ends_with_an_ellipsis() {
    let fixture = Fixture::new();
    fixture.standard();
    fixture.override_home(&login("over", Some("acct-over"), Some("over@example.com")));
    let usage = usage();
    let mut accounts = settled(&fixture, &usage, &["(override)", "work"]);
    let narrow = lines(&render(&mut accounts, 40, 30));
    assert!(
        narrow
            .iter()
            .any(|line| line.trim_matches(['│', ' ']) == "! unset CODEX_HOME and restart duola…")
    );
}

#[test]
fn next_step_stays_whole_on_a_narrow_message_line() {
    let fixture = Fixture::new();
    fixture.standard();
    let usage = usage();
    let mut accounts = settled(&fixture, &usage, &["default", "backup", "work"]);
    for _ in 0..4 {
        accounts.down();
    }
    assert!(
        message(&mut accounts, 60) == "select it to refresh the login and see its limits",
        "{}",
        message(&mut accounts, 60).len()
    );
}

#[test]
fn an_unusable_earlier_twin_leaves_the_mark_to_the_usable_one() {
    let twin = ("acct-work", "ops@example.com");
    let expired = lapsed(twin.0, twin.1, false);
    for default in [lapsed(twin.0, twin.1, true), expired] {
        let fixture = Fixture::new();
        fixture.standard();
        fixture.default(&default);
        fixture.select("backup");
        let mock = Mock::serve();
        mock.week("acct-backup", 88.0);
        let mut accounts = mock.production(&fixture);
        accounts.open_live();
        quiet(&mut accounts);
        let twin = accounts.chat.as_ref().unwrap().view.row("work").cloned();
        assert!(twin.is_some_and(|row| row.same_as.as_deref() == Some("default")));
        assert!(pane_row(&mut accounts, "work").starts_with("│ ★"));
    }
}

const LIST: &str = "run duolane codex accounts list";

#[test]
fn file_error_row_keeps_its_reason_and_its_next_step() {
    let fixture = Fixture::new();
    fixture.standard();
    let path = fixture.home("backup", &login("backup", Some("acct-backup"), None));
    chmod(&path.join("auth.json"), 0o644);
    let usage = usage();
    let mut accounts = settled(&fixture, &usage, &["default", "work"]);
    for _ in 0..3 {
        accounts.down();
    }
    for (width, reason) in [
        (60, "unsafe file permi…"),
        (80, "unsafe file permissions (mode 0644): …"),
        (120, "unsafe file permissions (mode 0644): /"),
    ] {
        let shown = message(&mut accounts, width);
        assert!(shown.ends_with(&format!("… · {LIST}")), "{width}");
        assert!(shown.starts_with(reason.trim_end_matches('…')), "{width}");
    }
    let whole = message(&mut accounts, 900);
    assert!(whole.starts_with("backup · unknown · cannot read \"") && whole.ends_with(LIST));
    assert!(whole.contains("; use `chmod -- 600 "));
}

#[test]
fn selection_failure_that_does_not_fit_ends_with_the_next_step() {
    let fixture = Fixture::new();
    fixture.standard();
    let usage = usage();
    let mut accounts = settled(&fixture, &usage, &["default", "backup", "work"]);
    fixture.select("ghost");
    poll(&mut accounts);
    let shown = message(&mut accounts, 60);
    assert!(shown == format!("Codex account ghost is… · {LIST}"));
    let shown = message(&mut accounts, 80);
    assert!(
        shown == "Codex account ghost is not signed in; run duolane codex accounts login ghost"
    );

    fixture.select("work");
    let path = fixture.root.join("config/codex-accounts/work/auth.json");
    chmod(&path, 0o644);
    poll(&mut accounts);
    for width in [60, 80, 120] {
        let shown = message(&mut accounts, width);
        assert!(shown.starts_with("unsafe file permi") && shown.ends_with(LIST));
    }
}

#[test]
fn a_line_too_long_for_the_account_drops_the_name() {
    let fixture = Fixture::new();
    fixture.standard();
    let email = format!("{}@example.com", "a".repeat(52));
    fixture.home(
        "backup",
        &login("backup", Some("acct-backup"), Some(&email)),
    );
    let usage = usage();
    let mut accounts = settled(&fixture, &usage, &["default", "backup", "work"]);
    for _ in 0..3 {
        accounts.down();
    }
    assert!(message(&mut accounts, 80) == format!("backup · {email}"));
    assert!(message(&mut accounts, 72) == email);
}

#[test]
fn accounts_views_need_the_chatgpt_source() {
    for (source, shown) in [(AuthSource::ApiKey, false), (AuthSource::ChatGpt, true)] {
        let fixture = Fixture::new();
        fixture.standard();
        let usage = usage();
        let provider = fixture.provider(&usage);
        let mut accounts = fixture.with_sources(provider, Some(usage.endpoint.clone()), source);
        open(&mut accounts);
        assert!(accounts.chat_configured == shown && accounts.chat.is_some() == shown);
        let screen = lines(&render(&mut accounts, 120, 30));
        let has = |text: &str| screen.iter().any(|line| line.contains(text));
        assert!(has("ChatGPT accounts") == shown && has("ChatGPT"));
        let state = crate::monitor::mock_state().into();
        let card = accounts.codex_card(&state, SystemTime::now());
        assert!(card.title.contains("work") == shown);
        quiet(&mut accounts);
        assert!((usage.calls.load(std::sync::atomic::Ordering::SeqCst) > 0) == shown);
    }
}
