use super::test_support::*;
use super::usage_mock::{Mock, quiet, shows, until};
use crate::codex_accounts::test_support::{login, private_file};
use crate::config::codex_auth::AuthSource;
use crate::monitor::snapshot::MonitorSnapshot;
use crate::tui::MonitorApp;
use crate::tui::accounts::quick::TestRoster;
use crate::tui::accounts::{Accounts, ChatContext};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use std::sync::atomic::Ordering;
use std::time::SystemTime;

fn usage() -> Usage {
    Usage::serve(window(91.0, 18_000, 2_520), window(55.0, 604_800, 183_600))
}

fn opened(fixture: &Fixture, usage: &Usage) -> Accounts {
    let mut accounts = fixture.accounts(fixture.provider(usage), usage);
    open(&mut accounts);
    let signed_in: Vec<String> = accounts
        .chat
        .as_ref()
        .unwrap()
        .view
        .rows
        .iter()
        .filter(|row| row.state == crate::codex_accounts::view::State::SignedIn)
        .map(|row| row.name.clone())
        .collect();
    assert!(!signed_in.is_empty());
    assert!(settle(&mut accounts, |buffer| {
        let pane = chat(buffer);
        signed_in
            .iter()
            .all(|name| row_of(&pane, name).contains("91%"))
    }));
    accounts
}

fn title_row(lines: &[String], title: &str) -> Option<usize> {
    lines.iter().position(|line| line.contains(title))
}

fn highlighted(accounts: &mut Accounts, title: &str) -> Vec<String> {
    let buffer = render(accounts, 120, 30);
    let lines = lines(&buffer);
    let Some(top) = title_row(&lines, title) else {
        return Vec::new();
    };
    let end = top + table(&buffer, title).len();
    (top + 1..end)
        .filter(|&y| buffer[(4, y as u16)].bg == crate::tui::SELECTED_BG)
        .map(|y| lines[y].clone())
        .collect()
}

fn focused_name(accounts: &mut Accounts) -> (String, String) {
    let pick = |rows: Vec<String>| {
        rows.first()
            .map(|row| {
                row.trim_start_matches(['│', ' ', '●', '★'])
                    .split_whitespace()
                    .next()
                    .unwrap_or_default()
                    .to_owned()
            })
            .unwrap_or_default()
    };
    (
        pick(highlighted(accounts, "Claude profiles")),
        pick(highlighted(accounts, "ChatGPT accounts")),
    )
}

#[test]
fn tables_stack_at_every_width() {
    let fixture = Fixture::new();
    fixture.standard();
    let usage = usage();
    let mut accounts = opened(&fixture, &usage);
    for width in [60, 120, 180, 240] {
        let buffer = render(&mut accounts, width, 30);
        let lines = lines(&buffer);
        let claude = title_row(&lines, "Claude profiles");
        let chat = title_row(&lines, "ChatGPT accounts");
        assert!(claude == Some(0) && chat == Some(7), "{width}");
        let right = width - 1;
        assert!(buffer[(right, 7)].symbol() == "╮", "{width}");
    }
    let mut plain = Accounts::new(true);
    let buffer = render(&mut plain, 200, 20);
    let lines = lines(&buffer);
    let chat = title_row(&lines, "ChatGPT subscription");
    assert!(chat.is_some_and(|y| y > 0 && lines[y].starts_with('╭')));
}

#[test]
fn table_without_focus_shrinks_first() {
    let fixture = Fixture::new();
    fixture.standard();
    let usage = usage();
    let mut accounts = opened(&fixture, &usage);
    let heights = |accounts: &mut Accounts, height| {
        let buffer = render(accounts, 120, height);
        (table(&buffer, "Claude profiles").len(), chat(&buffer).len())
    };
    assert!(heights(&mut accounts, 16) == (7, 9));
    assert!(heights(&mut accounts, 13) == (7, 6));
    assert!(heights(&mut accounts, 10) == (6, 4));
    assert!(heights(&mut accounts, 7) == (7, 0));
    for _ in 0..3 {
        accounts.down();
    }
    assert!(heights(&mut accounts, 13) == (4, 9));
    assert!(heights(&mut accounts, 7) == (0, 7));
}

