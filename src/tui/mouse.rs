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
    pub(super) armed:
        super::selection::ArmedPress<super::monitor_selection::MonitorLayer, ArmedTarget>,
}

impl Default for ActiveResize {
    fn default() -> Self {
        Self {
            height: 10,
            dragging: false,
            position: None,
            selection: Default::default(),
            armed: Default::default(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum ArmedTarget {
    CardRefresh(CardRefresh),
    RequestFilter(super::request_filter::RequestFilter),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CardKind {
    Claude,
    Codex,
    Gemini,
    Connections,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum CardRefresh {
    Claude(String),
    Codex,
    Gemini,
    All,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct CardBodyTarget {
    pub(super) card: CardKind,
    pub(super) body: Rect,
    pub(super) border: Rect,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct CardButtonTarget {
    pub(super) source: CardRefresh,
    pub(super) area: Rect,
}

#[derive(Default)]
pub(super) struct MouseTargets {
    pub(super) size: (u16, u16),
    pub(super) layer: super::monitor_selection::MonitorLayer,
    pub(super) active: Option<(Rect, u16)>,
    pub(super) sessions: VisibleRows,
    pub(super) recent: VisibleRows,
    pub(super) card_bodies: Vec<CardBodyTarget>,
    pub(super) card_buttons: Vec<CardButtonTarget>,
    pub(super) filter_chips: Vec<super::request_filter::FilterChipTarget>,
    pub(super) one_line_band: Option<(Rect, Rect)>,
    pub(super) keys: Vec<(Rect, crossterm::event::KeyCode)>,
    pub(super) chips: Vec<(Rect, super::accounts::Provider)>,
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

    pub(super) fn card_button(&self, column: u16, row: u16) -> Option<&CardButtonTarget> {
        let pos = Position::new(column, row);
        self.card_buttons
            .iter()
            .find(|button| button.area.contains(pos))
    }

    pub(super) fn filter_chip(
        &self,
        column: u16,
        row: u16,
    ) -> Option<&super::request_filter::FilterChipTarget> {
        let pos = Position::new(column, row);
        self.filter_chips
            .iter()
            .find(|chip| chip.area.contains(pos))
    }

    pub(super) fn armed_target(&self, column: u16, row: u16) -> Option<ArmedTarget> {
        self.card_button(column, row)
            .map(|button| ArmedTarget::CardRefresh(button.source.clone()))
            .or_else(|| {
                self.filter_chip(column, row)
                    .map(|chip| ArmedTarget::RequestFilter(chip.filter))
            })
    }

    pub(super) fn card_body_action(
        &self,
        at: Position,
    ) -> Option<super::monitor_selection::Action> {
        self.card_bodies
            .iter()
            .find(|card| {
                matches!(
                    card.card,
                    CardKind::Claude | CardKind::Codex | CardKind::Gemini
                ) && card.body.contains(at)
            })
            .map(|card| super::monitor_selection::Action::OpenUsage(card.card))
    }

    pub(super) fn key(&self, column: u16, row: u16) -> Option<crossterm::event::KeyCode> {
        self.keys
            .iter()
            .find(|(rect, _)| rect.contains(Position::new(column, row)))
            .map(|(_, key)| *key)
    }

    fn chip(&self, column: u16, row: u16) -> Option<super::accounts::Provider> {
        self.chips
            .iter()
            .find(|(rect, _)| rect.contains(Position::new(column, row)))
            .map(|(_, provider)| *provider)
    }

    pub(super) fn hit(&self, column: u16, row: u16) -> Option<MouseTarget> {
        self.sessions
            .hit(column, row)
            .map(MouseTarget::Session)
            .or_else(|| self.recent.hit(column, row).map(MouseTarget::Request))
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
    pub(super) fn mouse_layer(&self) -> super::monitor_selection::MonitorLayer {
        use super::monitor_selection::MonitorLayer;
        if self.show_help
            || self.show_setup
            || self.accounts.confirming()
            || self.accounts.typing()
            || self.accounts.picker_open()
            || self.accounts.reminder_open()
            || self.phase != MonitorPhase::Running
        {
            MonitorLayer::Blocked
        } else if self.usage_open {
            MonitorLayer::Usage
        } else if self.detail.is_some() {
            MonitorLayer::OverviewDetail
        } else {
            MonitorLayer::Overview
        }
    }

    pub(super) fn open_usage(&mut self) {
        self.accounts.clear_overview_banner();
        self.usage_open = true;
        self.accounts.open();
    }

    fn apply_armed_target(&mut self, target: ArmedTarget, state: &MonitorSnapshot) {
        match target {
            ArmedTarget::CardRefresh(CardRefresh::Claude(profile)) => {
                self.accounts.refresh_claude_card(&profile)
            }
            ArmedTarget::CardRefresh(CardRefresh::Codex) => self.accounts.refresh_codex_card(),
            ArmedTarget::CardRefresh(CardRefresh::Gemini) => self.accounts.refresh_gemini_card(),
            ArmedTarget::CardRefresh(CardRefresh::All) => self.accounts.refresh_by_key(),
            ArmedTarget::RequestFilter(filter) => self.set_request_filter(filter, state),
        }
    }

    pub(super) fn refresh_pointer(
        &self,
        pointer: &mut super::pointer::Pointer,
        writer: &mut impl std::io::Write,
        targets: &MouseTargets,
    ) {
        let available = !self.show_help
            && !self.show_setup
            && !self.accounts.confirming()
            && !self.accounts.typing()
            && !self.accounts.picker_open()
            && !self.accounts.reminder_open()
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
            && !self.active_resize.armed.is_armed()
            && !(self.active_resize.dragging
                && mouse.kind == MouseEventKind::Drag(MouseButton::Left))
        {
            return None;
        }
        match size() {
            Ok(size) => self.handle_mouse_sized(mouse, state, targets, size),
            Err(_) => {
                self.active_resize.selection.clear();
                self.active_resize.armed.cancel();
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
            self.active_resize.armed.cancel();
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
        use super::monitor_selection::{Action, MonitorLayer};
        let at = Position::new(mouse.column, mouse.row);
        let current_layer = self.mouse_layer();
        self.active_resize
            .armed
            .retain(&current_layer, targets.size);
        let layer_matches =
            current_layer != MonitorLayer::Blocked && current_layer == targets.layer;
        if !layer_matches {
            self.active_resize.armed.cancel();
            self.active_resize.selection.clear();
        } else {
            if self.active_resize.armed.is_armed() {
                match mouse.kind {
                    MouseEventKind::Up(MouseButton::Left) => {
                        let current_target = targets.armed_target(mouse.column, mouse.row);
                        if let Some(target) = self.active_resize.armed.release(
                            at,
                            &current_layer,
                            targets.size,
                            current_target.as_ref(),
                        ) {
                            self.apply_armed_target(target, state);
                        }
                        self.active_resize.dragging = false;
                        return None;
                    }
                    MouseEventKind::Drag(MouseButton::Left) => {
                        self.active_resize.armed.drag(at);
                        return None;
                    }
                    MouseEventKind::Down(MouseButton::Left) => {
                        self.active_resize.armed.cancel();
                    }
                    _ => {
                        self.active_resize.armed.cancel();
                        return None;
                    }
                }
            }
            use super::selection::Phase;
            match mouse.kind {
                MouseEventKind::Down(MouseButton::Left) => {
                    self.active_resize.selection.pending = None;
                    if !self.usage_open
                        && !targets.active_border(mouse.column, mouse.row)
                        && let Some(target) = targets.armed_target(mouse.column, mouse.row)
                    {
                        self.active_resize.selection.clear();
                        self.active_resize.dragging = false;
                        self.active_resize
                            .armed
                            .arm(target, at, current_layer, targets.size);
                        return None;
                    }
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
                            targets.card_body_action(at)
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
                    match action {
                        Some(Action::OpenUsage(kind)) => {
                            if !self.usage_open
                                && targets.card_body_action(at) == Some(Action::OpenUsage(kind))
                            {
                                self.open_usage();
                            }
                        }
                        Some(action) => {
                            if self.usage_open && Some(action) == self.accounts.selection_action(at)
                            {
                                self.accounts.click(mouse.column, mouse.row);
                            }
                        }
                        None => {}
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
        if self.accounts.reminder_open()
            && !self.show_help
            && !self.show_setup
            && self.phase == MonitorPhase::Running
        {
            self.active_resize.dragging = false;
            return match mouse.kind {
                MouseEventKind::Down(MouseButton::Left) => self
                    .accounts
                    .reminder_click(mouse.column, mouse.row, state, targets.size)
                    .and_then(|code| {
                        self.handle_key(
                            crossterm::event::KeyEvent::new(code, KeyModifiers::NONE),
                            state,
                        )
                    }),
                _ => None,
            };
        }
        if !layer_matches || self.usage_open && self.active_resize.dragging {
            self.active_resize.dragging = false;
            return None;
        }
        if self.active_resize.dragging {
            if mouse.kind == MouseEventKind::Drag(MouseButton::Left)
                && let Some((active, recent_height)) = targets.active
            {
                let available = active.height.saturating_add(recent_height);
                if available > 7 {
                    self.active_resize.height = mouse
                        .row
                        .saturating_sub(active.y)
                        .saturating_add(1)
                        .min(available.saturating_sub(4))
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
        if let Some(provider) = targets.chip(mouse.column, mouse.row) {
            if !self.show_help && !self.show_setup {
                self.accounts.open_picker_in(provider);
            }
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
                    let filtered = self.filtered_recent_indices(state);
                    if let Some(pos) = filtered.iter().position(|&idx| idx == index) {
                        self.recent_selected = pos;
                    }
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
