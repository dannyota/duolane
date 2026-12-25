use super::action_support::Rig;
use super::switcher_support::*;
use super::test_support::*;
use super::usage_mock::*;
use crate::codex_accounts::test_support::login;
use crate::tui::input::script::{Script, key};
use crossterm::event::{Event, KeyCode};

fn expect(actual: &[String], lines: &[&str]) {
    assert!(actual == lines, "{}", actual.join("\n"));
}

fn at(rig: &mut Rig, row: &str) {
    let now = focused(rig);
    assert!(now == row, "{now}");
}

fn says(rig: &mut Rig, text: &str) {
    let message = chat_message(rig);
    assert!(message == text, "{message}");
}

fn signed_out(fixture: &Fixture, name: &str) {
    let home = fixture.home(name, &login(name, Some("acct-gone"), None));
    std::fs::remove_file(home.join("auth.json")).unwrap();
}

#[test]
fn two_section_switcher_snapshot_120() {
    let mut rig = on_overview();
    rig.key('n');
    expect(
        &switcher(&mut rig, 120),
        &[
            "╭ Switch account ───────────────────────────────────────────────╮",
            "│   NAME     ACCOUNT           5H           WEEK                │",
            "│ Claude: next duolane claude                                   │",
            "│ ✓ default  -                 not checked  -                   │",
            "│   backup   -                 not checked  -                   │",
            "│ ChatGPT: next request to ChatGPT                              │",
            "│   default  dev@example.com   ███░░░  42%  ███░░░  42%         │",
            "│ ★ backup   lab@example.com   ░░░░░░   8%  ░░░░░░   8%         │",
            "│   team     dev@team.example  signed in (idle)                 │",
            "│ ✓ work     ops@example.com   █████░  91%  █████░  91%         │",
            "├───────────────────────────────────────────────────────────────┤",
            "│ Enter use  Tab provider  L sign in  A add  M manage  Esc close│",
            "╰───────────────────────────────────────────────────────────────╯",
        ],
    );
}

#[test]
fn two_section_switcher_snapshot_80() {
    let mut rig = on_overview();
    rig.key('n');
    expect(
        &switcher(&mut rig, 80),
        &[
            "╭ Switch account ───────────────────────────────────────────────╮",
            "│   NAME     ACCOUNT           5H           WEEK                │",
            "│ Claude: next duolane claude                                   │",
            "│ ✓ default  -                 not checked  -                   │",
            "│   backup   -                 not checked  -                   │",
            "│ ChatGPT: next request to ChatGPT                              │",
            "│   default  dev@example.com   ███░░░  42%  ███░░░  42%         │",
            "│ ★ backup   lab@example.com   ░░░░░░   8%  ░░░░░░   8%         │",
            "│   team     dev@team.example  signed in (idle)                 │",
            "│ ✓ work     ops@example.com   █████░  91%  █████░  91%         │",
            "├───────────────────────────────────────────────────────────────┤",
            "│ Enter use  Tab provider  L sign in  A add  M manage  Esc close│",
            "╰───────────────────────────────────────────────────────────────╯",
        ],
    );
}

#[test]
fn two_section_switcher_snapshot_60() {
    let mut rig = on_overview();
    rig.key('n');
    expect(
        &switcher(&mut rig, 60),
        &[
            "╭ Switch account ───────────────────────────────────────╮",
            "│   NAME     ACCOUNT           5H           WEEK        │",
            "│ Claude: next duolane claude                           │",
            "│ ✓ default  -                 not checked  -           │",
            "│   backup   -                 not checked  -           │",
            "│ ChatGPT: next request to ChatGPT                      │",
            "│   default  dev@example.com   ███░░░  42%  ███░░░  42% │",
            "│ ★ backup   lab@example.com   ░░░░░░   8%  ░░░░░░   8% │",
            "│   team     dev@team.example  signed in (idle)         │",
            "│ ✓ work     ops@example.com   █████░  91%  █████░  91% │",
            "├───────────────────────────────────────────────────────┤",
            "│ Enter use  Tab provider  L sign in  A add  Esc close  │",
            "╰───────────────────────────────────────────────────────╯",
        ],
    );
}

#[test]
fn switcher_keys_cross_sections() {
    let mut rig = on_overview();
    rig.key('n');
    at(&mut rig, "Claude: backup");
    rig.press(KeyCode::Down);
    at(&mut rig, "ChatGPT: default");
    rig.key('k');
    rig.key('k');
    at(&mut rig, "Claude: default");
    rig.press(KeyCode::Up);
    at(&mut rig, "ChatGPT: work");
    rig.key('j');
    at(&mut rig, "Claude: default");
    rig.press(KeyCode::Tab);
    at(&mut rig, "ChatGPT: backup");
    rig.key('n');
    at(&mut rig, "ChatGPT: team");
    rig.press(KeyCode::Tab);
    at(&mut rig, "Claude: backup");
}