#[test]
fn arrows_cross_from_claude_to_chatgpt_rows() {
    let fixture = Fixture::new();
    fixture.standard();
    let usage = usage();
    let mut accounts = opened(&fixture, &usage);
    let buttons = |accounts: &mut Accounts| {
        let buffer = render(accounts, 120, 30);
        (
            table(&buffer, "Claude profiles")
                .iter()
                .any(|line| line.contains("[R Refresh]")),
            chat(&buffer)
                .iter()
                .any(|line| line.contains("[R Refresh]")),
        )
    };
    let on = |claude: &str, chat: &str| (claude.to_owned(), chat.to_owned());
    assert!(focused_name(&mut accounts) == on("default", ""));
    assert!(buttons(&mut accounts) == (true, false));
    accounts.down();
    assert!(focused_name(&mut accounts) == on("backup", ""));
    accounts.down();
    assert!(focused_name(&mut accounts) == on("", "default"));
    assert!(buttons(&mut accounts) == (false, true));
    for name in ["backup", "team", "work", "work"] {
        accounts.down();
        assert!(focused_name(&mut accounts) == on("", name));
    }
    for name in ["team", "backup", "default"] {
        accounts.up();
        assert!(focused_name(&mut accounts) == on("", name));
    }
    accounts.up();
    assert!(focused_name(&mut accounts) == on("backup", ""));
    accounts.down();
    accounts.down();
    fixture.select("work");
    std::fs::remove_dir_all(fixture.root.join("config/codex-accounts/backup")).unwrap();
    accounts.expire_chat_check();
    accounts.poll_live();
    assert!(focused_name(&mut accounts) == on("", "work"));
    let mut app = crate::tui::mouse_tests::app_for_accounts_test(accounts);
    let state: MonitorSnapshot = crate::monitor::mock_state().into();
    for code in ['a', 'l', 'd', 's'] {
        app.handle_key(
            KeyEvent::new(KeyCode::Char(code), KeyModifiers::NONE),
            &state,
        );
        assert!(!app.accounts.confirming() && !app.accounts.typing());
    }
    app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), &state);
    assert!(!app.accounts.confirming());
}

fn left_click(app: &mut MonitorApp, (column, row): (u16, u16)) {
    let state: MonitorSnapshot = crate::monitor::mock_state().into();
    for kind in [
        MouseEventKind::Down(MouseButton::Left),
        MouseEventKind::Up(MouseButton::Left),
    ] {
        let mut targets = Default::default();
        crate::tui::tests::draw(120, 44, |frame| {
            targets = crate::tui::render_at(
                frame,
                app,
                &state,
                SystemTime::now(),
                jiff::tz::TimeZone::UTC,
            );
        });
        app.handle_mouse(
            MouseEvent {
                kind,
                column,
                row,
                modifiers: KeyModifiers::NONE,
            },
            &state,
            &targets,
        );
    }
}

#[test]
fn click_in_other_table_lands_on_selected_row() {
    let fixture = Fixture::new();
    fixture.standard();
    let usage = usage();
    let mut accounts = opened(&fixture, &usage);
    assert!(settle(&mut accounts, |_| usage
        .calls
        .load(Ordering::SeqCst)
        == 3));
    let calls = usage.calls.load(Ordering::SeqCst);
    let mut app = crate::tui::mouse_tests::app_for_accounts_test(accounts);
    let position = |app: &mut MonitorApp, title: &str, needle: &str| {
        let state: MonitorSnapshot = crate::monitor::mock_state().into();
        let buffer = crate::tui::tests::draw(120, 44, |frame| {
            crate::tui::render_at(
                frame,
                app,
                &state,
                SystemTime::now(),
                jiff::tz::TimeZone::UTC,
            );
        });
        let lines = lines(&buffer);
        let top = title_row(&lines, title).unwrap_or_default();
        let y = (top..lines.len())
            .find(|&y| lines[y].contains(needle))
            .unwrap_or_default();
        (6, y as u16)
    };
    let at = position(&mut app, "ChatGPT accounts", "STATUS");
    left_click(&mut app, at);
    assert!(focused_name(&mut app.accounts).1 == "work");
    let at = position(&mut app, "ChatGPT accounts", "team");
    left_click(&mut app, at);
    assert!(focused_name(&mut app.accounts).1 == "team");
    let at = position(&mut app, "Claude profiles", "PROFILE");
    left_click(&mut app, at);
    assert!(focused_name(&mut app.accounts).0 == "default");
    let top = position(&mut app, "ChatGPT accounts", "ChatGPT accounts");
    left_click(&mut app, top);
    assert!(focused_name(&mut app.accounts).1 == "work");
    assert!(usage.calls.load(Ordering::SeqCst) == calls);
}

