use super::test_support::*;
use crate::codex_accounts::test_support::{jwt, login};
use crate::providers::codex::CodexProvider;
use crate::providers::codex::live_usage::{
    LiveChatGptFailure, LiveChatGptUsage, LiveChatGptWindow, LoginRecord,
};
use crate::providers::codex::translate::reasoning_signature::ReasoningAccount;
use crate::tui::accounts::live_usage::{ChatAsk, ChatReply};
use serde_json::json;
use std::sync::atomic::Ordering;

fn usage() -> Usage {
    Usage::serve(window(91.9, 18_000, 2_520), window(55.0, 604_800, 183_600))
}

fn table_at(width: u16) -> Vec<String> {
    let fixture = Fixture::new();
    fixture.standard();
    let usage = usage();
    let mut accounts = fixture.accounts(fixture.provider(&usage), &usage);
    open(&mut accounts);
    assert!(settle(&mut accounts, |buffer| {
        ["default", "backup", "work"]
            .iter()
            .all(|name| row_of(&chat(buffer), name).contains("91%"))
    }));
    for _ in 0..5 {
        accounts.down();
    }
    chat(&render(&mut accounts, width, 30))
}

fn expected(lines: &[&str]) -> Vec<String> {
    lines.iter().map(|line| (*line).to_owned()).collect()
}

#[test]
fn accounts_table_snapshot_120() {
    let actual = table_at(120);
    assert!(
        actual
            == expected(&[
                "╭ ChatGPT accounts ───────────────────────────────────────────────────────────────────── ● Selected: work  ★ Suggested ╮",
                "│   NAME     ACCOUNT           5H                       WEEK                     STATUS            SEEN                │",
                "│ ★ default  dev@example.com   █████┃█  91% ! 42m       ███░┃░░  55% 2d3h        near limit        now                 │",
                "│   backup   lab@example.com   █████┃█  91% ! 42m       ███░┃░░  55% 2d3h        near limit        now                 │",
                "│   team     dev@team.example  -                        -                        refreshes on use  -                   │",
                "│●  work     ops@example.com   █████┃█  91% ! 42m       ███░┃░░  55% 2d3h        near limit        now                 │",
                "│ [R Refresh]                                                                                                          │",
                "│ work · ops@example.com                                                                                               │",
                "╰──────────────────────────────────────────────────────────────────────────────────────────────────────────────────────╯",
            ]),
        "{}",
        actual.len()
    );
}

#[test]
fn accounts_table_snapshot_80() {
    let actual = table_at(80);
    assert!(
        actual
            == expected(&[
                "╭ ChatGPT accounts ───────────────────────────── ● Selected: work  ★ Suggested ╮",
                "│   NAME     5H               WEEK             STATUS            SEEN          │",
                "│ ★ default   91% ! 42m        55% 2d3h        near limit        now           │",
                "│   backup    91% ! 42m        55% 2d3h        near limit        now           │",
                "│   team     -                -                refreshes on use  -             │",
                "│●  work      91% ! 42m        55% 2d3h        near limit        now           │",
                "│ [R Refresh]                                                                  │",
                "│ work · ops@example.com                                                       │",
                "╰──────────────────────────────────────────────────────────────────────────────╯",
            ]),
        "{}",
        actual.len()
    );
}

#[test]
fn accounts_table_snapshot_60() {
    let actual = table_at(60);
    assert!(
        actual
            == expected(&[
                "╭ ChatGPT accounts ───────── ● Selected: work  ★ Suggested ╮",
                "│   NAME     5H         WEEK       STATUS                  │",
                "│ ★ default   91% !      55%       near limit              │",
                "│   backup    91% !      55%       near limit              │",
                "│   team     -          -          refreshes on use        │",
                "│●  work      91% !      55%       near limit              │",
                "│ [R Refresh]                                              │",
                "│ ops@example.com · 5H resets in 42m, WEEK 2d3h · seen now │",
                "╰──────────────────────────────────────────────────────────╯",
            ]),
        "{}",
        actual.len()
    );
}

