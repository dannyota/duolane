use super::action_support::Rig;
use super::switcher_support::*;
use super::test_support::*;
use super::usage_mock::*;
use crate::codex_accounts::test_support::login;
use crate::tui::accounts::quick::TestRoster;
use crossterm::event::KeyCode;

const SIGNED_OUT: &str = r#"{"loggedIn":false}"#;
const SIGNED_IN: &str = r#"{"loggedIn":true,"email":"dev","orgId":"org"}"#;

fn shows(rig: &mut Rig, text: &str) {
    let shown = overview_footer(rig, 80);
    assert!(shown == text, "{}", shown.len());
}

fn says(rig: &mut Rig, text: &str) {
    let message = chat_message(rig);
    assert!(message == text, "{}", message.len());
}

fn without_auth(fixture: &Fixture, name: &str) {
    let home = fixture.home(name, &login(name, Some("acct-gone"), None));
    std::fs::remove_file(home.join("auth.json")).unwrap();
}

fn with_gone() -> Rig {
    let fixture = Fixture::new();
    fixture.standard();
    without_auth(&fixture, "gone");
    rig_from(fixture)
}

fn refuse_gone(rig: &mut Rig) {
    rig.key('n');
    if focused(rig).starts_with("Claude:") {
        rig.press(KeyCode::Tab);
    }
    for _ in 0..3 {
        rig.press(KeyCode::Down);
    }
    rig.press(KeyCode::Enter);
}

#[test]
fn a_success_replaces_a_refusal_in_the_overview_footer_until_the_next_key() {
    let mut rig = with_gone();
    rig.app.usage_open = false;
    let idle = overview_footer(&mut rig, 80);
    refuse_gone(&mut rig);
    shows(
        &mut rig,
        "gone is not signed in; press n, select it, press L",
    );
    rig.key('n');
    shows_behind_switcher(&mut rig, &idle);
    rig.press(KeyCode::Tab);
    rig.press(KeyCode::Enter);
    assert!(rig.selected() == b"backup\n");
    shows(&mut rig, "Codex requests now use backup.");
    rig.key('y');
    shows(&mut rig, &idle);
}

fn shows_behind_switcher(rig: &mut Rig, idle: &str) {
    assert!(rig.app.accounts.picker_open());
    let shown = overview_footer(rig, 80);
    assert!(
        !shown.contains("gone") && !idle.contains("gone"),
        "{}",
        shown.len()
    );
}

#[test]
fn a_refusal_in_usage_moves_the_focus_to_the_row() {
    let mut rig = with_gone();
    rig.focus("default");
    refuse_gone(&mut rig);
    let focused = rig.app.accounts.chat.as_ref().unwrap().focused_name();
    assert!(focused == Some("gone"));
    says(&mut rig, "! gone is not signed in; press l on it");
}

#[test]
fn a_rejected_login_is_worded_for_the_view_it_is_refused_in() {
    let fixture = Fixture::new();
    fixture.standard();
    let mut rig = rig_with(fixture, |mock| mock.refuse("toy-backup"));
    rig.app.usage_open = false;
    rig.key('n');
    rig.press(KeyCode::Tab);
    rig.press(KeyCode::Down);
    rig.press(KeyCode::Enter);
    shows(
        &mut rig,
        "ChatGPT rejected the login of backup; press n, select it, press L",
    );
}

#[test]
fn a_switcher_that_closes_itself_on_overview_says_why_in_the_footer() {
    let mut rig = on_overview();
    rig.key('n');
    rig.press(KeyCode::Tab);
    draw(&mut rig, 120, 30);
    save(
        &rig.fixture,
        "backup",
        &login("other", Some("acct-other"), None),
    );
    rig.poll();
    shows(&mut rig, "backup changed; check it and try again");
}

#[test]
fn switcher_closes_when_a_claude_profile_is_replaced() {
    let mut rig = on_overview();
    claude_details(&mut rig, &[("default", SIGNED_IN)]);
    rig.key('n');
    draw(&mut rig, 120, 30);
    rig.app
        .accounts
        .identities
        .insert("backup".into(), "replaced".into());
    rig.app.accounts.enter();
    assert!(!rig.app.accounts.picker_open());
    shows(&mut rig, "backup changed; check it and try again");
}

#[test]
fn switcher_refuses_a_selection_changed_after_the_last_draw() {
    let mut rig = on_overview();
    rig.key('n');
    rig.press(KeyCode::Tab);
    draw(&mut rig, 120, 30);
    rig.fixture.select("default");
    rig.press(KeyCode::Enter);
    assert!(rig.selected() == b"default\n");
    shows(&mut rig, "Selection not saved; reload and retry");
}

#[test]
fn a_click_on_a_chatgpt_row_uses_it() {
    let mut rig = on_overview();
    rig.key('n');
    click(&mut rig, 120, "lab@example.com");
    assert!(!rig.app.accounts.picker_open());
    assert!(rig.selected() == b"backup\n");
}

