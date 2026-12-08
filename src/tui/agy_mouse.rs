use super::*;
use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::Position;
use std::path::PathBuf;
use std::time::Instant;
use uuid::Uuid;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum ScreenLayer {
    Small,
    Permission,
    Prompt,
    Help,
    Dashboard,
    Usage,
    Details(Uuid),
}

impl ScreenLayer {
    pub(super) fn interactive(self) -> bool {
        matches!(self, Self::Dashboard | Self::Usage | Self::Details(_))
    }
}

pub(super) fn active_layer(
    size: (u16, u16),
    pending: bool,
    prompt: bool,
    help: bool,
    details: Option<Uuid>,
) -> ScreenLayer {
    if size.0 < 60 || size.1 < 16 {
        ScreenLayer::Small
    } else if pending {
        ScreenLayer::Permission
    } else if prompt {
        ScreenLayer::Prompt
    } else if help {
        ScreenLayer::Help
    } else if let Some(id) = details {
        ScreenLayer::Details(id)
    } else {
        ScreenLayer::Dashboard
    }
}

pub(super) fn usage_layer(layer: ScreenLayer, open: bool) -> ScreenLayer {
    if open && layer == ScreenLayer::Dashboard {
        ScreenLayer::Usage
    } else {
        layer
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum FooterAction {
    Tab,
    ProjectFilter,
    ToggleDrawer,
    Cancel,
    Follow,
    Wrap,
    Help,
    Escape,
    Quit,
    Refresh,
    Usage,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct FooterHint {
    pub(super) text: &'static str,
    pub(super) action: Option<FooterAction>,
    pub(super) dimmed: bool,
}

impl FooterHint {
    pub(super) const fn label(text: &'static str) -> Self {
        Self {
            text,
            action: None,
            dimmed: false,
        }
    }

    pub(super) const fn action(text: &'static str, action: FooterAction) -> Self {
        Self {
            text,
            action: Some(action),
            dimmed: false,
        }
    }

    pub(super) const fn action_dimmed(
        text: &'static str,
        action: FooterAction,
        dimmed: bool,
    ) -> Self {
        Self {
            text,
            action: Some(action),
            dimmed,
        }
    }
}

pub(super) fn render_footer_hints(
    frame: &mut ratatui::Frame<'_>,
    area: Rect,
    hints: &[FooterHint],
    targets: &mut Vec<(Rect, FooterAction)>,
) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    frame.render_widget(
        Paragraph::new("").style(Style::default().bg(PANEL_BG)),
        area,
    );
    let mut x = area.x.saturating_add(1);
    for (index, hint) in hints.iter().enumerate() {
        if index > 0 {
            x = x.saturating_add(2);
        }
        if x >= area.right() {
            break;
        }
        let width = cells::display_width(hint.text).min(usize::from(area.right() - x)) as u16;
        if width == 0 {
            break;
        }
        let rect = Rect::new(x, area.y, width, area.height);
        let fg = if hint.dimmed { DIM } else { TEAL };
        frame.render_widget(
            Paragraph::new(hint.text).style(Style::default().fg(fg).bg(PANEL_BG)),
            rect,
        );
        if let Some(action) = hint.action {
            targets.push((rect, action));
        }
        x = x.saturating_add(width);
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct VisibleRows<T> {
    pub(super) body: Rect,
    pub(super) items: Vec<T>,
}

impl<T> Default for VisibleRows<T> {
    fn default() -> Self {
        Self {
            body: Rect::default(),
            items: Vec::new(),
        }
    }
}

impl<T> VisibleRows<T> {
    pub(super) fn hit(&self, column: u16, row: u16) -> Option<&T> {
        if !self.body.contains(Position::new(column, row)) {
            return None;
        }
        self.items.get(usize::from(row - self.body.y))
    }
}

pub(super) fn table_body(area: Rect, block: &Block<'_>) -> Rect {
    let inner = block.inner(area);
    let header_height = 1u16.min(inner.height);
    Rect::new(
        inner.x,
        inner.y.saturating_add(header_height),
        inner.width,
        inner.height - header_height,
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct DrawerTarget {
    pub(super) area: Rect,
    pub(super) available: u16,
}

impl DrawerTarget {
    pub(super) fn top_border(&self, column: u16, row: u16) -> bool {
        row == self.area.y && column >= self.area.x && column < self.area.right()
    }

    pub(super) fn drag_height(&self, row: u16) -> Option<u16> {
        let max = self.available.checked_sub(4)?;
        if max < 3 {
            return None;
        }
        Some(self.area.bottom().saturating_sub(row).clamp(3, max))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ArmedTarget {
    RefreshPlan,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct MouseTargets {
    pub(super) layer: ScreenLayer,
    pub(super) size: (u16, u16),
    pub(super) generation: u64,
    pub(super) valid: bool,
    pub(super) projects_panel: Option<Rect>,
    pub(super) tasks_panel: Option<Rect>,
    pub(super) projects: VisibleRows<PathBuf>,
    pub(super) tasks: VisibleRows<Uuid>,
    pub(super) drawer: Option<DrawerTarget>,
    pub(super) card_buttons: Vec<Rect>,
    pub(super) plan_click_areas: Vec<(selection::PlanCardId, Rect)>,
    pub(super) one_line_band: Option<(Rect, Rect)>,
    pub(super) footer: Vec<(Rect, FooterAction)>,
    pub(super) selection: Vec<selection::Target>,
    pub(super) buffer: Option<ratatui::buffer::Buffer>,
}

impl Default for MouseTargets {
    fn default() -> Self {
        Self::empty(ScreenLayer::Small, (0, 0))
    }
}

impl MouseTargets {
    pub(super) fn for_frame(layer: ScreenLayer, size: (u16, u16)) -> Self {
        Self {
            layer,
            size,
            generation: 0,
            valid: layer.interactive(),
            projects_panel: None,
            tasks_panel: None,
            projects: VisibleRows::default(),
            tasks: VisibleRows::default(),
            drawer: None,
            card_buttons: Vec::new(),
            plan_click_areas: Vec::new(),
            one_line_band: None,
            footer: Vec::new(),
            selection: Vec::new(),
            buffer: None,
        }
    }

    pub(super) fn empty(layer: ScreenLayer, size: (u16, u16)) -> Self {
        Self {
            layer,
            size,
            generation: 0,
            valid: false,
            projects_panel: None,
            tasks_panel: None,
            projects: VisibleRows::default(),
            tasks: VisibleRows::default(),
            drawer: None,
            card_buttons: Vec::new(),
            plan_click_areas: Vec::new(),
            one_line_band: None,
            footer: Vec::new(),
            selection: Vec::new(),
            buffer: None,
        }
    }

    pub(super) fn clear_hits(&mut self) {
        self.valid = false;
        self.projects_panel = None;
        self.tasks_panel = None;
        self.projects = VisibleRows::default();
        self.tasks = VisibleRows::default();
        self.drawer = None;
        self.card_buttons.clear();
        self.plan_click_areas.clear();
        self.one_line_band = None;
        self.footer.clear();
        self.selection.clear();
        self.buffer = None;
    }

    pub(super) fn card_button(&self, column: u16, row: u16) -> Option<ArmedTarget> {
        let pos = Position::new(column, row);
        self.card_buttons
            .iter()
            .any(|rect| rect.contains(pos))
            .then_some(ArmedTarget::RefreshPlan)
    }

    pub(super) fn plan_card_at(&self, at: Position) -> Option<&selection::PlanCardId> {
        self.plan_click_areas
            .iter()
            .find(|(_, rect)| rect.contains(at))
            .map(|(id, _)| id)
    }

    pub(super) fn footer_action(&self, column: u16, row: u16) -> Option<FooterAction> {
        self.footer
            .iter()
            .find(|(rect, _)| rect.contains(Position::new(column, row)))
            .map(|(_, action)| *action)
    }
}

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
                    && let Some(target) = self.targets.card_button(event.column, event.row)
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
                let current = self.targets.card_button(event.column, event.row);
                if let Some(ArmedTarget::RefreshPlan) = self.armed.release(
                    at,
                    &(self.targets.layer, self.targets.generation),
                    self.targets.size,
                    current.as_ref(),
                ) {
                    dashboard.usage.refresh_at(now);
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
                .card_button(event.column, event.row)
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
