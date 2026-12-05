use super::{DetailSelection, DetailView, FocusPane, MonitorExit, MonitorPhase, MonitorSnapshot};
use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::Frame;
use ratatui::layout::{Position, Rect};
use ratatui::widgets::{Block, Row, Table, TableState};

#[derive(Default)]
pub(super) struct VisibleRows {
    body: Rect,
    indices: Vec<usize>,
}

impl VisibleRows {
    fn hit(&self, column: u16, row: u16) -> Option<usize> {
        if !self.body.contains(Position::new(column, row)) {
            return None;
        }
        self.indices.get(usize::from(row - self.body.y)).copied()
    }
}

pub(super) enum MouseTarget {
    Session(usize),
    Request(usize),
}

pub(super) struct ActiveResize {
    pub(super) height: u16,
    dragging: bool,
    position: Option<(u16, u16)>,
    pub(super) selection: super::monitor_selection::MonitorSelection,
}

impl Default for ActiveResize {
    fn default() -> Self {
        Self {
            height: 10,
            dragging: false,
            position: None,
            selection: Default::default(),
        }
    }
}

#[derive(Default)]
pub(super) struct MouseTargets {
    pub(super) size: (u16, u16),
    pub(super) active: Option<(Rect, u16)>,
    pub(super) sessions: VisibleRows,
    pub(super) recent: VisibleRows,
    pub(super) events: VisibleRows,
    pub(super) keys: Vec<(Rect, crossterm::event::KeyCode)>,
    pub(super) selection: Vec<super::monitor_selection::Target>,
    pub(super) buffer: Option<ratatui::buffer::Buffer>,
}

impl MouseTargets {
    fn active_border(&self, column: u16, row: u16) -> bool {
        self.active.is_some_and(|(active, _)| {
            active.height >= 2
                && row == active.y + active.height - 1
                && column >= active.x
                && column < active.right()
        })
    }

    pub(super) fn key(&self, column: u16, row: u16) -> Option<crossterm::event::KeyCode> {
        self.keys
            .iter()
            .find(|(rect, _)| rect.contains(Position::new(column, row)))
            .map(|(_, key)| *key)
    }

    pub(super) fn hit(&self, column: u16, row: u16) -> Option<MouseTarget> {
        self.sessions
            .hit(column, row)
            .map(MouseTarget::Session)
            .or_else(|| {
                self.recent
                    .hit(column, row)
                    .or_else(|| self.events.hit(column, row))
                    .map(MouseTarget::Request)
            })
    }
}

pub(super) fn render_clickable_table(
    frame: &mut Frame<'_>,
    area: Rect,
    table: Table<'_>,
    block: Block<'_>,
    header: Row<'_>,
    state: &mut TableState,
    indices: impl Iterator<Item = usize>,
) -> VisibleRows {
    const HEADER_HEIGHT: u16 = 1;
    let inner = block.inner(area);
    let header_height = HEADER_HEIGHT.min(inner.height);
    let body = Rect::new(
        inner.x,
        inner.y.saturating_add(header_height),
        inner.width,
        inner.height - header_height,
    );
    frame.render_stateful_widget(
        table.block(block).header(header.height(HEADER_HEIGHT)),
        area,
        state,
    );
    let indices = indices
        .skip(state.offset())
        .take(usize::from(body.height))
        .collect();
    VisibleRows { body, indices }
}

impl super::MonitorApp {
    pub(super) fn refresh_pointer(
        &self,
        pointer: &mut super::pointer::Pointer,
        writer: &mut impl std::io::Write,
        targets: &MouseTargets,
    ) {
        let available = !self.show_help
            && !self.show_setup
            && !self.accounts.confirming()
            && !self.accounts.picker_open()
            && self.phase == MonitorPhase::Running
            && !self.usage_open;
        let resize = available
            && (self.active_resize.dragging
                || self
                    .active_resize
                    .position
                    .is_some_and(|(column, row)| targets.active_border(column, row)));
        let _ = pointer.update(writer, resize);
    }

    pub(super) fn handle_mouse_query(
        &mut self,
        mouse: MouseEvent,
        state: &MonitorSnapshot,
        targets: &MouseTargets,
        size: impl FnOnce() -> std::io::Result<(u16, u16)>,
    ) -> Option<MonitorExit> {
        self.active_resize.position = Some((mouse.column, mouse.row));
        if matches!(
            mouse.kind,
            MouseEventKind::Up(MouseButton::Left)
                | MouseEventKind::Moved
                | MouseEventKind::Down(MouseButton::Left)
        ) {
            self.active_resize.dragging = false;
        }
        if mouse.kind != MouseEventKind::Down(MouseButton::Left)
            && self.active_resize.selection.selection.region().is_none()
            && !(self.active_resize.dragging
                && mouse.kind == MouseEventKind::Drag(MouseButton::Left))
        {
            return None;
        }
        match size() {
            Ok(size) => self.handle_mouse_sized(mouse, state, targets, size),
            Err(_) => {
                self.active_resize.selection.clear();
                None
            }
        }
    }

    pub(super) fn handle_mouse_sized(
        &mut self,
        mouse: MouseEvent,
        state: &MonitorSnapshot,
        targets: &MouseTargets,
        size: (u16, u16),
    ) -> Option<MonitorExit> {
        if targets.size != size {
            self.active_resize.selection.clear();
            return None;
        }
        self.handle_mouse(mouse, state, targets)
    }