#[test]
fn value_hides_when_binding_changes() {
    let fixture = Fixture::new();
    fixture.standard();
    let usage = usage();
    let mut accounts = opened(&fixture, &usage);
    let shown = |accounts: &mut Accounts| {
        let pane = chat(&render(accounts, 120, 30));
        let card = accounts.codex_card(&crate::monitor::mock_state().into(), SystemTime::now());
        (
            row_of(&pane, "work").contains("91%"),
            matches!(
                card.content,
                crate::tui::accounts::cards::CardContent::Windows { .. }
            ),
        )
    };
    let change = |accounts: &mut Accounts, email: &str| {
        fixture.home("work", &login("work", Some("acct-work"), Some(email)));
        accounts.expire_chat_check();
        accounts.poll_live();
    };
    assert!(shown(&mut accounts) == (true, true));
    change(&mut accounts, "other@example.com");
    assert!(shown(&mut accounts) == (false, false));
    change(&mut accounts, "OPS@example.com");
    assert!(shown(&mut accounts) == (true, true));
}

#[test]
fn value_hides_when_default_directory_is_replaced() {
    let fixture = Fixture::new();
    fixture.standard();
    fixture.select("default");
    let usage = usage();
    let mut accounts = opened(&fixture, &usage);
    let shown = |accounts: &mut Accounts| {
        row_of(&chat(&render(accounts, 120, 30)), "default").contains("91%")
    };
    assert!(shown(&mut accounts));
    let directory = fixture.root.join("home/.codex");
    let path = directory.join("auth.json");
    let kept = std::fs::read(&path).unwrap();
    std::fs::rename(&directory, fixture.root.join("home/.codex.old")).unwrap();
    std::fs::create_dir(&directory).unwrap();
    private_file(&path, &kept);
    accounts.expire_chat_check();
    accounts.poll_live();
    assert!(!shown(&mut accounts));
}

#[test]
fn codex_card_title_names_login_in_use() {
    let fixture = Fixture::new();
    fixture.standard();
    let usage = usage();
    let mut accounts = opened(&fixture, &usage);
    let title = |accounts: &Accounts| {
        accounts
            .codex_card(&crate::monitor::mock_state().into(), SystemTime::now())
            .title
    };
    assert!(title(&accounts) == "Codex · work");
    fixture.select("backup");
    accounts.expire_chat_check();
    accounts.poll_live();
    assert!(title(&accounts) == "Codex · backup");
    fixture.override_home(&login("over", Some("acct-work"), None));
    accounts.expire_chat_check();
    accounts.poll_live();
    assert!(title(&accounts) == "Codex · (override)");
}

#[test]
fn selection_from_another_terminal_appears() {
    let fixture = Fixture::new();
    fixture.standard();
    let usage = usage();
    let mut accounts = opened(&fixture, &usage);
    accounts.action_key('a');
    assert!(accounts.typing());
    fixture.select("backup");
    accounts.expire_chat_check();
    accounts.poll_live();
    let pane = chat(&render(&mut accounts, 120, 30));
    assert!(row_of(&pane, "backup").starts_with("│●"));
    assert!(!row_of(&pane, "work").starts_with("│●"));
    assert!(pane[0].contains("● Selected: backup"));
    assert!(accounts.typing());
}

#[test]
fn usage_starts_after_the_login_is_repaired() {
    let fixture = Fixture::new();
    fixture.standard();
    fixture.home("work", &lapsed("acct-work", "ops@example.com", false));
    let mock = Mock::serve();
    let mut accounts = mock.production(&fixture);
    accounts.open_live();
    quiet(&mut accounts);
    assert!(mock.count("acct-work") == 0);

    fixture.home(
        "work",
        &login("work", Some("acct-work"), Some("ops@example.com")),
    );
    accounts.expire_chat_check();
    accounts.live.as_mut().unwrap().expire_chat_timers();

    assert!(until(&mut accounts, |accounts| shows(
        accounts,
        "work",
        "available"
    )));
    assert!(mock.count("acct-work") == 1);
}

#[test]
fn claude_focus_survives_failed_load_and_session_switch() {
    let fixture = Fixture::new();
    fixture.standard();
    let usage = usage();
    let mut accounts = opened(&fixture, &usage);
    let identities = |names: &[&str]| {
        names
            .iter()
            .map(|name| ((*name).to_owned(), format!("id-{name}")))
            .collect::<std::collections::BTreeMap<_, _>>()
    };
    let load = |accounts: &mut Accounts, names: &[&str]| {
        accounts.load_roster_with(false, || {
            Ok((
                names.iter().map(|name| (*name).to_owned()).collect(),
                identities(names),
                "default".into(),
                false,
            ))
        });
    };
    load(&mut accounts, &["default", "backup"]);
    accounts.down();
    assert!(focused_name(&mut accounts).0 == "backup");

    accounts.load_roster_with(false, || Err(anyhow::anyhow!("toy")));
    load(&mut accounts, &["added", "default", "backup"]);
    assert!(focused_name(&mut accounts).0 == "backup");

    let names = ["default", "added", "late", "backup"];
    accounts.apply_test_roster(
        names.map(str::to_owned).to_vec(),
        identities(&names),
        "default",
    );
    assert!(focused_name(&mut accounts).0 == "backup");

    for _ in 0..2 {
        accounts.down();
    }
    let held = focused_name(&mut accounts);
    assert!(held.0.is_empty() && !held.1.is_empty());
    accounts.apply_test_roster(
        (0..8).map(|n| format!("p{n}")).collect(),
        Default::default(),
        "p0",
    );
    assert!(focused_name(&mut accounts) == held);
}