#[test]
fn override_table_snapshot() {
    let fixture = Fixture::new();
    fixture.standard();
    fixture.override_home(&login("over", Some("acct-work"), Some("ops@example.com")));
    let usage = usage();
    let mut accounts = fixture.accounts(fixture.provider(&usage), &usage);
    open(&mut accounts);
    assert!(settle(&mut accounts, |buffer| {
        ["(override)", "default", "backup", "work"]
            .iter()
            .all(|name| row_of(&chat(buffer), name).contains("91%"))
    }));
    for _ in 0..2 {
        accounts.down();
    }
    let actual = chat(&render(&mut accounts, 80, 30));
    assert!(
        actual
            == expected(&[
                "╭ ChatGPT accounts ───────────────────────────────── ○ Selected: work, ignored ╮",
                "│   NAME        5H               WEEK             STATUS            SEEN       │",
                "│●  (override)   91% ! 42m        55% 2d3h        near limit        now        │",
                "│   default      91% ! 42m        55% 2d3h        near limit        now        │",
                "│   backup       91% ! 42m        55% 2d3h        near limit        now        │",
                "│   team        -                -                refreshes on use  -          │",
                "│○  work         91% ! 42m        55% 2d3h        near limit        now        │",
                "│ [R Refresh]                                                                  │",
                "│ (override) · ops@example.com · ! unset CODEX_HOME and restart duolane serve  │",
                "╰──────────────────────────────────────────────────────────────────────────────╯",
            ]),
        "{}",
        actual.len()
    );
}

#[test]
fn selection_failure_shows_its_text_and_no_card_numbers() {
    let fixture = Fixture::new();
    fixture.standard();
    fixture.select("ghost");
    let usage = usage();
    let mut accounts = fixture.accounts(fixture.provider(&usage), &usage);
    open(&mut accounts);
    assert!(settle(&mut accounts, |buffer| {
        ["default", "backup", "work"]
            .iter()
            .all(|name| row_of(&chat(buffer), name).contains("91%"))
    }));
    let buffer = render(&mut accounts, 120, 30);
    let pane = chat(&buffer);
    assert!(
        pane.first()
            .is_some_and(|top| top.contains("● Selected: none"))
    );
    assert!(pane.iter().all(|line| !line.starts_with("│●")));
    let message = "Codex account ghost is not signed in; run duolane codex accounts login ghost";
    let y = (0..buffer.area.height).find(|y| line(&buffer, *y).contains(message));
    assert!(y.is_some_and(|y| buffer[(2, y)].fg == crate::tui::RED));
    let card = accounts.codex_card(
        &crate::monitor::mock_state().into(),
        std::time::SystemTime::now(),
    );
    assert!(card.title == "Codex");
    assert!(card.refresh_source.is_none());
    assert!(matches!(
        card.content,
        crate::tui::accounts::cards::CardContent::Unusable(ref text) if text == "account not usable"
    ));
    assert!(usage.calls.load(Ordering::SeqCst) == 3);
}

#[test]
fn login_state_wins_over_usage_status() {
    let fixture = Fixture::new();
    fixture.standard();
    fixture.home("work", &lapsed("acct-work", "ops@example.com", true));
    fixture.home("backup", &lapsed("acct-backup", "lab@example.com", false));
    let usage = Usage::serve(window(100.0, 18_000, 2_520), window(55.0, 604_800, 183_600));
    let mut accounts = fixture.accounts(fixture.provider(&usage), &usage);
    open(&mut accounts);
    assert!(settle(&mut accounts, |buffer| {
        row_of(&chat(buffer), "work").contains("100%")
    }));
    let buffer = render(&mut accounts, 120, 30);
    let pane = chat(&buffer);
    let work = row_of(&pane, "work");
    assert!(work.contains("refreshes on use") && !work.contains("limited"));
    let backup = row_of(&pane, "backup");
    assert!(backup.contains("expired"));
    let y = lines(&buffer)
        .iter()
        .position(|line| *line == backup)
        .unwrap_or_default() as u16;
    let at = backup
        .find("expired")
        .map_or(0, |byte| backup[..byte].chars().count() as u16);
    assert!(buffer[(at, y)].fg == crate::tui::RED);
}

