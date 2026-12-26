use super::action_support::Rig;
use super::test_support::*;
use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use std::time::SystemTime;

fn click(rig: &mut Rig, label: &str) {
    let state = crate::monitor::mock_state().into();
    let mut targets = Default::default();
    let screen = crate::tui::tests::draw(120, 44, |frame| {
        let zone = jiff::tz::TimeZone::UTC;
        targets = crate::tui::render_at(frame, &mut rig.app, &state, SystemTime::now(), zone);
    });
    let (column, row) = crate::tui::tests::placeholder_position(&screen, label).unwrap();
    for kind in [
        MouseEventKind::Down(MouseButton::Left),
        MouseEventKind::Up(MouseButton::Left),
    ] {
        let event = MouseEvent {
            kind,
            column: column + 1,
            row,
            modifiers: KeyModifiers::NONE,
        };
        rig.app.handle_mouse(event, &state, &targets);
    }
}

#[test]
fn a_click_on_a_chatgpt_button_acts_as_its_key() {
    let mut rig = Rig::standard();
    for (label, title) in [
        ("[Enter Use]", "Use this ChatGPT account?"),
        ("[L Sign in]", "Sign in to ChatGPT again?"),
        ("[D Remove]", "Sign out and delete this account?"),
        ("[A Add]", "New ChatGPT account name"),
    ] {
        rig.focus("backup");
        click(&mut rig, label);
        assert!(!rig.popup(80, title).is_empty(), "{label}");
        rig.press(crossterm::event::KeyCode::Esc);
    }
    for (label, text) in [
        (
            "[L Sign in]",
            "! the default login belongs to Codex CLI; run codex login",
        ),
        (
            "[D Remove]",
            "! default (~/.codex) belongs to Codex CLI and cannot be removed",
        ),
    ] {
        rig.focus("default");
        click(&mut rig, label);
        assert!(!rig.open() && rig.message() == text, "{label}");
    }
    let expired = lapsed("acct-backup", "lab@example.com", false);
    rig.fixture.home("backup", &expired);
    rig.poll();
    rig.focus("backup");
    click(&mut rig, "[Enter Use]");
    assert!(!rig.open() && rig.message() == "! backup login expired; press l on it");
}
