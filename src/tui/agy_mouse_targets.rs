use super::*;
use ratatui::layout::Position;
use std::path::PathBuf;
use uuid::Uuid;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in crate::tui::agy_bridge) enum ScreenLayer {
    Small,
    Permission,
    Prompt,
    Help,
    Dashboard,
    Usage,
    Details(Uuid),
}

impl ScreenLayer {
    pub(in crate::tui::agy_bridge) fn interactive(self) -> bool {
        matches!(self, Self::Dashboard | Self::Usage | Self::Details(_))
    }
}

pub(in crate::tui::agy_bridge) fn active_layer(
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

pub(in crate::tui::agy_bridge) fn usage_layer(layer: ScreenLayer, open: bool) -> ScreenLayer {
    if open && layer == ScreenLayer::Dashboard {
        ScreenLayer::Usage
    } else {
        layer
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in crate::tui::agy_bridge) enum FooterAction {
    Tab,
    ProjectFilter,
    ToggleDrawer,
    Filter,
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
pub(in crate::tui::agy_bridge) struct FooterHint {
    pub(super) text: &'static str,
    pub(super) action: Option<FooterAction>,
    pub(super) dimmed: bool,
}

impl FooterHint {
    pub(in crate::tui::agy_bridge) const fn label(text: &'static str) -> Self {
        Self {
            text,
            action: None,
            dimmed: false,
        }
    }

    pub(in crate::tui::agy_bridge) const fn action(
        text: &'static str,
        action: FooterAction,
    ) -> Self {
        Self {
            text,
            action: Some(action),
            dimmed: false,
        }
    }

    pub(in crate::tui::agy_bridge) const fn action_dimmed(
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

pub(in crate::tui::agy_bridge) fn render_footer_hints(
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
pub(in crate::tui::agy_bridge) struct VisibleRows<T> {
    pub(in crate::tui::agy_bridge) body: Rect,
    pub(in crate::tui::agy_bridge) items: Vec<T>,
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
    pub(in crate::tui::agy_bridge) fn hit(&self, column: u16, row: u16) -> Option<&T> {
        if !self.body.contains(Position::new(column, row)) {
            return None;
        }
        self.items.get(usize::from(row - self.body.y))
    }
}

pub(in crate::tui::agy_bridge) fn table_body(area: Rect, block: &Block<'_>) -> Rect {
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
pub(in crate::tui::agy_bridge) struct DrawerTarget {
    pub(in crate::tui::agy_bridge) area: Rect,
    pub(in crate::tui::agy_bridge) available: u16,
}

impl DrawerTarget {
    pub(in crate::tui::agy_bridge) fn top_border(&self, column: u16, row: u16) -> bool {
        row == self.area.y && column >= self.area.x && column < self.area.right()
    }

    pub(in crate::tui::agy_bridge) fn drag_height(&self, row: u16) -> Option<u16> {
        let max = self.available.checked_sub(4)?;
        if max < 3 {
            return None;
        }
        Some(self.area.bottom().saturating_sub(row).clamp(3, max))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::tui::agy_bridge) enum ArmedTarget {
    RefreshPlan,
    TaskFilter(dashboard::TaskFilter),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::tui::agy_bridge) struct MouseTargets {
    pub(in crate::tui::agy_bridge) layer: ScreenLayer,
    pub(in crate::tui::agy_bridge) size: (u16, u16),
    pub(in crate::tui::agy_bridge) generation: u64,
    pub(in crate::tui::agy_bridge) valid: bool,
    pub(in crate::tui::agy_bridge) projects_panel: Option<Rect>,
    pub(in crate::tui::agy_bridge) tasks_panel: Option<Rect>,
    pub(in crate::tui::agy_bridge) projects: VisibleRows<Option<PathBuf>>,
    pub(in crate::tui::agy_bridge) projects_summary: Option<Rect>,
    pub(in crate::tui::agy_bridge) tasks: VisibleRows<Uuid>,
    pub(in crate::tui::agy_bridge) drawer: Option<DrawerTarget>,
    pub(in crate::tui::agy_bridge) card_buttons: Vec<Rect>,
    pub(in crate::tui::agy_bridge) filter_chips:
        Vec<crate::tui::request_filter::ChipTarget<dashboard::TaskFilter>>,
    pub(in crate::tui::agy_bridge) plan_click_areas: Vec<(selection::PlanCardId, Rect)>,
    pub(in crate::tui::agy_bridge) one_line_band: Option<(Rect, Rect)>,
    pub(in crate::tui::agy_bridge) footer: Vec<(Rect, FooterAction)>,
    pub(in crate::tui::agy_bridge) selection: Vec<selection::Target>,
    pub(in crate::tui::agy_bridge) buffer: Option<ratatui::buffer::Buffer>,
}

impl Default for MouseTargets {
    fn default() -> Self {
        Self::empty(ScreenLayer::Small, (0, 0))
    }
}

impl MouseTargets {
    pub(in crate::tui::agy_bridge) fn for_frame(layer: ScreenLayer, size: (u16, u16)) -> Self {
        Self {
            layer,
            size,
            generation: 0,
            valid: layer.interactive(),
            projects_panel: None,
            tasks_panel: None,
            projects: VisibleRows::default(),
            projects_summary: None,
            tasks: VisibleRows::default(),
            drawer: None,
            card_buttons: Vec::new(),
            filter_chips: Vec::new(),
            plan_click_areas: Vec::new(),
            one_line_band: None,
            footer: Vec::new(),
            selection: Vec::new(),
            buffer: None,
        }
    }

    pub(in crate::tui::agy_bridge) fn empty(layer: ScreenLayer, size: (u16, u16)) -> Self {
        Self {
            layer,
            size,
            generation: 0,
            valid: false,
            projects_panel: None,
            tasks_panel: None,
            projects: VisibleRows::default(),
            projects_summary: None,
            tasks: VisibleRows::default(),
            drawer: None,
            card_buttons: Vec::new(),
            filter_chips: Vec::new(),
            plan_click_areas: Vec::new(),
            one_line_band: None,
            footer: Vec::new(),
            selection: Vec::new(),
            buffer: None,
        }
    }

    pub(in crate::tui::agy_bridge) fn clear_hits(&mut self) {
        self.valid = false;
        self.projects_panel = None;
        self.tasks_panel = None;
        self.projects = VisibleRows::default();
        self.projects_summary = None;
        self.tasks = VisibleRows::default();
        self.drawer = None;
        self.card_buttons.clear();
        self.filter_chips.clear();
        self.plan_click_areas.clear();
        self.one_line_band = None;
        self.footer.clear();
        self.selection.clear();
        self.buffer = None;
    }

    pub(in crate::tui::agy_bridge) fn card_button(
        &self,
        column: u16,
        row: u16,
    ) -> Option<ArmedTarget> {
        let pos = Position::new(column, row);
        self.card_buttons
            .iter()
            .any(|rect| rect.contains(pos))
            .then_some(ArmedTarget::RefreshPlan)
    }

    pub(in crate::tui::agy_bridge) fn filter_chip(
        &self,
        column: u16,
        row: u16,
    ) -> Option<dashboard::TaskFilter> {
        let pos = Position::new(column, row);
        self.filter_chips
            .iter()
            .find(|chip| chip.area.contains(pos))
            .map(|chip| chip.filter)
    }

    pub(in crate::tui::agy_bridge) fn armed_target(
        &self,
        column: u16,
        row: u16,
    ) -> Option<ArmedTarget> {
        self.card_button(column, row)
            .or_else(|| self.filter_chip(column, row).map(ArmedTarget::TaskFilter))
    }

    pub(in crate::tui::agy_bridge) fn plan_card_at(
        &self,
        at: Position,
    ) -> Option<&selection::PlanCardId> {
        self.plan_click_areas
            .iter()
            .find(|(_, rect)| rect.contains(at))
            .map(|(id, _)| id)
    }

    pub(in crate::tui::agy_bridge) fn footer_action(
        &self,
        column: u16,
        row: u16,
    ) -> Option<FooterAction> {
        self.footer
            .iter()
            .find(|(rect, _)| rect.contains(Position::new(column, row)))
            .map(|(_, action)| *action)
    }
}