#[test]
fn other_window_length_shows_on_message_line_and_counts() {
    let fixture = Fixture::new();
    fixture.standard();
    let usage = Usage::serve(window(100.0, 7_200, 2_520), window(55.0, 604_800, 183_600));
    let mut accounts = fixture.accounts(fixture.provider(&usage), &usage);
    open(&mut accounts);
    assert!(settle(&mut accounts, |buffer| {
        row_of(&chat(buffer), "work").contains("55%")
    }));
    for _ in 0..5 {
        accounts.down();
    }
    let pane = chat(&render(&mut accounts, 120, 30));
    let work = row_of(&pane, "work");
    assert!(work.contains("limited") && !work.contains("100%"));
    assert!(pane.iter().any(|line| line.contains("120m 100% used")));
}

#[test]
fn custom_base_url_shows_no_usage() {
    let fixture = Fixture::new();
    fixture.standard();
    let usage = usage();
    let store = crate::providers::codex::auth::token_store::CodexCliAuthStore::new(
        fixture.root.join("provider-auth.json"),
    );
    let client = crate::providers::codex::client::CodexHttpClient::new_with_client(
        crate::tls::client_builder().build().unwrap(),
        crate::providers::codex::auth::manager::CodexAuthManager::new(
            crate::providers::codex::auth::token_store::CodexTokenStore::new(store),
        ),
        "https://example.test/backend-api".into(),
    );
    let provider = std::sync::Arc::new(CodexProvider::with_client(std::sync::Arc::new(client)));
    let mut accounts = fixture.accounts_without_endpoint(provider);
    open(&mut accounts);
    assert!(accounts.live.as_ref().unwrap().active_workers() == 0);
    accounts.poll_live();
    let pane = chat(&render(&mut accounts, 120, 30));
    for name in ["default", "work", "backup"] {
        let row = row_of(&pane, name);
        assert!(row.matches(" - ").count() >= 3, "{}", row.len());
        assert!(!row.contains('%') && !row.contains("not checked"));
    }
    assert!(usage.calls.load(Ordering::SeqCst) == 0);
    let card = accounts.codex_card(
        &crate::monitor::mock_state().into(),
        std::time::SystemTime::now(),
    );
    assert!(
        card.extra_line
            .is_some_and(|line| !line.contains("press u"))
    );
}

#[test]
fn hostile_email_is_filtered_in_table() {
    let fixture = Fixture::new();
    fixture.standard();
    fixture.home(
        "backup",
        &json!({"tokens": {
            "access_token": "toy-hostile",
            "account_id": "acct-backup",
            "id_token": jwt(&json!({"email": "a\u{1b}[31m\u{202e}b\r\n@x.example"})),
        }}),
    );
    let usage = usage();
    let mut accounts = fixture.accounts(fixture.provider(&usage), &usage);
    open(&mut accounts);
    for _ in 0..3 {
        accounts.down();
    }
    let pane = chat(&render(&mut accounts, 120, 30));
    assert!(row_of(&pane, "backup").contains("b@x.example"));
    let message = pane
        .iter()
        .filter(|line| line.contains("b@x.example"))
        .count();
    assert!(message == 2, "{message}");
    assert!(pane.iter().all(|line| {
        line.chars()
            .all(|c| !c.is_control() && !('\u{202a}'..='\u{202e}').contains(&c))
    }));
}

fn signed_in_at(width: u16) -> Vec<String> {
    let fixture = Fixture::new();
    fixture.standard();
    fixture.home(
        "team",
        &login("team", Some("acct-team"), Some("dev@team.example")),
    );
    let usage = usage();
    let mut accounts = fixture.accounts(fixture.provider(&usage), &usage);
    open(&mut accounts);
    assert!(settle(&mut accounts, |buffer| {
        ["default", "backup", "team", "work"]
            .iter()
            .all(|name| row_of(&chat(buffer), name).contains("91%"))
    }));
    for _ in 0..5 {
        accounts.down();
    }
    chat(&render(&mut accounts, width, 30))
}

