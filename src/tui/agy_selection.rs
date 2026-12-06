use super::*;
use crate::tui::selection::{Effect, Phase, Region, Selection};
use ratatui::{buffer::Buffer, layout::Position};
use uuid::Uuid;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum RegionId {
    Live(Uuid),
    Metadata(Uuid),
    Outcome(Uuid),
    Events(Uuid),
    Usage,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Target {
    pub region: Region<RegionId>,
    pub border: Rect,
}

pub(super) fn register(targets: &mut Vec<Target>, id: RegionId, area: Rect, border: Rect) {
    if !area.is_empty() {
        targets.push(Target {
            region: Region { id, area },
            border,
        });
    }
}

#[derive(Default)]
pub(super) struct State {
    selection: Selection<RegionId, ()>,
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

    pub fn in_progress(&self) -> bool {
        matches!(self.selection.phase(), Some(Phase::Armed | Phase::Dragging))
    }

    pub fn retained(&self, screen: &crate::agy::Screen) -> bool {
        let Some(region) = self.selection.region() else {
            return true;
        };
        let id = match region.id {
            RegionId::Usage => return true,
            RegionId::Live(id)
            | RegionId::Metadata(id)
            | RegionId::Outcome(id)
            | RegionId::Events(id) => id,
        };
        screen.tasks.iter().any(|task| task.id == id)
    }

    pub fn press(&mut self, targets: &[Target], buffer: Option<&Buffer>, at: Position) -> bool {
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
        self.selection
            .press(target.region.clone(), buffer, at, None)
    }

    pub fn drag(&mut self, at: Position) {
        self.selection.drag(at);
    }

    pub fn release(&mut self, at: Position) -> bool {
        let usage = self
            .selection
            .region()
            .is_some_and(|region| region.id == RegionId::Usage);
        if let effect @ (Effect::Copy(_) | Effect::TooLarge) = self.selection.release(at) {
            self.pending = Some(effect);
        }
        usage && self.selection.region().is_none()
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
        let text = match self.selection.phase() {
            Some(Phase::Held) => " SELECTED · frozen ",
            Some(_) => " SELECTING · frozen ",
            None => return,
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
}
