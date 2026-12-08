use super::*;
use crate::tui::selection::{Effect, Phase, Region, Selection};
use ratatui::{buffer::Buffer, layout::Position};
use uuid::Uuid;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum MarkLocation {
    TopBorder,
    BottomBorder,
    Slot,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum PlanCardId {
    State,
    Group(usize, String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum ClickAction {
    OpenUsage(PlanCardId),
    RefreshUsage,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum RegionId {
    Live(Uuid),
    Metadata(Uuid),
    Outcome(Uuid),
    Events(Uuid),
    Usage,
    PlanCard(PlanCardId),
    BridgeCard,
    OneLineBand,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Target {
    pub region: Region<RegionId>,
    pub border: Rect,
    pub mark: MarkLocation,
}

pub(super) fn register(targets: &mut Vec<Target>, id: RegionId, area: Rect, border: Rect) {
    register_marked(targets, id, area, border, MarkLocation::TopBorder);
}

pub(super) fn register_marked(
    targets: &mut Vec<Target>,
    id: RegionId,
    area: Rect,
    border: Rect,
    mark: MarkLocation,
) {
    if !area.is_empty() {
        targets.push(Target {
            region: Region { id, area },
            border,
            mark,
        });
    }
}

#[derive(Default)]
pub(super) struct State {
    selection: Selection<RegionId, ClickAction>,
    pending: Option<Effect<()>>,
    generation: Option<u64>,
}

impl State {
    pub fn clear(&mut self) {
        self.selection.clear();
        self.pending = None;
        self.generation = None;
    }

    pub fn reconcile_generation(&mut self, generation: u64) {
        if self.generation.is_some_and(|old| old != generation) {
            self.clear();
        }
    }

    pub fn bind_generation(&mut self, generation: u64) {
        if self.active() {
            self.generation = Some(generation);
        }
    }

    pub fn generation_matches(&self, generation: u64) -> bool {
        self.generation == Some(generation)
    }

    pub fn active(&self) -> bool {
        self.selection.region().is_some()
    }

    pub fn is_one_line_band(&self) -> bool {
        self.selection
            .region()
            .is_some_and(|region| region.id == RegionId::OneLineBand)
    }

    pub fn in_progress(&self) -> bool {
        matches!(self.selection.phase(), Some(Phase::Armed | Phase::Dragging))
    }

    pub fn retained(&self, screen: &crate::agy::Screen) -> bool {
        let Some(region) = self.selection.region() else {
            return true;
        };
        let id = match region.id {
            RegionId::Usage
            | RegionId::PlanCard(_)
            | RegionId::BridgeCard
            | RegionId::OneLineBand => return true,
            RegionId::Live(id)
            | RegionId::Metadata(id)
            | RegionId::Outcome(id)
            | RegionId::Events(id) => id,
        };
        screen.tasks.iter().any(|task| task.id == id)
    }

    pub fn region_present(&self, targets: &[Target]) -> bool {
        self.selection
            .region()
            .is_some_and(|region| targets.iter().any(|target| target.region == *region))
    }

    pub fn press(
        &mut self,
        targets: &[Target],
        plan_click_areas: &[(PlanCardId, Rect)],
        buffer: Option<&Buffer>,
        at: Position,
    ) -> bool {
        self.pending = None;
        self.generation = None;
        let Some((target, buffer)) = targets
            .iter()
            .find(|target| target.region.area.contains(at))
            .zip(buffer)
        else {
            self.clear();
            return false;
        };
        let action = match &target.region.id {
            RegionId::Usage => Some(ClickAction::RefreshUsage),
            RegionId::PlanCard(_) | RegionId::OneLineBand => plan_click_areas
                .iter()
                .find(|(_, rect)| rect.contains(at))
                .map(|(id, _)| ClickAction::OpenUsage(id.clone())),
            _ => None,
        };
        self.selection
            .press(target.region.clone(), buffer, at, action)
    }

    pub fn drag(&mut self, at: Position) {
        self.selection.drag(at);
    }

    pub fn release(&mut self, at: Position) -> Option<ClickAction> {
        match self.selection.release(at) {
            Effect::Action(action) => Some(action),
            Effect::Copy(text) => {
                self.pending = Some(Effect::Copy(text));
                None
            }
            Effect::TooLarge => {
                self.pending = Some(Effect::TooLarge);
                None
            }
            Effect::None => None,
        }
    }

    pub fn take_copy_intent(&mut self) -> Option<Effect<()>> {
        self.pending.take()
    }

    pub fn render(&mut self, buffer: &mut Buffer, targets: &[Target], allowed: bool) {
        let Some(region) = self.selection.region() else {
            return;
        };
        let Some(target) = targets
            .iter()
            .find(|target| target.region == *region)
            .filter(|_| allowed)
        else {
            self.clear();
            return;
        };
        self.selection.render(buffer, BG, TEAL);
        let held = matches!(self.selection.phase(), Some(Phase::Held));
        let Some(_) = self.selection.phase() else {
            return;
        };
        match target.mark {
            MarkLocation::TopBorder => {
                let text = if held {
                    " SELECTED · frozen "
                } else {
                    " SELECTING · frozen "
                };
                if target.border.width > 2 && target.border.height > 0 {
                    buffer.set_span(
                        target.border.x + 1,
                        target.border.y,
                        &Span::styled(text, Style::default().fg(TEAL)),
                        target.border.width - 2,
                    );
                }
            }
            MarkLocation::BottomBorder => {
                let text = if held {
                    " SELECTED · frozen "
                } else {
                    " SELECTING · frozen "
                };
                if target.border.width > 2 && target.border.height > 0 {
                    buffer.set_span(
                        target.border.x + 1,
                        target.border.bottom() - 1,
                        &Span::styled(text, Style::default().fg(TEAL)),
                        target.border.width - 2,
                    );
                }
            }
            MarkLocation::Slot => {
                let text = if held {
                    "SELECTED · frozen"
                } else {
                    "SELECTING · frozen"
                };
                if target.border.width > 0 && target.border.height > 0 {
                    let blank = " ".repeat(usize::from(target.border.width));
                    buffer.set_span(
                        target.border.x,
                        target.border.y,
                        &Span::styled(blank, Style::default().bg(BG)),
                        target.border.width,
                    );
                    buffer.set_span(
                        target.border.x,
                        target.border.y,
                        &Span::styled(text, Style::default().fg(TEAL).bg(BG)),
                        target.border.width,
                    );
                }
            }
        }
    }
}