#[test]
fn n_skips_rejected_and_missing_logins() {
    let fixture = Fixture::new();
    fixture.standard();
    signed_out(&fixture, "gone");
    let mut rig = rig_with(fixture, |mock| mock.refuse("toy-backup"));
    rig.app.usage_open = false;
    rig.key('n');
    rig.press(KeyCode::Tab);
    let mut visited = Vec::new();
    for _ in 0..3 {
        visited.push(focused(&mut rig));
        rig.key('n');
    }
    assert!(
        visited == ["ChatGPT: default", "ChatGPT: team", "ChatGPT: default"],
        "{visited:?}"
    );
    let text = switcher(&mut rig, 120).join("\n");
    let last = text.lines().rev().nth(3).unwrap_or_default();
    assert!(
        last.contains("gone") && last.contains("not signed in"),
        "{text}"
    );
}

#[test]
fn switcher_uses_account_without_confirmation() {
    let mut rig = on_overview();
    rig.key('n');
    rig.press(KeyCode::Tab);
    draw(&mut rig, 120, 30);
    rig.press(KeyCode::Enter);
    assert!(!rig.app.accounts.picker_open() && !rig.open());
    assert!(rig.selected() == b"backup\n");
    assert!(rig.handoff(true).is_none());
    assert!(rig.home_path("work/auth.json").exists());
    says(&mut rig, "✓ Codex requests now use backup.");
}

#[test]
fn switcher_closes_when_focused_account_changes() {
    for polled in [true, false] {
        let mut rig = on_overview();
        rig.key('n');
        rig.press(KeyCode::Tab);
        draw(&mut rig, 120, 30);
        save(
            &rig.fixture,
            "backup",
            &login("other", Some("acct-other"), None),
        );
        if polled {
            rig.poll();
            assert!(!rig.app.accounts.picker_open());
        }
        rig.press(KeyCode::Enter);
        assert!(!rig.app.accounts.picker_open(), "{polled}");
        assert!(rig.selected() == b"work\n", "{polled}");
        says(&mut rig, "! backup changed; check it and try again");
    }
}

#[test]
fn switcher_section_shows_override_and_takes_no_focus() {
    let fixture = Fixture::new();
    fixture.standard();
    fixture.override_home(&login("elsewhere", Some("acct-else"), None));
    let mut rig = rig_from(fixture);
    rig.app.usage_open = false;
    rig.key('n');
    let text = switcher(&mut rig, 120).join("\n");
    assert!(
        text.contains("! unset CODEX_HOME and restart duolane serve") && !text.contains("work"),
        "{text}"
    );
    rig.press(KeyCode::Tab);
    at(&mut rig, "Claude: backup");
    rig.press(KeyCode::Down);
    at(&mut rig, "Claude: default");
    rig.press(KeyCode::Esc);
    claude_override(&mut rig);
    let refused = switcher(&mut rig, 120);
    assert!(refused.is_empty());
    rig.key('n');
    assert!(!rig.app.accounts.picker_open());
    unsafe { std::env::remove_var("CODEX_HOME") };
    rig.poll();
    rig.key('n');
    let text = switcher(&mut rig, 120).join("\n");
    assert!(
        text.contains("! CLAUDE_CONFIG_DIR overrides selection"),
        "{text}"
    );
    at(&mut rig, "ChatGPT: backup");
    rig.press(KeyCode::Tab);
    at(&mut rig, "ChatGPT: backup");
}

fn claude_override(rig: &mut Rig) {
    unsafe { std::env::set_var("CLAUDE_CONFIG_DIR", rig.fixture.root.join("elsewhere")) };
    rig.app.accounts.test_roster =
        crate::tui::accounts::quick::TestRoster::Custom(Box::new(|| {
            Ok((
                vec!["default".into(), "backup".into()],
                Default::default(),
                "default".into(),
                true,
            ))
        }));
    rig.app.accounts.enter();
}

#[test]
fn switcher_login_and_manage_keep_the_focused_account() {
    let mut rig = on_overview();
    let open = |rig: &mut Rig| {
        rig.app.usage_open = false;
        rig.key('n');
        rig.press(KeyCode::Tab);
    };
    open(&mut rig);
    rig.key('l');
    assert!(rig.app.usage_open && !rig.app.accounts.picker_open());
    let popup = rig.popup(80, "Sign in to ChatGPT again?").join("\n");
    assert!(popup.contains("backup"), "{popup}");
    rig.press(KeyCode::Esc);
    open(&mut rig);
    rig.key('m');
    assert!(rig.app.usage_open && !rig.app.accounts.picker_open() && !rig.open());
    let note = rig.message();
    assert!(note.starts_with("backup · lab@example.com"), "{note}");
    rig.press(KeyCode::Up);
    rig.press(KeyCode::Up);
    rig.press(KeyCode::Up);
    open(&mut rig);
    rig.key('a');
    assert!(!rig.popup(80, "New ChatGPT account name").is_empty());
}