#[test]
fn accounts_table_snapshot_80_with_every_account_signed_in() {
    let actual = signed_in_at(80);
    assert!(
        actual
            == expected(&[
                "╭ ChatGPT accounts ───────────────────────────── ● Selected: work  ★ Suggested ╮",
                "│   NAME     5H               WEEK             STATUS      SEEN                │",
                "│ ★ default   91% ! 42m        55% 2d3h        near limit  now                 │",
                "│   backup    91% ! 42m        55% 2d3h        near limit  now                 │",
                "│   team      91% ! 42m        55% 2d3h        near limit  now                 │",
                "│●  work      91% ! 42m        55% 2d3h        near limit  now                 │",
                "│ [R Refresh]                                                                  │",
                "│ work · ops@example.com                                                       │",
                "╰──────────────────────────────────────────────────────────────────────────────╯",
            ]),
        "{}",
        actual.len()
    );
}

#[test]
fn accounts_table_snapshot_60_with_every_account_signed_in() {
    let actual = signed_in_at(60);
    assert!(
        actual
            == expected(&[
                "╭ ChatGPT accounts ───────── ● Selected: work  ★ Suggested ╮",
                "│   NAME     5H               WEEK             STATUS      │",
                "│ ★ default   91% ! 42m        55% 2d3h        near limit  │",
                "│   backup    91% ! 42m        55% 2d3h        near limit  │",
                "│   team      91% ! 42m        55% 2d3h        near limit  │",
                "│●  work      91% ! 42m        55% 2d3h        near limit  │",
                "│ [R Refresh]                                              │",
                "│ work · ops@example.com · seen now                        │",
                "╰──────────────────────────────────────────────────────────╯",
            ]),
        "{}",
        actual.len()
    );
}

#[test]
fn accounts_table_snapshot_80_with_a_timed_out_account() {
    let fixture = Fixture::new();
    fixture.standard();
    fixture.home(
        "team",
        &login("team", Some("acct-team"), Some("dev@team.example")),
    );
    let usage = usage();
    let mut accounts = fixture.accounts(fixture.provider(&usage), &usage);
    let live = accounts.live.take().unwrap();
    accounts.live = Some(live.with_chat_reader(|ask, _| {
        let name = match ask {
            ChatAsk::InUse => "work".to_owned(),
            ChatAsk::Saved(name) => name,
        };
        let binding = crate::codex_accounts::saved_login(&name).unwrap().binding;
        let result = if name == "backup" {
            Err(LiveChatGptFailure::TimedOut.into())
        } else {
            Ok(toy_usage(binding.account.as_deref()))
        };
        ChatReply {
            result,
            login: Some(LoginRecord::new(binding.home.clone(), Some(binding), None)),
        }
    }));
    open(&mut accounts);
    assert!(settle(&mut accounts, |buffer| {
        row_of(&chat(buffer), "work").contains("91%")
            && row_of(&chat(buffer), "default").contains("91%")
            && row_of(&chat(buffer), "backup").contains("timed out")
            && row_of(&chat(buffer), "team").contains("91%")
    }));
    for _ in 0..5 {
        accounts.down();
    }
    let actual = chat(&render(&mut accounts, 80, 30));
    assert!(
        actual
            == expected(&[
                "╭ ChatGPT accounts ───────────────────────────── ● Selected: work  ★ Suggested ╮",
                "│   NAME     5H               WEEK             STATUS      SEEN                │",
                "│ ★ default   91% ! 42m        55% 2d3h        near limit  now                 │",
                "│   backup   -                -                unknown     unknown · timed out │",
                "│   team      91% ! 42m        55% 2d3h        near limit  now                 │",
                "│●  work      91% ! 42m        55% 2d3h        near limit  now                 │",
                "│ [R Refresh]                                                                  │",
                "│ work · ops@example.com                                                       │",
                "╰──────────────────────────────────────────────────────────────────────────────╯",
            ]),
        "{}",
        actual.len()
    );
}

fn toy_usage(account: Option<&str>) -> LiveChatGptUsage {
    let window = |used_percent, window_seconds, resets_in| {
        Some(LiveChatGptWindow {
            used_percent: Some(used_percent),
            window_seconds,
            reset_at: now_secs() + resets_in + 45,
        })
    };
    LiveChatGptUsage {
        primary: window(91.9, 18_000, 2_520),
        secondary: window(55.0, 604_800, 183_600),
        observed_at: std::time::SystemTime::now(),
        account_tag: ReasoningAccount::new(account).tag().unwrap().to_owned(),
    }
}