    pub(super) fn handle_mouse(
        &mut self,
        mouse: MouseEvent,
        state: &MonitorSnapshot,
        targets: &MouseTargets,
    ) -> Option<MonitorExit> {
        let at = Position::new(mouse.column, mouse.row);
        let selection_available = !self.show_help
            && !self.show_setup
            && !self.accounts.confirming()
            && !self.accounts.picker_open()
            && self.phase == MonitorPhase::Running;
        if !selection_available {
            self.active_resize.selection.clear();
        } else {
            use super::selection::Phase;
            match mouse.kind {
                MouseEventKind::Down(MouseButton::Left) => {
                    self.active_resize.selection.pending = None;
                    if !(!self.usage_open && targets.active_border(mouse.column, mouse.row))
                        && let Some(target) = targets
                            .selection
                            .iter()
                            .find(|target| target.region.area.contains(at))
                        && let Some(buffer) = targets.buffer.as_ref()
                    {
                        let action = if self.usage_open {
                            self.accounts.selection_action(at)
                        } else {
                            None
                        };
                        if self.active_resize.selection.selection.press(
                            target.region.clone(),
                            buffer,
                            at,
                            action,
                        ) {
                            return None;
                        }
                    }
                    self.active_resize.selection.clear();
                }
                MouseEventKind::Drag(MouseButton::Left)
                    if self.active_resize.selection.selection.region().is_some() =>
                {
                    self.active_resize.selection.selection.drag(at);
                    return None;
                }
                MouseEventKind::Up(MouseButton::Left)
                    if self.active_resize.selection.selection.region().is_some() =>
                {
                    let valid_region =
                        self.active_resize
                            .selection
                            .selection
                            .region()
                            .is_some_and(|region| {
                                targets
                                    .selection
                                    .iter()
                                    .any(|target| target.region == *region)
                            });
                    if !valid_region {
                        self.active_resize.selection.clear();
                        return None;
                    }
                    let action = self.active_resize.selection.finish(at);
                    if action.is_some() && action == self.accounts.selection_action(at) {
                        self.accounts.click(mouse.column, mouse.row);
                    }
                    return None;
                }
                MouseEventKind::Down(_) | MouseEventKind::Moved => {
                    if self.active_resize.selection.selection.phase() != Some(Phase::Held) {
                        self.active_resize.selection.clear();
                    }
                }
                MouseEventKind::ScrollUp
                | MouseEventKind::ScrollDown
                | MouseEventKind::ScrollLeft
                | MouseEventKind::ScrollRight => self.active_resize.selection.clear(),
                _ => {}
            }
        }
        if matches!(
            mouse.kind,
            MouseEventKind::Up(MouseButton::Left)
                | MouseEventKind::Moved
                | MouseEventKind::Down(MouseButton::Left)
        ) {
            self.active_resize.dragging = false;
        }
        if self.accounts.picker_open()
            && !self.show_help
            && !self.show_setup
            && self.phase == MonitorPhase::Running
        {
            self.active_resize.dragging = false;
            return match mouse.kind {
                MouseEventKind::Down(MouseButton::Left) => self
                    .accounts
                    .picker_click(mouse.column, mouse.row)
                    .and_then(|code| {
                        self.handle_key(
                            crossterm::event::KeyEvent::new(code, KeyModifiers::NONE),
                            state,
                        )
                    }),
                _ => None,
            };
        }
        if self.show_help
            || self.accounts.confirming()
            || self.show_setup
            || self.phase != MonitorPhase::Running
            || self.usage_open && self.active_resize.dragging
        {
            self.active_resize.dragging = false;
            return None;
        }
        if self.active_resize.dragging {
            if mouse.kind == MouseEventKind::Drag(MouseButton::Left)
                && let Some((active, recent_height)) = targets.active
            {
                let available = active.height.saturating_add(recent_height);
                if available > 6 {
                    self.active_resize.height = mouse
                        .row
                        .saturating_sub(active.y)
                        .saturating_add(1)
                        .min(available.saturating_sub(3))
                        .max(3);
                }
            }
            return None;
        }
        if mouse.kind != MouseEventKind::Down(MouseButton::Left) {
            return None;
        }
        if !self.usage_open && targets.active_border(mouse.column, mouse.row) {
            self.active_resize.dragging = true;
            return None;
        }
        if let Some(code) = targets.key(mouse.column, mouse.row) {
            return self.handle_key(
                crossterm::event::KeyEvent::new(code, KeyModifiers::NONE),
                state,
            );
        }
        if self.usage_open {
            return self
                .accounts
                .click(mouse.column, mouse.row)
                .and_then(|code| {
                    self.handle_key(
                        crossterm::event::KeyEvent::new(code, KeyModifiers::NONE),
                        state,
                    )
                });
        }
        match targets.hit(mouse.column, mouse.row) {
            Some(MouseTarget::Session(index)) => {
                if let Some(session) = state.sessions.get(index) {
                    self.accounts.clear_overview_banner();
                    self.focus = FocusPane::Sessions;
                    self.selected = index;
                    self.detail = Some(DetailView::Session(DetailSelection::Pinned(
                        session.session_id.clone(),
                    )));
                }
            }
            Some(MouseTarget::Request(index)) => {
                if let Some(request) = state.recent.get(index) {
                    self.focus = FocusPane::Recent;
                    self.recent_selected = index;
                    self.detail = Some(DetailView::Request(DetailSelection::Pinned(
                        request.request_id.clone(),
                    )));
                }
            }
            None => {}
        }
        None
    }
}
