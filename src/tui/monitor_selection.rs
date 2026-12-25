use std::time::{Duration, Instant};

use ratatui::{
    buffer::Buffer,
    layout::{Position, Rect},
    text::Span,
};

use super::{
    BG, TEAL,
    selection::{Effect, Phase, Region, Selection},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(super) enum MonitorLayer {
    #[default]
    Overview,
    OverviewDetail,
    Usage,
    Blocked,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum MarkLocation {
    TopBorder,
    BottomBorder,
    Slot,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum RegionId {
    Profiles(Vec<(String, Option<String>)>),
    Claude,
    Message,
    Chat,
    ChatRows(Vec<(String, crate::codex_accounts::view::LoginBinding)>),
    ChatMessage,
    Session(Option<String>),
    Request(String),
    Card(super::mouse::CardKind),
    OneLineBand,
    Drawer,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Action {
    Profile(String, String),
    Chat,
    ChatRow(String, crate::codex_accounts::view::LoginBinding),
    ChatPane,
    ClaudePane,
    OpenUsage(super::mouse::CardKind),
}

#[derive(Clone)]
pub(super) struct Target {
    pub region: Region<RegionId>,
    pub border: Rect,
    pub mark: MarkLocation,
}

#[derive(Default)]
pub(super) struct MonitorSelection {
    pub selection: Selection<RegionId, Action>,
    pub pending: Option<String>,
    notice: Option<(&'static str, Instant)>,
}

impl MonitorSelection {
    pub fn clear(&mut self) {
        self.selection.clear();
        self.pending = None;
    }

    pub fn notice(&self) -> Option<&'static str> {
        self.notice
            .filter(|(_, at)| at.elapsed() < Duration::from_secs(2))
            .map(|(text, _)| text)
    }

    pub fn set_notice(&mut self, text: &'static str) {
        self.notice = Some((text, Instant::now()));
    }

    pub fn send_pending(&mut self, writer: &mut impl std::io::Write) -> bool {
        let Some(text) = self.pending.take() else {
            return false;
        };
        match super::clipboard::send(writer, &text) {
            Ok(super::clipboard::CopyResult::Sent) => self.set_notice("Copy sent to terminal"),
            Ok(super::clipboard::CopyResult::TooLarge) => {
                self.set_notice("Copy not sent: selection exceeds 64 KiB")
            }
            Ok(super::clipboard::CopyResult::Empty) => {}
            Err(_) => {
                self.set_notice("Copy request failed");
                return true;
            }
        }
        false
    }

    pub fn finish(&mut self, at: Position) -> Option<Action> {
        match self.selection.release(at) {
            Effect::Action(action) => Some(action),
            Effect::Copy(text) => {
                self.pending = Some(text);
                None
            }
            Effect::TooLarge => {
                self.set_notice("Copy not sent: selection exceeds 64 KiB");
                None
            }
            Effect::None => None,
        }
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
        let Some(phase) = self.selection.phase() else {
            return;
        };
        let border = target.border;
        match target.mark {
            MarkLocation::TopBorder => {
                let text = if phase == Phase::Held {
                    " SELECTED · frozen "
                } else {
                    " SELECTING · frozen "
                };
                if border.width > 2 && border.height > 0 {
                    buffer.set_span(
                        border.x + 1,
                        border.y,
                        &Span::styled(text, ratatui::style::Style::default().fg(TEAL)),
                        border.width - 2,
                    );
                }
            }
            MarkLocation::BottomBorder => {
                let text = if phase == Phase::Held {
                    " SELECTED · frozen "
                } else {
                    " SELECTING · frozen "
                };
                if border.width > 2 && border.height >= 2 && border.bottom() <= buffer.area.bottom()
                {
                    buffer.set_span(
                        border.x + 1,
                        border.bottom() - 1,
                        &Span::styled(text, ratatui::style::Style::default().fg(TEAL)),
                        border.width - 2,
                    );
                }
            }
            MarkLocation::Slot => {
                let text = if phase == Phase::Held {
                    "SELECTED · frozen"
                } else {
                    "SELECTING · frozen"
                };
                let slot = border.intersection(buffer.area);
                if slot.width > 0 && slot.height > 0 {
                    for x in slot.left()..slot.right() {
                        let cell = &mut buffer[(x, slot.y)];
                        cell.set_symbol(" ");
                        cell.set_style(ratatui::style::Style::default().fg(TEAL).bg(BG));
                    }
                    let text_w = super::cells::display_width(text) as u16;
                    let x = slot.right().saturating_sub(text_w).max(slot.left());
                    buffer.set_span(
                        x,
                        slot.y,
                        &Span::styled(text, ratatui::style::Style::default().fg(TEAL).bg(BG)),
                        slot.right().saturating_sub(x),
                    );
                }
            }
        }
    }
}

impl super::MonitorApp {
    pub(super) fn handle_terminal_change(&mut self, event: &crossterm::event::Event) {
        if matches!(
            event,
            crossterm::event::Event::FocusLost | crossterm::event::Event::Resize(_, _)
        ) {
            self.active_resize.selection.clear();
            self.active_resize.armed.cancel();
        }
    }
}

pub(super) fn register_overview_cards(targets: &mut super::MouseTargets) {
    if let Some((line, slot)) = targets.one_line_band {
        if !line.is_empty() {
            targets.selection.push(Target {
                region: Region {
                    id: RegionId::OneLineBand,
                    area: line,
                },
                border: slot,
                mark: MarkLocation::Slot,
            });
        }
        return;
    }
    for card in &targets.card_bodies {
        if !card.body.is_empty() {
            targets.selection.push(Target {
                region: Region {
                    id: RegionId::Card(card.card),
                    area: card.body,
                },
                border: card.border,
                mark: MarkLocation::BottomBorder,
            });
        }
    }
}

pub(super) fn register_usage(app: &super::MonitorApp, targets: &mut super::MouseTargets) {
    targets.selection = app
        .accounts
        .selection_regions()
        .into_iter()
        .map(|(id, area, border)| Target {
            region: Region { id, area },
            border,
            mark: MarkLocation::TopBorder,
        })
        .collect();
}

pub(super) fn register_detail(
    app: &super::MonitorApp,
    state: &super::MonitorSnapshot,
    area: Rect,
    targets: &mut super::MouseTargets,
) {
    let detail_id = match &app.detail {
        Some(super::DetailView::Session(detail)) => state
            .sessions
            .get(detail.index(
                app.selected,
                state.sessions.iter().map(|item| &item.session_id),
            ))
            .map(|item| RegionId::Session(item.session_id.clone())),
        Some(super::DetailView::Request(detail)) => state
            .recent
            .get(detail.index(
                app.selected_recent_snapshot_index(state),
                state.recent.iter().map(|item| &item.request_id),
            ))
            .map(|item| RegionId::Request(item.request_id.clone())),
        None => None,
    };
    if let Some(id) = detail_id {
        let inner = area.inner(ratatui::layout::Margin::new(1, 1));
        if !inner.is_empty() {
            targets.selection.push(Target {
                region: Region { id, area: inner },
                border: area,
                mark: MarkLocation::TopBorder,
            });
        }
    }
}

pub(super) fn finish_frame(
    frame: &mut ratatui::Frame<'_>,
    app: &mut super::MonitorApp,
    targets: &mut super::MouseTargets,
) {
    let layer = app.mouse_layer();
    targets.layer = layer;
    app.active_resize.armed.retain(&layer, targets.size);
    let allowed = layer != MonitorLayer::Blocked;
    app.active_resize
        .selection
        .render(frame.buffer_mut(), &targets.selection, allowed);
    if !allowed {
        targets.selection.clear();
        targets.card_buttons.clear();
        targets.card_bodies.clear();
        targets.filter_chips.clear();
        targets.one_line_band = None;
    } else if targets.one_line_band.is_some()
        && app
            .active_resize
            .selection
            .selection
            .region()
            .is_some_and(|region| region.id == RegionId::OneLineBand)
    {
        targets.card_buttons.clear();
    }
    targets.buffer = Some(frame.buffer_mut().clone());
}

pub(super) fn handle_event(
    input: crossterm::event::Event,
    app: &mut super::MonitorApp,
    state: &super::MonitorSnapshot,
    targets: &super::MouseTargets,
    pointer: &mut super::pointer::Pointer,
    terminal: &mut ratatui::Terminal<ratatui::backend::CrosstermBackend<std::io::Stdout>>,
) -> Result<Option<super::MonitorExit>, anyhow::Error> {
    use crossterm::event::{Event, KeyEventKind};
    app.handle_terminal_change(&input);
    match input {
        Event::Key(key) if key.kind == KeyEventKind::Press => {
            if let Some(exit) =
                app.handle_key_query(key, state, targets.size, crossterm::terminal::size)?
            {
                return Ok(Some(exit));
            }
        }
        Event::Mouse(mouse) => {
            let exit = app.handle_mouse_query(mouse, state, targets, crossterm::terminal::size);
            app.refresh_pointer(pointer, terminal.backend_mut(), targets);
            if let Some(exit) = exit {
                return Ok(Some(exit));
            }
            if app
                .active_resize
                .selection
                .send_pending(terminal.backend_mut())
            {
                let _ = terminal.clear();
            }
        }
        _ => {}
    }
    Ok(None)
}

pub(super) fn handoff(
    app: &mut super::MonitorApp,
    terminal: &mut ratatui::Terminal<ratatui::backend::CrosstermBackend<std::io::Stdout>>,
) -> std::io::Result<()> {
    if app.accounts.handoff_pending() {
        app.active_resize.selection.clear();
        app.active_resize.armed.cancel();
    }
    app.accounts.run_handoff(terminal)
}

impl Drop for super::TerminalGuard {
    fn drop(&mut self) {
        if self.suspended {
            return;
        }
        super::pointer::restore(&mut self.pointer, &mut std::io::stdout(), |writer| {
            if self.mouse_capture_attempted {
                let _ = crossterm::execute!(writer, crossterm::event::DisableFocusChange);
                let _ = crossterm::execute!(writer, crossterm::event::DisableMouseCapture);
            }
            let _ = crossterm::execute!(writer, crossterm::terminal::LeaveAlternateScreen);
            let _ = crossterm::terminal::disable_raw_mode();
        });
    }
}
