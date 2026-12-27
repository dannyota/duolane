use super::*;
use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::Position;
use std::time::Instant;

#[path = "agy_mouse_targets.rs"]
mod targets;
pub(super) use targets::{
    ArmedTarget, DrawerTarget, FooterAction, FooterHint, MouseTargets, ScreenLayer, VisibleRows,
    active_layer, render_footer_hints, table_body, usage_layer,
};

#[derive(Default)]
pub(super) struct MouseState {
    pub(super) targets: MouseTargets,
    shown: Option<(ScreenLayer, (u16, u16), u64, Instant)>,
    dragging: bool,
    pub(super) armed: crate::tui::selection::ArmedPress<(ScreenLayer, u64), ArmedTarget>,
    pub(super) selection: selection::State,
}

impl MouseState {
    pub(super) fn mark_frame(&mut self, targets: MouseTargets, flushed: Instant) {
        let changed = self.targets.layer != targets.layer;
        if changed || targets.drawer.is_none() || !targets.layer.interactive() {
            self.dragging = false;
        }
        if !targets.layer.interactive() {
            self.armed.cancel();
        } else {
            self.armed
                .retain(&(targets.layer, targets.generation), targets.size);
        }
        if !self.shown.is_some_and(|(layer, size, generation, _)| {
            layer == targets.layer && size == targets.size && generation == targets.generation
        }) {
            self.shown = Some((targets.layer, targets.size, targets.generation, flushed));
        }
        self.targets = if targets.layer.interactive() {
            targets
        } else {
            MouseTargets::empty(targets.layer, targets.size)
        };
    }

    pub(super) fn reconcile_generation(&mut self, generation: u64) {
        self.selection.reconcile_generation(generation);
        if self.targets.generation != generation {
            self.armed.cancel();
        }
    }

    pub(super) fn end_drag(&mut self) {
        self.dragging = false;
    }

    pub(super) fn dragging(&self) -> bool {
        self.dragging
    }

    pub(super) fn cancel(&mut self) {
        self.dragging = false;
        self.armed.cancel();
        self.selection.clear();
        self.targets.clear_hits();
    }

    pub(super) fn can_act(
        &self,
        layer: ScreenLayer,
        size: (u16, u16),
        generation: u64,
        read_at: Instant,
    ) -> bool {
        layer.interactive()
            && self.targets.valid
            && self.targets.layer == layer
            && self.targets.size == size
            && self.targets.generation == generation
            && self
                .shown
                .is_some_and(|(shown_layer, shown_size, shown_generation, at)| {
                    shown_layer == layer
                        && shown_size == size
                        && shown_generation == generation
                        && read_at >= at
                })
    }

    #[cfg(test)]
    pub(super) fn dispatch(
        &mut self,
        event: MouseEvent,
        dashboard: &mut dashboard::Dashboard,
        screen: &crate::agy::Screen,
    ) -> dashboard::Action {
        self.dispatch_at(event, dashboard, screen, Instant::now())
    }

