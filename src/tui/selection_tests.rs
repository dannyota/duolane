use super::selection::{ArmedPress, Effect, Region, Selection};
use ratatui::{
    buffer::Buffer,
    layout::{Position, Rect},
    style::Color,
};

#[test]
fn armed_press_acts_once_on_unmoved_release_and_cancels_for_good() {
    let cell = Position::new(10, 1);
    let mut armed = ArmedPress::<(u8, u64), &str>::default();
    armed.arm("claude", cell, (1, 0), (120, 36));
    assert!(armed.is_armed());
    assert_eq!(
        armed.release(cell, &(1, 0), (120, 36), Some(&"claude")),
        Some("claude")
    );
    assert!(!armed.is_armed());
    assert_eq!(
        armed.release(cell, &(1, 0), (120, 36), Some(&"claude")),
        None
    );

    armed.arm("claude", cell, (1, 0), (120, 36));
    armed.drag(Position::new(11, 1));
    armed.drag(cell);
    assert!(!armed.is_armed());
    assert_eq!(
        armed.release(cell, &(1, 0), (120, 36), Some(&"claude")),
        None
    );

    armed.arm("claude", cell, (1, 0), (120, 36));
    armed.retain(&(1, 1), (120, 36));
    assert_eq!(
        armed.release(cell, &(1, 0), (120, 36), Some(&"claude")),
        None
    );

    armed.arm("claude", cell, (1, 0), (120, 36));
    armed.retain(&(1, 0), (119, 36));
    assert_eq!(
        armed.release(cell, &(1, 0), (120, 36), Some(&"claude")),
        None
    );

    armed.arm("claude", cell, (1, 0), (120, 36));
    assert_eq!(
        armed.release(cell, &(1, 0), (120, 36), Some(&"codex")),
        None
    );
    assert_eq!(
        armed.release(cell, &(1, 0), (120, 36), Some(&"claude")),
        None
    );

    armed.arm("claude", cell, (1, 0), (120, 36));
    armed.cancel();
    assert_eq!(
        armed.release(cell, &(1, 0), (120, 36), Some(&"claude")),
        None
    );
}

#[test]
fn reverse_drag_copies_visible_wide_graphemes_and_freezes() {
    let area = Rect::new(1, 1, 5, 2);
    let mut buffer = Buffer::empty(Rect::new(0, 0, 8, 4));
    buffer.set_string(1, 1, "a界 b", ratatui::style::Style::default());
    buffer.set_string(1, 2, "x@y", ratatui::style::Style::default());
    buffer.set_string(6, 2, "secret", ratatui::style::Style::default());
    let mut s = Selection::<u8, u8>::default();
    assert!(s.press(Region { id: 1, area }, &buffer, Position::new(3, 2), None));
    buffer.set_string(1, 2, "new", ratatui::style::Style::default());
    s.drag(Position::new(2, 1));
    assert_eq!(
        s.release(Position::new(2, 1)),
        Effect::Copy("界 b\nx@y".into())
    );
    let mut frame = Buffer::empty(Rect::new(0, 0, 8, 4));
    s.render(&mut frame, Color::Black, Color::Cyan);
    assert_eq!(frame[(1, 2)].symbol(), "x");
    assert_eq!(frame[(2, 1)].bg, Color::Cyan);
    assert_eq!(frame[(3, 1)].bg, Color::Cyan);
    assert_eq!(s.release(Position::new(2, 1)), Effect::None);
}

#[test]
fn overlap_click_is_deferred_and_movement_cancels_it() {
    let area = Rect::new(0, 0, 3, 1);
    let mut buffer = Buffer::empty(area);
    buffer.set_string(0, 0, "abc", ratatui::style::Style::default());
    let mut s = Selection::<u8, u8>::default();
    s.press(
        Region { id: 1, area },
        &buffer,
        Position::new(0, 0),
        Some(7),
    );
    assert_eq!(s.release(Position::new(0, 0)), Effect::Action(7));
    s.press(
        Region { id: 1, area },
        &buffer,
        Position::new(0, 0),
        Some(7),
    );
    s.drag(Position::new(1, 0));
    assert_eq!(s.release(Position::new(0, 0)), Effect::Copy("a".into()));
    s.press(
        Region { id: 1, area },
        &buffer,
        Position::new(0, 0),
        Some(7),
    );
    s.clear();
    assert_eq!(s.release(Position::new(0, 0)), Effect::None);
}

#[test]
fn wide_endpoint_highlights_both_cells() {
    let area = Rect::new(1, 0, 4, 1);
    let mut buffer = Buffer::empty(area);
    buffer.set_string(1, 0, "界ab", ratatui::style::Style::default());
    let mut s = Selection::<u8, u8>::default();
    s.press(Region { id: 1, area }, &buffer, Position::new(1, 0), None);
    s.drag(Position::new(0, 0));
    s.release(Position::new(0, 0));
    let mut frame = Buffer::empty(area);
    s.render(&mut frame, Color::Black, Color::Cyan);
    assert_eq!(frame[(2, 0)].bg, Color::Cyan);
}

#[test]
fn extraction_enforces_utf8_limit_including_line_break() {
    let area = Rect::new(0, 0, 32_768, 2);
    let mut buffer = Buffer::empty(area);
    buffer.set_string(0, 0, "x".repeat(32_768), ratatui::style::Style::default());
    buffer.set_string(0, 1, "x".repeat(32_768), ratatui::style::Style::default());
    let mut s = Selection::<u8, u8>::default();
    s.press(Region { id: 1, area }, &buffer, Position::new(0, 0), None);
    assert!(
        matches!(s.release(Position::new(32_766, 1)), Effect::Copy(text) if text.len() == 65_536)
    );
    s.press(Region { id: 1, area }, &buffer, Position::new(0, 0), None);
    assert_eq!(s.release(Position::new(32_767, 1)), Effect::TooLarge);
}
