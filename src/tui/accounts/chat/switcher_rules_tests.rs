use super::action_support::Rig;
use super::switcher_support::*;
use super::test_support::*;
use super::usage_mock::*;
use crate::codex_accounts::test_support::{chmod, login};
use crate::tui::accounts::launch_support::{SESSION, launched_on_default};
use crate::tui::accounts::quick::TestRoster;
use crossterm::event::KeyCode;

fn says(rig: &mut Rig, text: &str) {
    let shown = overview_footer(rig, 80);
    assert!(shown == text, "{}", shown.len());
}

fn profile(rig: &Rig, name: &str) -> std::path::PathBuf {
    let dir = rig.fixture.root.join("config/claude-accounts").join(name);
    let store = crate::account_store::store::checked_dir(&dir, true)
        .unwrap()
        .unwrap();
    crate::account_store::store::private_replace(&store, ".duolane-ready", b"ready\n").unwrap();
    dir
}

fn on_disk() -> (Rig, std::path::PathBuf) {
    let mut rig = on_overview();
    let dir = profile(&rig, "backup");
    rig.app.accounts.test_roster = TestRoster::Disk;
    rig.app.accounts.enter();
    (rig, dir)
}

fn claude_file(rig: &Rig) -> Option<String> {
    let file = rig.fixture.root.join("config/claude-accounts/.selected");
    std::fs::read_to_string(file).ok()
}

fn replace_profile(rig: &Rig, dir: &std::path::Path) {
    std::fs::rename(dir, rig.fixture.root.join("old-profile")).unwrap();
    profile(rig, "backup");
}

#[test]
fn the_poll_closes_the_switcher_when_the_focused_claude_profile_changes() {
    for removed in [false, true] {
        let (mut rig, dir) = on_disk();
        rig.key('n');
        draw(&mut rig, 120, 30);
        if removed {
            std::fs::remove_dir_all(&dir).unwrap();
        } else {
            replace_profile(&rig, &dir);
        }
        rig.app.accounts.identity_checked = None;
        rig.poll();
        assert!(!rig.app.accounts.picker_open(), "{removed}");
        let text = if removed {
            "backup no longer exists"
        } else {
            "backup changed; check it and try again"
        };
        says(&mut rig, text);
    }
}

#[test]
fn enter_refuses_a_claude_profile_replaced_after_the_draw() {
    let (mut rig, dir) = on_disk();
    rig.key('n');
    draw(&mut rig, 120, 30);
    replace_profile(&rig, &dir);
    rig.press(KeyCode::Enter);
    assert!(claude_file(&rig).is_none());
    says(&mut rig, "backup changed; check it and try again");

    let (mut rig, _) = on_disk();
    rig.key('n');
    draw(&mut rig, 120, 30);
    rig.press(KeyCode::Enter);
    assert!(claude_file(&rig).as_deref() == Some("backup\n"));
}

#[test]
fn the_worse_dot_opens_its_section_also_without_a_target() {
    let fixture = Fixture::new();
    for name in ["work", "backup"] {
        let account = format!("acct-{name}");
        fixture.home(name, &login(name, Some(&account), None));
    }
    fixture.default(&login("default", Some("acct-default"), None));
    fixture.select("work");
    let mut rig = rig_with(fixture, |mock| {
        for account in ["acct-default", "acct-work", "acct-backup"] {
            mock.week(account, 100.0);
        }
    });
    claude_usage(&mut rig, PROFILES, |_| 85);
    rig.app.usage_open = false;
    rig.key('n');
    let now = focused(&mut rig);
    assert!(now == "ChatGPT: work", "{}", now.len());
    rig.press(KeyCode::Enter);
    assert!(rig.selected() == b"work\n");

    for state in [SIGNED_OUT, EXPIRED] {
        let fixture = Fixture::new();
        fixture.standard();
        let mut rig = rig_with(fixture, |mock| mock.week("acct-work", 91.0));
        claude_details(&mut rig, state);
        rig.app.usage_open = false;
        let buffer = draw(&mut rig, 120, 30).0;
        let at = crate::tui::tests::placeholder_position(&buffer, "● Claude");
        assert!(at.is_some_and(|(x, y)| buffer[(x, y)].fg == crate::tui::RED));
        rig.key('n');
        let now = focused(&mut rig);
        assert!(now.starts_with("Claude: "), "{}", now.len());
    }
}