#[test]
fn switcher_keys_win_over_view_keys() {
    let mut rig = standard();
    rig.key('n');
    let before = focused(&mut rig);
    for key in ['%', 'r', 'd', 's', 'u', 'f', 'b', '?', 'y'] {
        rig.key(key);
    }
    rig.press(KeyCode::Left);
    assert!(rig.app.accounts.picker_open() && !rig.open());
    assert!(!rig.app.show_help && !rig.app.show_setup);
    assert!(!rig.app.accounts.display().is_left());
    at(&mut rig, &before);
    rig.key('j');
    assert!(focused(&mut rig) != before);
    rig.key('q');
    assert!(!rig.app.accounts.picker_open());
    assert!(rig.app.phase == crate::tui::MonitorPhase::Running);
    assert!(rig.selected() == b"work\n");
}

#[test]
fn hostile_email_is_filtered_in_switcher() {
    let fixture = Fixture::new();
    fixture.standard();
    fixture.home(
        "backup",
        &login(
            "backup",
            Some("acct-backup"),
            Some("lab\u{1b}[31m\u{202e}\n@example.com"),
        ),
    );
    let mut rig = rig_from(fixture);
    rig.key('n');
    let text = switcher(&mut rig, 120).join("");
    assert!(text.contains("example.com"), "{}", text.len());
    assert!(!text.contains(['\u{1b}', '\u{202e}', '\n']));
}

#[test]
fn n_opens_the_switcher_in_the_chatgpt_section_when_it_is_in_view_or_broken() {
    let mut rig = on_overview();
    rig.key('n');
    at(&mut rig, "Claude: backup");
    rig.press(KeyCode::Esc);
    rig.app.usage_open = true;
    rig.focus("team");
    rig.key('n');
    at(&mut rig, "ChatGPT: backup");
    rig.press(KeyCode::Esc);
    rig.app.usage_open = false;
    rig.key('n');
    at(&mut rig, "Claude: backup");
    rig.press(KeyCode::Esc);
    rig.app.usage_open = true;
    rig.focus("backup");
    rig.press(KeyCode::Enter);
    rig.screen(80);
    rig.key('n');
    assert!(!rig.open());
    at(&mut rig, "ChatGPT: backup");
    rig.press(KeyCode::Esc);
    rig.app.usage_open = false;
    std::fs::remove_file(rig.home_path("work/auth.json")).unwrap();
    rig.poll();
    rig.key('n');
    at(&mut rig, "ChatGPT: backup");
}

#[test]
fn a_limited_claude_profile_keeps_n_on_the_claude_section() {
    let fixture = Fixture::new();
    fixture.standard();
    signed_out(&fixture, "work");
    let mut rig = rig_from(fixture);
    rig.app.usage_open = false;
    rig.key('n');
    at(&mut rig, "ChatGPT: backup");
    rig.press(KeyCode::Esc);
    limit_claude(&mut rig);
    rig.key('n');
    at(&mut rig, "Claude: backup");
}