    pub(super) fn dispatch_at(
        &mut self,
        event: MouseEvent,
        dashboard: &mut dashboard::Dashboard,
        screen: &crate::agy::Screen,
        now: Instant,
    ) -> dashboard::Action {
        let at = Position::new(event.column, event.row);
        match event.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                self.armed.cancel();
                let on_drawer = self
                    .targets
                    .drawer
                    .as_ref()
                    .is_some_and(|drawer| drawer.top_border(event.column, event.row));
                if !on_drawer
                    && let Some(target) = self.targets.armed_target(event.column, event.row)
                {
                    self.selection.clear();
                    self.dragging = false;
                    self.armed.arm(
                        target,
                        at,
                        (self.targets.layer, self.targets.generation),
                        self.targets.size,
                    );
                    return dashboard::Action::None;
                }
                if !on_drawer
                    && self.selection.press(
                        &self.targets.selection,
                        &self.targets.plan_click_areas,
                        self.targets.buffer.as_ref(),
                        at,
                    )
                {
                    self.dragging = false;
                    return dashboard::Action::None;
                }
                self.selection.clear();
            }
            MouseEventKind::Drag(MouseButton::Left) if self.armed.is_armed() => {
                self.armed.drag(at);
                return dashboard::Action::None;
            }
            MouseEventKind::Up(MouseButton::Left) if self.armed.is_armed() => {
                let current = self.targets.armed_target(event.column, event.row);
                match self.armed.release(
                    at,
                    &(self.targets.layer, self.targets.generation),
                    self.targets.size,
                    current.as_ref(),
                ) {
                    Some(ArmedTarget::RefreshPlan) => dashboard.usage.refresh_at(now),
                    Some(ArmedTarget::TaskFilter(filter)) => {
                        self.selection.clear();
                        dashboard.set_task_filter(filter, screen);
                    }
                    None => {}
                }
                self.dragging = false;
                return dashboard::Action::None;
            }
            MouseEventKind::Drag(MouseButton::Left) if self.selection.active() => {
                self.selection.drag(at);
                return dashboard::Action::None;
            }
            MouseEventKind::Up(MouseButton::Left) if self.selection.active() => {
                if !self.selection.region_present(&self.targets.selection) {
                    self.selection.clear();
                    self.dragging = false;
                    return dashboard::Action::None;
                }
                if let Some(action) = self.selection.release(at) {
                    match action {
                        selection::ClickAction::RefreshUsage
                            if self.targets.layer == ScreenLayer::Usage
                                && self.targets.selection.iter().any(|target| {
                                    target.region.id == selection::RegionId::Usage
                                        && target.region.area.contains(at)
                                }) =>
                        {
                            dashboard.usage.refresh_at(now);
                        }
                        selection::ClickAction::OpenUsage(card_id)
                            if self.targets.layer == ScreenLayer::Dashboard
                                && self.targets.plan_card_at(at) == Some(&card_id) =>
                        {
                            dashboard.open_usage(now);
                        }
                        _ => {}
                    }
                }
                self.dragging = false;
                return dashboard::Action::None;
            }
            MouseEventKind::Moved => {
                self.armed.cancel();
                if self.selection.in_progress() {
                    self.selection.clear();
                }
            }
            MouseEventKind::ScrollUp
            | MouseEventKind::ScrollDown
            | MouseEventKind::ScrollLeft
            | MouseEventKind::ScrollRight => {
                self.armed.cancel();
                self.selection.clear();
            }
            MouseEventKind::Down(_) => {
                self.armed.cancel();
                if self.selection.in_progress() {
                    self.selection.clear();
                }
            }
            _ => {}
        }
        if matches!(
            event.kind,
            MouseEventKind::Up(MouseButton::Left) | MouseEventKind::Moved
        ) {
            self.dragging = false;
            return dashboard::Action::None;
        }
        if self.dragging {
            if event.kind == MouseEventKind::Drag(MouseButton::Left) {
                if let Some(height) = self
                    .targets
                    .drawer
                    .as_ref()
                    .and_then(|drawer| drawer.drag_height(event.row))
                {
                    dashboard.set_drawer_height(height);
                }
                return dashboard::Action::None;
            }
            if event.kind == MouseEventKind::Down(MouseButton::Left) {
                self.dragging = false;
            } else {
                return dashboard::Action::None;
            }
        }
        match event.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                if self
                    .targets
                    .drawer
                    .as_ref()
                    .is_some_and(|drawer| drawer.top_border(event.column, event.row))
                {
                    self.dragging = true;
                    return dashboard::Action::None;
                }
                if let Some(action) = self.targets.footer_action(event.column, event.row) {
                    return dashboard.mouse_footer_at(action, screen, now);
                }
                if self.targets.layer == ScreenLayer::Dashboard {
                    if let Some(id) = self.targets.tasks.hit(event.column, event.row).copied() {
                        dashboard.click_task(id, screen);
                        return dashboard::Action::None;
                    }
                    if let Some(path) = self.targets.projects.hit(event.column, event.row).cloned()
                    {
                        dashboard.click_project(path, screen);
                        return dashboard::Action::None;
                    }
                    if self
                        .targets
                        .projects_summary
                        .is_some_and(|rect| rect.contains(at))
                    {
                        dashboard.click_project_summary(screen);
                        return dashboard::Action::None;
                    }
                }
                dashboard::Action::None
            }
            MouseEventKind::ScrollUp | MouseEventKind::ScrollDown => {
                let down = event.kind == MouseEventKind::ScrollDown;
                let pos = Position::new(event.column, event.row);
                match self.targets.layer {
                    ScreenLayer::Details(_) => {
                        if event.column < self.targets.size.0 && event.row < self.targets.size.1 {
                            dashboard.wheel_details(down);
                        }
                    }
                    ScreenLayer::Dashboard => {
                        if self
                            .targets
                            .projects_panel
                            .is_some_and(|rect| rect.contains(pos))
                        {
                            dashboard.wheel_projects(down, screen);
                        } else if self
                            .targets
                            .tasks_panel
                            .is_some_and(|rect| rect.contains(pos))
                        {
                            dashboard.wheel_tasks(down, screen);
                        }
                    }
                    _ => {}
                }
                dashboard::Action::None
            }
            _ => dashboard::Action::None,
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn handle_mouse<B: ratatui::backend::Backend, H: screen_loop::ScreenBridge>(
    hub: &H,
    terminal: &mut Terminal<B>,
    size: &mut impl screen_loop::TerminalSize<B>,
    dashboard: &mut dashboard::Dashboard,
    confirming: &QuitPrompt,
    mouse_state: &mut mouse::MouseState,
    event: crossterm::event::MouseEvent,
    read_at: std::time::Instant,
    now: std::time::Instant,
) -> dashboard::Action {
    let latest = hub.screen(None);
    mouse_state.reconcile_generation(latest.pending_generation);
    if latest.pending.is_some() {
        use crossterm::event::{MouseButton, MouseEventKind};
        let blocked_gesture = matches!(
            event.kind,
            MouseEventKind::Down(MouseButton::Left)
                | MouseEventKind::Drag(MouseButton::Left)
                | MouseEventKind::Up(MouseButton::Left)
        ) && (mouse_state.selection.active()
            && !matches!(event.kind, MouseEventKind::Down(_))
            || mouse_state
                .targets
                .armed_target(event.column, event.row)
                .is_some()
            || mouse_state.targets.selection.iter().any(|target| {
                target
                    .region
                    .area
                    .contains(ratatui::layout::Position::new(event.column, event.row))
            }));
        if hub.review() || blocked_gesture || mouse_state.armed.is_armed() {
            mouse_state.cancel();
            return dashboard::Action::None;
        }
        mouse_state.armed.cancel();
        mouse_state.selection.clear();
    }
    if !mouse_state.selection.retained(&latest) {
        mouse_state.cancel();
        return dashboard::Action::None;
    }
    let Ok(current_size) = size.size(terminal) else {
        mouse_state.cancel();
        return dashboard::Action::None;
    };
    let current_layer = mouse::usage_layer(
        mouse::active_layer(
            current_size,
            false,
            confirming.is_open() || dashboard.has_prompt(),
            dashboard.help,
            dashboard.details_id(),
        ),
        dashboard.usage_open,
    );
    if !mouse_state.can_act(
        current_layer,
        current_size,
        latest.pending_generation,
        read_at,
    ) {
        mouse_state.cancel();
        return dashboard::Action::None;
    }
    let drawer_was_enabled = dashboard.drawer_enabled(current_size);
    let action = mouse_state.dispatch_at(event, dashboard, &latest, now);
    if event.kind == MouseEventKind::Down(MouseButton::Left) {
        mouse_state
            .selection
            .bind_generation(mouse_state.targets.generation);
    }
    if !matches!(
        event.kind,
        crossterm::event::MouseEventKind::Drag(crossterm::event::MouseButton::Left)
    ) && !mouse_state.dragging()
    {
        let next_layer = mouse::usage_layer(
            mouse::active_layer(
                current_size,
                false,
                confirming.is_open() || dashboard.has_prompt(),
                dashboard.help,
                dashboard.details_id(),
            ),
            dashboard.usage_open,
        );
        if next_layer != current_layer
            || (current_layer == mouse::ScreenLayer::Dashboard
                && drawer_was_enabled
                && !dashboard.drawer_enabled(current_size))
        {
            mouse_state.cancel();
        }
    }
    action
}