fn mouse(
    app: &mut MonitorApp,
    kind: MouseEventKind,
    at: (u16, u16),
    targets: &crate::tui::mouse::MouseTargets,
) {
    let state: MonitorSnapshot = crate::monitor::mock_state().into();
    app.handle_mouse(
        MouseEvent {
            kind,
            column: at.0,
            row: at.1,
            modifiers: KeyModifiers::NONE,
        },
        &state,
        targets,
    );
}

#[test]
fn row_click_release_checks_the_binding_again() {
    for changed in [false, true] {
        let fixture = Fixture::new();
        fixture.standard();
        let usage = usage();
        let accounts = opened(&fixture, &usage);
        let mut app = crate::tui::mouse_tests::app_for_accounts_test(accounts);
        let state: MonitorSnapshot = crate::monitor::mock_state().into();
        let mut targets = Default::default();
        let buffer = crate::tui::tests::draw(120, 44, |frame| {
            targets = crate::tui::render_at(
                frame,
                &mut app,
                &state,
                SystemTime::now(),
                jiff::tz::TimeZone::UTC,
            );
        });
        let y = lines(&buffer)
            .iter()
            .position(|line| line.contains("backup") && line.contains("lab@example.com"))
            .unwrap_or_default() as u16;
        mouse(
            &mut app,
            MouseEventKind::Down(MouseButton::Left),
            (6, y),
            &targets,
        );
        if changed {
            fixture.home(
                "backup",
                &login("backup", Some("acct-other"), Some("lab@example.com")),
            );
            app.accounts.expire_chat_check();
            app.accounts.poll_live();
        }
        mouse(
            &mut app,
            MouseEventKind::Up(MouseButton::Left),
            (6, y),
            &targets,
        );
        let moved = focused_name(&mut app.accounts).1 == "backup";
        assert!(moved != changed, "{changed}");
    }
}

#[test]
fn chat_rows_and_message_line_are_separate_selectable_regions() {
    use crate::tui::monitor_selection::RegionId;
    let fixture = Fixture::new();
    fixture.standard();
    let usage = usage();
    let mut accounts = opened(&fixture, &usage);
    let buffer = render(&mut accounts, 120, 30);
    let lines = lines(&buffer);
    let regions = accounts.selection_regions();
    let rows = regions.iter().find_map(|(id, area, _)| match id {
        RegionId::ChatRows(rows) => Some((rows.len(), *area)),
        _ => None,
    });
    let message = regions
        .iter()
        .find(|(id, ..)| *id == RegionId::ChatMessage)
        .map(|(_, area, _)| *area);

    assert!(rows.is_some_and(|(count, area)| {
        count == 4 && area.height == 4 && lines[usize::from(area.y)].contains("default")
    }));
    assert!(message.is_some_and(|area| {
        area.height == 1 && lines[usize::from(area.y)].contains("work · ops@example.com")
    }));
}

#[test]
fn first_load_leaves_focus_on_claude() {
    let fixture = Fixture::new();
    fixture.standard();
    let usage = usage();
    for first_fails in [false, true] {
        let mut accounts = Accounts::new(true);
        accounts.configure_chat(Some(ChatContext {
            runtime: fixture.runtime.handle().clone(),
            provider: fixture.provider(&usage),
            sources: vec![AuthSource::ChatGpt],
            monitor: Default::default(),
            endpoint: Some(usage.endpoint.clone()),
        }));
        let mut fails = first_fails;
        accounts.test_roster = TestRoster::Custom(Box::new(move || {
            if std::mem::take(&mut fails) {
                anyhow::bail!("toy");
            }
            Ok((
                vec!["default".into(), "backup".into()],
                Default::default(),
                "default".into(),
                false,
            ))
        }));
        accounts.enter();
        if first_fails {
            accounts.enter();
        }
        let focused = focused_name(&mut accounts);
        assert!(
            focused == ("default".to_owned(), String::new()),
            "{first_fails}"
        );
    }
}