#[test]
fn manage_keeps_the_focused_claude_row() {
    let mut rig = on_overview();
    rig.key('n');
    rig.key('m');
    assert!(rig.app.usage_open && rig.app.accounts.focus == 1);
}

#[test]
fn sign_in_on_a_row_that_is_gone_says_so() {
    let mut rig = standard();
    rig.focus("team");
    rig.key('n');
    std::fs::rename(rig.home_path("backup"), rig.fixture.root.join("old")).unwrap();
    rig.key('l');
    assert!(!rig.open());
    says(&mut rig, "! backup no longer exists");

    let mut rig = standard();
    rig.focus("default");
    for _ in 0..4 {
        rig.press(KeyCode::Up);
    }
    rig.key('n');
    rig.app.accounts.test_roster = TestRoster::Custom(Box::new(|| {
        Ok((
            vec!["default".into()],
            Default::default(),
            "default".into(),
            false,
        ))
    }));
    rig.key('l');
    assert!(!rig.open() && rig.app.accounts.status == "backup no longer exists");
}

#[test]
fn enter_on_a_signed_out_claude_profile_is_refused() {
    for usage in [false, true] {
        let mut rig = standard();
        claude_details(&mut rig, &[("default", SIGNED_IN), ("backup", SIGNED_OUT)]);
        rig.app.usage_open = usage;
        rig.app.accounts.focus = 0;
        rig.key('n');
        for _ in 0..8 {
            if focused(&mut rig) == "Claude: backup" {
                break;
            }
            rig.press(KeyCode::Down);
        }
        assert!(focused(&mut rig) == "Claude: backup");
        rig.press(KeyCode::Enter);
        assert!(!rig.app.accounts.picker_open() && rig.app.accounts.selected == "default");
        if usage {
            assert!(rig.app.accounts.focus == 1);
            let note = rig.app.accounts.controls.message();
            assert!(note.as_deref() == Some("backup is not signed in; press l on it"));
        } else {
            shows(
                &mut rig,
                "backup is not signed in; press n, select it, press L",
            );
        }
    }
}

#[test]
fn the_override_line_fits_at_60_columns_and_is_marked_when_cut() {
    let fixture = Fixture::new();
    fixture.standard();
    let file = fixture.root.join("home/.codex/auth.json");
    unsafe { std::env::set_var("DUOLANE_CODEX_AUTH_FILE", file) };
    let mut rig = rig_from(fixture);
    rig.app.usage_open = false;
    rig.key('n');
    let whole = "! unset DUOLANE_CODEX_AUTH_FILE and restart duolane serve";
    let lines = switcher(&mut rig, 60);
    assert!(lines.iter().any(|line| line.contains(whole)), "60");
    let lines = switcher(&mut rig, 45);
    let cut = |line: &&String| line.contains("! unset") && line.ends_with("…│");
    assert!(lines.iter().any(|line| cut(&line)), "45");
}

#[test]
fn the_focused_section_heading_stays_on_the_first_line_when_rows_scroll() {
    let mut rig = on_overview();
    rig.key('n');
    rig.press(KeyCode::Up);
    rig.press(KeyCode::Up);
    let lines = switcher_sized(&mut rig, 120, 9);
    assert!(lines.len() == 9, "{}", lines.len());
    assert!(lines[2].contains("ChatGPT: open sessions"), "2");
    assert!(lines[5].contains("✓ work"), "5");
    rig.press(KeyCode::Up);
    rig.press(KeyCode::Up);
    rig.press(KeyCode::Up);
    let lines = switcher_sized(&mut rig, 120, 9);
    assert!(
        lines[2].contains("ChatGPT: open sessions"),
        "{}",
        lines.len()
    );
    assert!(lines[3].contains("default"), "3");
}

#[test]
fn main_footers_drop_whole_items_until_they_fit() {
    let mut rig = standard();
    let footer = |rig: &mut Rig, width| {
        let shown = overview_footer(rig, width);
        shown.split_whitespace().collect::<Vec<_>>().join(" ")
    };
    for (usage, width, text) in [
        (
            false,
            120,
            "q quit ? help b setup ↑↓/j/k move Tab pane Enter open u usage f filter l detail n switch s session",
        ),
        (
            false,
            80,
            "q quit ? help Tab pane Enter open u usage f filter l detail n switch s session",
        ),
        (
            false,
            60,
            "q quit ? help Enter open u usage n switch s session",
        ),
        (false, 42, "q quit ? help Enter open u usage n switch"),
        (
            true,
            120,
            "q quit ? help b setup ↑↓ move Enter use r refresh Esc back n switch",
        ),
        (
            true,
            80,
            "q quit ? help b setup ↑↓ move Enter use r refresh Esc back n switch",
        ),
        (
            true,
            60,
            "q quit ? help ↑↓ move Enter use r refresh Esc back n switch",
        ),
        (
            true,
            59,
            "q quit ? help Enter use r refresh Esc back n switch",
        ),
        (true, 40, "q quit ? help Esc back n switch"),
    ] {
        rig.app.usage_open = usage;
        assert!(footer(&mut rig, width) == text, "{usage} {width}");
    }
}
