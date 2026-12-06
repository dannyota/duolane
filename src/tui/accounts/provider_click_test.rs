use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use std::time::SystemTime;

pub(super) fn left_click(
    app: &mut crate::tui::MonitorApp,
    state: &crate::monitor::snapshot::MonitorSnapshot,
    now: SystemTime,
    (column, row): (u16, u16),
) {
    for kind in [
        MouseEventKind::Down(MouseButton::Left),
        MouseEventKind::Up(MouseButton::Left),
    ] {
        let mut targets = Default::default();
        crate::tui::tests::draw(190, 32, |frame| {
            targets = crate::tui::render_at(frame, app, state, now, jiff::tz::TimeZone::UTC);
        });
        app.handle_mouse(
            MouseEvent {
                kind,
                column,
                row,
                modifiers: KeyModifiers::NONE,
            },
            state,
            &targets,
        );
    }
}
