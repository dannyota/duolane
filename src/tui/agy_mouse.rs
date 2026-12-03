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
    Details(Uuid),
}

impl ScreenLayer {
    pub(super) fn interactive(self) -> bool {
        matches!(self, Self::Dashboard | Self::Details(_))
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct MouseTargets {
    pub(super) layer: ScreenLayer,
    pub(super) size: (u16, u16),
    pub(super) valid: bool,
    pub(super) projects_panel: Option<Rect>,
    pub(super) tasks_panel: Option<Rect>,
    pub(super) projects: VisibleRows<PathBuf>,
    pub(super) tasks: VisibleRows<Uuid>,
    pub(super) drawer: Option<DrawerTarget>,
    pub(super) footer: Vec<(Rect, FooterAction)>,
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
            valid: layer.interactive(),
            projects_panel: None,
            tasks_panel: None,
            projects: VisibleRows::default(),
            tasks: VisibleRows::default(),
            drawer: None,
            footer: Vec::new(),
        }
    }

    pub(super) fn empty(layer: ScreenLayer, size: (u16, u16)) -> Self {
        Self {
            layer,
            size,
            valid: false,
            projects_panel: None,
            tasks_panel: None,
            projects: VisibleRows::default(),
            tasks: VisibleRows::default(),
            drawer: None,
            footer: Vec::new(),
        }
    }

    pub(super) fn clear_hits(&mut self) {
        self.valid = false;
        self.projects_panel = None;
        self.tasks_panel = None;
        self.projects = VisibleRows::default();
        self.tasks = VisibleRows::default();
        self.drawer = None;
        self.footer.clear();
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
    shown: Option<(ScreenLayer, (u16, u16), Instant)>,
    dragging: bool,
}

impl MouseState {
    pub(super) fn mark_frame(&mut self, targets: MouseTargets, flushed: Instant) {
        let changed = self.targets.layer != targets.layer;
        if changed || targets.drawer.is_none() || !targets.layer.interactive() {
            self.dragging = false;
        }
        if !self
            .shown
            .is_some_and(|(layer, size, _)| layer == targets.layer && size == targets.size)
        {
            self.shown = Some((targets.layer, targets.size, flushed));
        }
        self.targets = if targets.layer.interactive() {
            targets
        } else {
            MouseTargets::empty(targets.layer, targets.size)
        };
    }

    pub(super) fn end_drag(&mut self) {
        self.dragging = false;
    }

    pub(super) fn dragging(&self) -> bool {
        self.dragging
    }

    pub(super) fn cancel(&mut self) {
        self.dragging = false;
        self.targets.clear_hits();
    }

    pub(super) fn can_act(&self, layer: ScreenLayer, size: (u16, u16), read_at: Instant) -> bool {
        layer.interactive()
            && self.targets.valid
            && self.targets.layer == layer
            && self.targets.size == size
            && self.shown.is_some_and(|(shown_layer, shown_size, at)| {
                shown_layer == layer && shown_size == size && read_at >= at
            })
    }

    pub(super) fn dispatch(
        &mut self,
        event: MouseEvent,
        dashboard: &mut dashboard::Dashboard,
        screen: &crate::agy::Screen,
    ) -> dashboard::Action {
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
                    return dashboard.mouse_footer(action, screen);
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
