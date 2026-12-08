use ratatui::{
    buffer::Buffer,
    layout::{Position, Rect},
    style::Color,
    text::Span,
};

use super::clipboard::MAX_COPY_BYTES;

#[derive(Clone, Debug, PartialEq, Eq)]
struct Armed<L, T> {
    target: T,
    cell: Position,
    layer: L,
    size: (u16, u16),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ArmedPress<L, T> {
    armed: Option<Armed<L, T>>,
}

impl<L, T> Default for ArmedPress<L, T> {
    fn default() -> Self {
        Self { armed: None }
    }
}

impl<L: PartialEq, T: PartialEq> ArmedPress<L, T> {
    pub fn arm(&mut self, target: T, cell: Position, layer: L, size: (u16, u16)) {
        self.armed = Some(Armed {
            target,
            cell,
            layer,
            size,
        });
    }

    pub fn cancel(&mut self) {
        self.armed = None;
    }

    pub fn is_armed(&self) -> bool {
        self.armed.is_some()
    }

    pub fn drag(&mut self, cell: Position) {
        if self.armed.as_ref().is_some_and(|armed| armed.cell != cell) {
            self.armed = None;
        }
    }

    pub fn retain(&mut self, layer: &L, size: (u16, u16)) {
        if self
            .armed
            .as_ref()
            .is_some_and(|armed| armed.layer != *layer || armed.size != size)
        {
            self.armed = None;
        }
    }