const PROFILES: &[(&str, &str)] = &[
    (
        "default",
        r#"{"loggedIn":true,"email":"default","orgId":"org"}"#,
    ),
    (
        "backup",
        r#"{"loggedIn":true,"email":"backup","orgId":"org"}"#,
    ),
];
const SIGNED_OUT: &[(&str, &str)] = &[("default", r#"{"loggedIn":false}"#)];
const EXPIRED: &[(&str, &str)] = &[(
    "default",
    r#"{"loggedIn":true,"email":"d","orgId":"org","loginExpiresAt":"2020-01-01T00:00:00Z"}"#,
)];

#[test]
fn the_account_in_use_under_another_name_takes_neither_the_mark_nor_the_focus() {
    let fixture = Fixture::new();
    let same = login("same", Some("acct-work"), Some("ops@example.com"));
    fixture.default(&same);
    fixture.home("work", &same);
    fixture.home(
        "backup",
        &login("backup", Some("acct-backup"), Some("lab@example.com")),
    );
    fixture.select("work");
    let mut rig = rig_with(fixture, |mock| {
        mock.week("acct-work", 20.0);
        mock.week("acct-backup", 25.0);
    });
    let table = chat(&rig.screen(120));
    assert!(!row_of(&table, "default").contains('★'), "{}", table.len());
    assert!(row_of(&table, "work").contains('★'), "{}", table.len());
    rig.focus("default");
    rig.key('n');
    let now = focused(&mut rig);
    assert!(now == "ChatGPT: backup", "{}", now.len());
}

#[test]
fn enter_on_the_selected_row_writes_nothing() {
    let fixture = Fixture::new();
    fixture.default(&login("default", Some("acct-default"), None));
    let mut rig = rig_from(fixture);
    rig.app.usage_open = false;
    rig.key('n');
    rig.press(KeyCode::Tab);
    let now = focused(&mut rig);
    if now.starts_with("Claude:") {
        rig.press(KeyCode::Tab);
    }
    rig.press(KeyCode::Enter);
    assert!(!rig.app.accounts.picker_open());
    assert!(!rig.home_path(".selected").exists());
    says(&mut rig, "default is already selected");

    let (mut rig, _) = on_disk();
    rig.key('n');
    rig.press(KeyCode::Up);
    let now = focused(&mut rig);
    assert!(now == "Claude: default", "{}", now.len());
    rig.press(KeyCode::Enter);
    assert!(claude_file(&rig).is_none());
    says(&mut rig, "default is already selected");
}

#[test]
fn a_broken_selection_is_repaired_by_choosing_default() {
    let fixture = Fixture::new();
    fixture.standard();
    fixture.select("Nobody!");
    let mut rig = rig_from(fixture);
    rig.app.usage_open = false;
    rig.key('n');
    for _ in 0..8 {
        if focused(&mut rig) == "ChatGPT: default" {
            break;
        }
        rig.press(KeyCode::Down);
    }
    rig.press(KeyCode::Enter);
    assert!(rig.selected() == b"default\n");
}

#[test]
fn n_under_the_claude_override_keeps_the_notice_and_cancels_the_confirmation() {
    let mut rig = standard();
    rig.app.accounts.focus = 1;
    rig.press(KeyCode::Enter);
    rig.screen(80);
    assert!(rig.open());
    rig.app.accounts.overridden = true;
    rig.app.accounts.display_notice = Some("kept".into());
    rig.key('n');
    assert!(!rig.open() && !rig.app.accounts.picker_open());
    assert!(rig.app.accounts.display_notice.as_deref() == Some("kept"));
}

fn long_names() -> Rig {
    let fixture = Fixture::new();
    fixture.standard();
    fixture.home("abcdefghijklmnop", &login("long", Some("acct-long"), None));
    fixture.select("abcdefghijklmnop");
    rig_from(fixture)
}

#[test]
fn two_sections_stay_open_down_to_40_columns_by_cutting_names() {
    let mut rig = long_names();
    rig.app.usage_open = false;
    rig.key('n');
    let lines = switcher(&mut rig, 40);
    assert!(!lines.is_empty() && lines.iter().any(|line| line.contains("abcdefg…")));
    assert!(switcher(&mut rig, 39).is_empty() && !rig.app.accounts.picker_open());
}

#[test]
fn a_chip_cuts_a_long_name_and_keeps_the_word_left_without_its_bar() {
    let mut rig = long_names();
    rig.app.usage_open = false;
    let shown = |rig: &mut Rig, width| line(&draw(rig, width, 30).0, 0);
    let wide = shown(&mut rig, 120);
    assert!(
        wide.contains("ChatGPT abcdefghijklmnop  "),
        "{}",
        wide.len()
    );
    rig.fixture
        .home("abcdefghijklmnopq", &login("q", Some("acct-q"), None));
    rig.fixture.select("abcdefghijklmnopq");
    rig.poll();
    quiet(&mut rig.app.accounts);
    let cut = shown(&mut rig, 120);
    assert!(cut.contains("ChatGPT abcdefghijklmno…"), "{}", cut.len());
    rig.key('%');
    let narrow = shown(&mut rig, 74);
    assert!(
        narrow.contains("% left") && !narrow.contains('█'),
        "{}",
        narrow.len()
    );
}

#[test]
fn the_footer_buttons_of_two_sections_act_on_a_click() {
    let mut rig = on_overview();
    let open = |rig: &mut Rig| {
        rig.app.usage_open = false;
        rig.key('n');
    };
    open(&mut rig);
    click(&mut rig, 120, "Tab provider");
    let now = focused(&mut rig);
    assert!(now == "ChatGPT: backup", "{}", now.len());
    click(&mut rig, 120, "Esc close");
    assert!(!rig.app.accounts.picker_open());
    open(&mut rig);
    click(&mut rig, 120, "M manage");
    assert!(rig.app.usage_open && !rig.app.accounts.picker_open());
    open(&mut rig);
    click(&mut rig, 120, "A add");
    assert!(rig.app.usage_open && rig.app.accounts.typing());
    rig.press(KeyCode::Esc);
    open(&mut rig);
    rig.press(KeyCode::Tab);
    click(&mut rig, 120, "L sign in");
    assert!(rig.app.usage_open && rig.open());
    rig.press(KeyCode::Esc);
    open(&mut rig);
    rig.press(KeyCode::Tab);
    click(&mut rig, 120, "Enter use");
    assert!(rig.selected() == b"backup\n");
}

#[test]
fn help_names_the_switcher_keys_and_cuts_no_line_silently() {
    let help = |rig: &mut Rig, width| {
        rig.key('?');
        let text = crate::tui::tests::buffer_text(&draw(rig, width, 30).0);
        rig.key('?');
        text
    };
    let mut rig = on_overview();
    let wide = help(&mut rig, 80);
    for line in [
        "switch the selected session in place",
        "next account in the switcher",
        "manage the switcher account in Usage",
    ] {
        assert!(wide.contains(line), "{}", line.len());
    }
    assert!(help(&mut rig, 40).contains("switch the selected …"));
}

#[test]
fn both_overrides_hide_the_switch_hint() {
    let fixture = Fixture::new();
    fixture.standard();
    fixture.override_home(&login("elsewhere", Some("acct-else"), None));
    let mut rig = rig_from(fixture);
    rig.app.usage_open = false;
    assert!(overview_footer(&mut rig, 120).contains("n switch"));
    rig.app.accounts.test_roster = TestRoster::Custom(Box::new(|| {
        Ok((
            vec!["default".into()],
            Default::default(),
            "default".into(),
            true,
        ))
    }));
    rig.app.accounts.enter();
    assert!(!overview_footer(&mut rig, 120).contains("n switch"));
    rig.key('?');
    let text = crate::tui::tests::buffer_text(&draw(&mut rig, 80, 30).0);
    assert!(!text.contains("in the switcher"), "{}", text.len());
}

#[test]
fn a_selection_made_elsewhere_shows_with_the_next_roster_read() {
    let (mut rig, _) = on_disk();
    let store = rig.fixture.root.join("config/claude-accounts");
    let store = crate::account_store::store::checked_dir(&store, true)
        .unwrap()
        .unwrap();
    crate::account_store::store::private_replace(&store, ".selected", b"backup\n").unwrap();
    rig.app.accounts.identity_checked = None;
    rig.poll();
    assert!(rig.app.accounts.selected == "backup");
}

#[test]
fn sign_in_refuses_a_claude_profile_replaced_after_the_draw() {
    let (mut rig, dir) = on_disk();
    rig.key('n');
    draw(&mut rig, 120, 30);
    replace_profile(&rig, &dir);
    rig.key('l');
    assert!(!rig.open());
    assert!(rig.app.accounts.status == "backup changed; check it and try again");
}

#[test]
fn the_table_confirmation_refuses_a_profile_replaced_after_it_was_asked() {
    for replaced in [true, false] {
        let (mut rig, dir) = on_disk();
        rig.app.usage_open = true;
        rig.app.accounts.focus = 1;
        rig.press(KeyCode::Enter);
        rig.screen(80);
        if replaced {
            replace_profile(&rig, &dir);
        }
        rig.press(KeyCode::Enter);
        assert!(!rig.open());
        if replaced {
            assert!(claude_file(&rig).is_none());
            assert!(rig.app.accounts.status == "backup changed; check it and try again");
        } else {
            assert!(claude_file(&rig).as_deref() == Some("backup\n"));
        }
    }
}

#[test]
fn an_unreadable_roster_closes_the_switcher_and_says_so() {
    let (mut rig, _) = on_disk();
    rig.key('n');
    draw(&mut rig, 120, 30);
    let store = rig.fixture.root.join("config/claude-accounts");
    chmod(&store, 0o777);
    rig.app.accounts.identity_checked = None;
    rig.poll();
    chmod(&store, 0o700);
    assert!(!rig.app.accounts.picker_open() && rig.app.accounts.names.is_empty());
    says(&mut rig, "Unable to load local profiles");
    rig.app.accounts.identity_checked = None;
    rig.poll();
    assert!(rig.app.accounts.status.is_empty());
}

#[test]
fn an_unreadable_roster_is_not_reported_as_a_missing_profile() {
    let store = |rig: &Rig| rig.fixture.root.join("config/claude-accounts");
    for key in [KeyCode::Enter, KeyCode::Char('l'), KeyCode::Char('t')] {
        let (mut rig, _) = on_disk();
        if key == KeyCode::Char('t') {
            rig.app.usage_open = true;
            rig.app.accounts.focus = 1;
            rig.press(KeyCode::Enter);
        } else {
            rig.key('n');
        }
        rig.screen(80);
        chmod(&store(&rig), 0o777);
        rig.press(if key == KeyCode::Char('t') {
            KeyCode::Enter
        } else {
            key
        });
        chmod(&store(&rig), 0o700);
        assert!(
            rig.app.accounts.status == "Unable to load local profiles",
            "{key}"
        );
    }
}

#[test]
fn sign_in_from_the_switcher_waits_for_unread_details_on_the_row() {
    let bin = tempfile::tempdir().unwrap();
    unsafe { std::env::set_var("PATH", bin.path()) };
    let (mut rig, _) = on_disk();
    rig.app.accounts.details.use_real_runner();
    rig.key('n');
    assert!(focused(&mut rig) == "Claude: backup");
    rig.key('l');
    assert!(rig.app.usage_open && !rig.open());
    assert!(rig.app.accounts.focus == 1);
    let shown = rig.claude_message(80);
    assert!(
        shown == "! Checking account details; wait a moment and retry",
        "{}",
        shown.len()
    );
    assert!(rig.app.accounts.details.checking());
    let read = until(&mut rig.app.accounts, |accounts| {
        accounts.details.poll();
        !accounts.details.checking()
    });
    assert!(read);
    rig.key('l');
    let asked = rig.popup(80, "Sign in again?");
    assert!(asked.iter().any(|line| line.contains(" backup ")));
}

const OUT: &[(&str, &str)] = &[
    (
        "default",
        r#"{"loggedIn":true,"email":"default","orgId":"org"}"#,
    ),
    ("backup", r#"{"loggedIn":false}"#),
];

fn refused_switch(rig: &mut Rig, on_chat: bool) {
    rig.app.accounts.focus = 0;
    if on_chat {
        rig.app.accounts.focus_chat_row("default");
    }
    rig.app.usage_open = false;
    let accounts = &mut rig.app.accounts;
    accounts.switch_session(Some(SESSION), None);
    let done = until(accounts, |accounts| {
        accounts.poll_in_place();
        !accounts.action_busy()
    });
    assert!(done);
}

#[test]
fn keys_named_by_a_refused_session_switch_reach_the_right_confirmation() {
    for on_chat in [false, true] {
        let mut rig = standard();
        claude_details(&mut rig, OUT);
        let _launch = launched_on_default(&mut rig.app.accounts);
        refused_switch(&mut rig, on_chat);
        says(&mut rig, "Other profiles need sign-in; press u, then l");
        rig.key('u');
        rig.key('l');
        let asked = rig.popup(80, "Sign in again?");
        assert!(
            asked.iter().any(|line| line.contains(" backup ")),
            "{on_chat}"
        );

        let mut rig = standard();
        rig.app.accounts.set_test_roster(&["default"], "default");
        let _launch = launched_on_default(&mut rig.app.accounts);
        refused_switch(&mut rig, on_chat);
        let text = "No other account configured; press u, then a to add one";
        says(&mut rig, text);
        rig.key('u');
        rig.key('a');
        assert!(!rig.popup(80, "New profile name").is_empty(), "{on_chat}");
    }
}
