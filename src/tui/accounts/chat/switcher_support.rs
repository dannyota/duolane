use super::action_support::Rig;
use super::test_support::*;
use super::usage_mock::*;
use crate::tui::MouseTargets;
use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::buffer::Buffer;
use std::time::SystemTime;

pub(super) fn rig_from(fixture: Fixture) -> Rig {
    rig_with(fixture, |_| {})
}

pub(super) fn rig_with(fixture: Fixture, setup: impl FnOnce(&Mock)) -> Rig {
    let mock = Mock::serve();
    mock.week("acct-default", 42.0);
    mock.week("acct-work", 91.0);
    mock.week("acct-backup", 8.0);
    setup(&mock);
    let mut accounts = mock.production(&fixture);
    accounts.open_live();
    quiet(&mut accounts);
    let mut app = crate::tui::mouse_tests::app_for_accounts_test(accounts);
    app.shutdown = Some(tokio::sync::oneshot::channel().0);
    Rig { app, mock, fixture }
}

pub(super) fn standard() -> Rig {
    let fixture = Fixture::new();
    fixture.standard();
    rig_from(fixture)
}

pub(super) fn on_overview() -> Rig {
    let mut rig = standard();
    rig.app.usage_open = false;
    rig
}

pub(super) fn draw(rig: &mut Rig, width: u16, height: u16) -> (Buffer, MouseTargets) {
    let state = crate::monitor::mock_state().into();
    let mut targets = MouseTargets::default();
    let buffer = crate::tui::tests::draw(width, height, |frame| {
        targets = crate::tui::render_at(
            frame,
            &mut rig.app,
            &state,
            SystemTime::now(),
            jiff::tz::TimeZone::UTC,
        );
    });
    (buffer, targets)
}

pub(super) fn click(rig: &mut Rig, width: u16, text: &str) {
    let (buffer, targets) = draw(rig, width, 30);
    let at = crate::tui::tests::placeholder_position(&buffer, text);
    let (column, row) = at.unwrap_or((u16::MAX, u16::MAX));
    let state = crate::monitor::mock_state().into();
    let mouse = MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column,
        row,
        modifiers: KeyModifiers::NONE,
    };
    rig.app.handle_mouse(mouse, &state, &targets);
}

pub(super) fn switcher(rig: &mut Rig, width: u16) -> Vec<String> {
    boxed(&draw(rig, width, 30).0)
}

fn boxed(buffer: &Buffer) -> Vec<String> {
    let Some((x, y)) = ["╭ Switch account ", "╭ Claude profile "]
        .iter()
        .find_map(|title| crate::tui::tests::placeholder_position(buffer, title))
    else {
        return Vec::new();
    };
    let right = (x..buffer.area.width)
        .find(|&x| buffer[(x, y)].symbol() == "╮")
        .unwrap();
    let mut lines = Vec::new();
    for y in y..buffer.area.height {
        lines.push((x..=right).map(|x| buffer[(x, y)].symbol()).collect());
        if buffer[(x, y)].symbol() == "╰" {
            break;
        }
    }
    lines
}

pub(super) fn focused(rig: &mut Rig) -> String {
    let buffer = draw(rig, 120, 30).0;
    let Some((x, top)) = crate::tui::tests::placeholder_position(&buffer, "╭ Switch account ")
    else {
        return String::new();
    };
    let mut section = "";
    for y in top + 1..buffer.area.height {
        let line: String = (x..buffer.area.width)
            .map(|x| buffer[(x, y)].symbol())
            .collect();
        if line.starts_with('├') {
            break;
        }
        for heading in ["Claude:", "ChatGPT:"] {
            if line.contains(heading) {
                section = heading;
            }
        }
        if buffer[(x + 2, y)].bg == crate::tui::SELECTED_BG {
            let name = line
                .trim_start_matches(['│', ' ', '✓', '★'])
                .split_whitespace()
                .next()
                .unwrap_or_default();
            return format!("{section} {name}");
        }
    }
    String::new()
}

pub(super) fn footer(rig: &mut Rig, width: u16) -> String {
    let lines = switcher(rig, width);
    lines
        .iter()
        .nth_back(1)
        .map(|line| line.trim_matches(['│', ' ']).to_owned())
        .unwrap_or_default()
}

pub(super) fn chat_message(rig: &mut Rig) -> String {
    rig.app.usage_open = true;
    rig.message()
}