fn limit_claude(rig: &mut Rig) {
    use crate::claude_accounts::live_usage::{LiveAccount, LiveClaudeUsage, LiveWindow};
    use std::time::SystemTime;
    let accounts = &mut rig.app.accounts;
    accounts.identity_checked =
        Some(std::time::Instant::now() + std::time::Duration::from_secs(3600));
    accounts.identities = [("default", "default"), ("backup", "test")]
        .map(|(name, identity)| (name.to_owned(), identity.to_owned()))
        .into();
    accounts.test_roster = crate::tui::accounts::quick::TestRoster::InMemory;
    accounts.details.request_with(true, |_| {
        Some(crate::claude_accounts::profile_state::Roster::from_status(
            &[(
                "default",
                r#"{"loggedIn":true,"email":"dev","orgId":"org"}"#,
            )],
        ))
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while accounts.details.checking() && std::time::Instant::now() < deadline {
        accounts.details.poll();
        std::thread::yield_now();
    }
    let mut live = crate::tui::accounts::live_usage::LiveUsage::new(
        |_, _| {
            Ok(LiveAccount {
                email: "dev".into(),
                organization: "org".into(),
            })
        },
        |_, _, _| {
            Ok(LiveClaudeUsage {
                observed: jiff::Timestamp::now(),
                five_hour: Some(LiveWindow {
                    used_percent: 100,
                    resets_at: Some(jiff::Timestamp::now() + jiff::SignedDuration::from_hours(2)),
                }),
                seven_day: None,
            })
        },
        |_| Err(crate::providers::codex::live_usage::LiveChatGptFailure::NotConfigured.into()),
    );
    live.open(&accounts.names, &accounts.identities, SystemTime::now());
    while !matches!(
        live.fresh("default", SystemTime::now()),
        crate::tui::accounts::live_usage::Row::Fresh(..)
    ) && std::time::Instant::now() < deadline
    {
        live.tick(SystemTime::now());
        std::thread::yield_now();
    }
    accounts.live = Some(live);
}

#[test]
fn switcher_footer_gives_way_before_tab_provider() {
    let mut rig = on_overview();
    rig.key('n');
    for (width, text) in [
        (
            65,
            "Enter use  Tab provider  L sign in  A add  M manage  Esc close",
        ),
        (64, "Enter use  Tab provider  L sign in  A add  Esc close"),
        (55, "Enter use  Tab provider  L sign in  A add  Esc close"),
        (54, "Enter use  Tab provider  L sign in  Esc close"),
        (48, "Enter use  Tab provider  L sign in  Esc close"),
        (47, "Enter use  Tab provider  Esc close"),
        (40, "Enter use  Tab provider  Esc close"),
    ] {
        let shown = footer(&mut rig, width);
        assert!(shown == text, "{width}: {shown}");
    }
}

#[test]
fn footer_and_help_name_the_providers_the_switcher_offers() {
    let help = |rig: &mut Rig| {
        rig.key('?');
        let text = crate::tui::tests::buffer_text(&draw(rig, 80, 30).0);
        rig.key('?');
        text
    };
    let footer = |rig: &mut Rig| {
        crate::tui::tests::buffer_text(&draw(rig, 80, 30).0)
            .lines()
            .last()
            .unwrap_or_default()
            .to_owned()
    };
    let mut rig = standard();
    for name in ["backup", "default"] {
        rig.focus("team");
        if name == "default" {
            rig.press(KeyCode::Up);
            rig.press(KeyCode::Up);
            rig.press(KeyCode::Up);
            rig.press(KeyCode::Up);
        }
        assert!(
            footer(&mut rig).contains("n switch"),
            "{}",
            footer(&mut rig)
        );
        let text = help(&mut rig);
        assert!(text.contains("switch Claude or ChatGPT account"), "{text}");
        assert!(text.contains("other provider in the switcher"), "{text}");
    }
    claude_override(&mut rig);
    let text = help(&mut rig);
    assert!(
        text.contains("switch ChatGPT account") && !text.contains("other provider"),
        "{text}"
    );
    unsafe { std::env::remove_var("CLAUDE_CONFIG_DIR") };
    let mut plain =
        crate::tui::mouse_tests::app_for_accounts_test(crate::tui::accounts::Accounts::new(true));
    std::mem::swap(&mut plain, &mut rig.app);
    let text = help(&mut rig);
    assert!(text.contains("switch Claude account"), "{text}");
}

#[test]
fn paste_presses_no_switcher_key() {
    let mut rig = on_overview();
    let burst = [
        key(KeyCode::Char('n')),
        key(KeyCode::Tab),
        key(KeyCode::Enter),
    ];
    rig.burst(&burst);
    assert!(rig.app.accounts.picker_open());
    at(&mut rig, "Claude: backup");
    rig.burst(&[Event::Paste("\t\r".into())]);
    assert!(rig.app.accounts.picker_open());
    at(&mut rig, "Claude: backup");
    assert!(rig.selected() == b"work\n");
    let mut later = Script::new([(400, key(KeyCode::Tab)), (800, key(KeyCode::Enter))]);
    while rig.step(&mut later) {}
    assert!(!rig.app.accounts.picker_open());
    assert!(rig.selected() == b"backup\n");
    let mut flood = Script::new(
        std::iter::once((0, key(KeyCode::Char('n'))))
            .chain((1..16).map(|step| (step * 100, key(KeyCode::Enter)))),
    );
    while rig.step(&mut flood) {}
    assert!(!rig.app.accounts.picker_open());
    assert!(rig.selected() == b"backup\n");
}

#[test]
fn switcher_enter_on_an_unusable_row_shows_the_next_step() {
    let fixture = Fixture::new();
    fixture.standard();
    signed_out(&fixture, "gone");
    let mut rig = rig_from(fixture);
    rig.app.usage_open = false;
    rig.key('n');
    rig.press(KeyCode::Up);
    rig.press(KeyCode::Up);
    at(&mut rig, "ChatGPT: gone");
    rig.press(KeyCode::Enter);
    assert!(!rig.app.accounts.picker_open() && rig.selected() == b"work\n");
    let screen = crate::tui::tests::buffer_text(&draw(&mut rig, 80, 30).0);
    let footer = screen.lines().last().unwrap_or_default();
    assert!(
        footer.starts_with("gone is not signed in; press l on it"),
        "{footer}"
    );
    says(&mut rig, "! gone is not signed in; press l on it");
}