    pub fn release(
        &mut self,
        cell: Position,
        layer: &L,
        size: (u16, u16),
        current_target: Option<&T>,
    ) -> Option<T> {
        let armed = self.armed.take()?;
        (armed.cell == cell
            && armed.layer == *layer
            && armed.size == size
            && current_target == Some(&armed.target))
        .then_some(armed.target)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Region<I> {
    pub id: I,
    pub area: Rect,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Effect<A> {
    None,
    Action(A),
    Copy(String),
    TooLarge,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Phase {
    Armed,
    Dragging,
    Held,
}

struct Capture<I, A> {
    region: Region<I>,
    buffer: Buffer,
    anchor: Position,
    end: Position,
    action: Option<A>,
    phase: Phase,
}

pub(super) struct Selection<I, A> {
    capture: Option<Capture<I, A>>,
}

impl<I, A> Default for Selection<I, A> {
    fn default() -> Self {
        Self { capture: None }
    }
}

impl<I, A> Selection<I, A> {
    pub fn clear(&mut self) {
        self.capture = None;
    }

    pub fn region(&self) -> Option<&Region<I>> {
        self.capture.as_ref().map(|capture| &capture.region)
    }

    pub fn phase(&self) -> Option<Phase> {
        self.capture.as_ref().map(|capture| capture.phase)
    }

    pub fn press(
        &mut self,
        region: Region<I>,
        buffer: &Buffer,
        at: Position,
        action: Option<A>,
    ) -> bool
    where
        I: PartialEq,
    {
        let previous = self.capture.take();
        if region.area.is_empty()
            || region.area.intersection(buffer.area) != region.area
            || !region.area.contains(at)
        {
            return false;
        }
        let buffer = previous
            .as_ref()
            .filter(|capture| capture.region == region)
            .map_or(buffer, |capture| &capture.buffer);
        let mut frozen = Buffer::empty(region.area);
        for y in region.area.top()..region.area.bottom() {
            for x in region.area.left()..region.area.right() {
                frozen[(x, y)] = buffer[(x, y)].clone();
            }
        }
        self.capture = Some(Capture {
            region,
            buffer: frozen,
            anchor: at,
            end: at,
            action,
            phase: Phase::Armed,
        });
        true
    }

    pub fn drag(&mut self, at: Position) {
        if let Some(capture) = self
            .capture
            .as_mut()
            .filter(|capture| capture.phase != Phase::Held)
        {
            if at != capture.anchor {
                capture.phase = Phase::Dragging;
                capture.action = None;
            }
            capture.end = clamp(capture.region.area, at);
        }
    }

    pub fn release(&mut self, at: Position) -> Effect<A> {
        self.drag(at);
        let Some(capture) = self.capture.as_mut() else {
            return Effect::None;
        };
        match capture.phase {
            Phase::Held => Effect::None,
            Phase::Armed => {
                let action = capture.action.take();
                self.clear();
                action.map_or(Effect::None, Effect::Action)
            }
            Phase::Dragging => {
                capture.phase = Phase::Held;
                match extract(capture) {
                    Some(text) if text.trim().is_empty() => Effect::None,
                    Some(text) => Effect::Copy(text),
                    None => Effect::TooLarge,
                }
            }
        }
    }

    pub fn render(&self, target: &mut Buffer, foreground: Color, background: Color) {
        let Some(capture) = &self.capture else { return };
        let (start, end) = ordered(capture.anchor, capture.end);
        let area = capture.region.area.intersection(target.area);
        for y in area.top()..area.bottom() {
            let mut x = capture.region.area.left();
            while x < capture.region.area.right() {
                let width = Span::raw(capture.buffer[(x, y)].symbol()).width().max(1);
                let next = x
                    .saturating_add(u16::try_from(width).unwrap_or(u16::MAX))
                    .min(capture.region.area.right());
                let highlight =
                    capture.phase != Phase::Armed && selected(capture, x, y, start, end);
                for column in x.max(area.left())..next.min(area.right()) {
                    let cell = &mut target[(column, y)];
                    *cell = capture.buffer[(column, y)].clone();
                    if highlight {
                        cell.fg = foreground;
                        cell.bg = background;
                    }
                }
                x = next;
            }
        }
    }
}

fn clamp(area: Rect, at: Position) -> Position {
    Position::new(
        at.x.clamp(area.left(), area.right() - 1),
        at.y.clamp(area.top(), area.bottom() - 1),
    )
}

fn ordered(a: Position, b: Position) -> (Position, Position) {
    if (a.y, a.x) <= (b.y, b.x) {
        (a, b)
    } else {
        (b, a)
    }
}

fn selected<I, A>(capture: &Capture<I, A>, x: u16, y: u16, start: Position, end: Position) -> bool {
    let area = capture.region.area;
    let from = if y == start.y { start.x } else { area.left() };
    let to = if y == end.y { end.x } else { area.right() - 1 };
    if y < start.y || y > end.y {
        return false;
    }
    let width = Span::raw(capture.buffer[(x, y)].symbol()).width().max(1);
    let last = usize::from(x).saturating_add(width - 1);
    usize::from(x) <= usize::from(to) && last >= usize::from(from)
}

fn extract<I, A>(capture: &Capture<I, A>) -> Option<String> {
    let (start, end) = ordered(capture.anchor, capture.end);
    let area = capture.region.area;
    let mut output = String::new();
    for y in start.y..=end.y {
        if y != start.y {
            if output.len() == MAX_COPY_BYTES {
                return None;
            }
            output.push('\n');
        }
        let mut spaces = 0usize;
        let mut x = area.left();
        while x < area.right() {
            let symbol = capture.buffer[(x, y)].symbol();
            let width = Span::raw(symbol).width().max(1);
            if selected(capture, x, y, start, end) {
                for character in symbol.chars().filter(|c| !c.is_control()) {
                    if character == ' ' {
                        spaces = spaces.saturating_add(1);
                    } else {
                        if output
                            .len()
                            .saturating_add(spaces)
                            .saturating_add(character.len_utf8())
                            > MAX_COPY_BYTES
                        {
                            return None;
                        }
                        output.extend(std::iter::repeat_n(' ', spaces));
                        spaces = 0;
                        output.push(character);
                    }
                }
            }
            x = x.saturating_add(u16::try_from(width).unwrap_or(u16::MAX));
        }
    }
    Some(output)
}
