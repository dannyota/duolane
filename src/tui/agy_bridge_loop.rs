use super::*;

pub(in crate::tui) trait ScreenBridge {
    fn activity(&self) -> crate::agy::Activity;
    fn screen(&self, selected: Option<uuid::Uuid>) -> crate::agy::Screen;
    fn review(&self) -> bool;
    fn decide(&self, id: uuid::Uuid, allow: bool, generation: Option<u64>) -> bool;
    fn cancel_task(&self, id: uuid::Uuid) -> crate::agy::CancelOutcome;
}

impl ScreenBridge for crate::agy::Bridge {
    fn activity(&self) -> crate::agy::Activity {
        self.activity()
    }
    fn screen(&self, selected: Option<uuid::Uuid>) -> crate::agy::Screen {
        self.screen(selected)
    }
    fn review(&self) -> bool {
        self.review()
    }
    fn decide(&self, id: uuid::Uuid, allow: bool, generation: Option<u64>) -> bool {
        match generation {
            Some(generation) if allow => self.decide_permission_at(id, generation),
            _ => self.decide_permission(id, allow),
        }
    }
    fn cancel_task(&self, id: uuid::Uuid) -> crate::agy::CancelOutcome {
        self.cancel_task(id)
    }
}

pub(super) trait Events {
    fn try_recv(&mut self) -> std::io::Result<Option<(Event, std::time::Instant)>>;
    fn recv_timeout(
        &mut self,
        timeout: Duration,
    ) -> std::io::Result<Option<(Event, std::time::Instant)>>;
}
impl Events for input::EventSource {
    fn try_recv(&mut self) -> std::io::Result<Option<(Event, std::time::Instant)>> {
        self.try_recv()
    }
    fn recv_timeout(
        &mut self,
        timeout: Duration,
    ) -> std::io::Result<Option<(Event, std::time::Instant)>> {
        self.recv_timeout(timeout)
    }
}

pub(super) trait Clock {
    fn now(&self) -> std::time::Instant;
}
pub(super) struct RealClock;
impl Clock for RealClock {
    fn now(&self) -> std::time::Instant {
        std::time::Instant::now()
    }
}
pub(super) trait TerminalSize<B: ratatui::backend::Backend> {
    fn size(&mut self, terminal: &mut Terminal<B>) -> std::io::Result<(u16, u16)>;
    fn confirmation_size(&mut self, terminal: &mut Terminal<B>) -> std::io::Result<(u16, u16)> {
        self.size(terminal)
    }
}
pub(super) struct RealSize<F>(pub(super) F);
impl<B: ratatui::backend::Backend, F: std::os::fd::AsFd> TerminalSize<B> for RealSize<F> {
    fn size(&mut self, _: &mut Terminal<B>) -> std::io::Result<(u16, u16)> {
        crossterm::terminal::size()
    }
    fn confirmation_size(&mut self, _: &mut Terminal<B>) -> std::io::Result<(u16, u16)> {
        let size = rustix::termios::tcgetwinsize(&self.0).map_err(std::io::Error::from)?;
        Ok((size.ws_col, size.ws_row))
    }
}

#[allow(clippy::too_many_arguments)]
fn handle_mouse<B: ratatui::backend::Backend, H: ScreenBridge>(
    hub: &H,
    terminal: &mut Terminal<B>,
    size: &mut impl TerminalSize<B>,
    dashboard: &mut dashboard::Dashboard,
    confirming: &QuitPrompt,
    mouse_state: &mut mouse::MouseState,
    event: crossterm::event::MouseEvent,
    read_at: std::time::Instant,
) -> dashboard::Action {
    if matches!(
        event.kind,
        crossterm::event::MouseEventKind::Up(crossterm::event::MouseButton::Left)
    ) {
        mouse_state.end_drag();
        return dashboard::Action::None;
    }
    let latest = hub.screen(None);
    if hub.review() && latest.pending.is_some() {
        mouse_state.cancel();
        return dashboard::Action::None;
    }
    let Ok(current_size) = size.size(terminal) else {
        mouse_state.end_drag();
        return dashboard::Action::None;
    };
    let current_layer = mouse::active_layer(
        current_size,
        false,
        confirming.is_open() || dashboard.has_prompt(),
        dashboard.help,
        dashboard.details_id(),
    );
    if !mouse_state.can_act(current_layer, current_size, read_at) {
        if !current_layer.interactive() || mouse_state.targets.layer != current_layer {
            mouse_state.cancel();
        } else {
            mouse_state.end_drag();
        }
        return dashboard::Action::None;
    }
    let action = mouse_state.dispatch(event, dashboard, &latest);
    if !matches!(
        event.kind,
        crossterm::event::MouseEventKind::Drag(crossterm::event::MouseButton::Left)
    ) && !mouse_state.dragging()
    {
        let next_layer = mouse::active_layer(
            current_size,
            false,
            confirming.is_open() || dashboard.has_prompt(),
            dashboard.help,
            dashboard.details_id(),
        );
        if next_layer != current_layer || !dashboard.drawer_enabled(current_size) {
            mouse_state.cancel();
        }
    }
    action
}

pub(super) fn run_loop<B: ratatui::backend::Backend, H: ScreenBridge>(
    hub: &H,
    stop: &AtomicBool,
    terminal: &mut Terminal<B>,
    source: &mut impl Events,
    clock: &impl Clock,
    size: &mut impl TerminalSize<B>,
) -> Result<(), anyhow::Error>
where
    B::Error: Send + Sync + 'static,
{
    let mut confirming = QuitPrompt::default();
    let mut dashboard = dashboard::Dashboard::default();
    let mut shown = None;
    let mut dashboard_prompt_shown = None;
    let mut approval = ApprovalState::default();
    let mut mouse_state = mouse::MouseState::default();
    loop {
        if stop.load(Ordering::Acquire) {
            return Ok(());
        }
        let activity = hub.activity();
        if activity.running == 0 {
            confirming.clear();
        }
        let (width, height) = size.size(terminal)?;
        let summary = hub.screen(None);
        let screen = match dashboard.events_selection(width, height, &summary) {
            Some(id) => hub.screen(Some(id)),
            None => summary,
        };
        let pending = if hub.review() {
            screen.pending.clone()
        } else {
            None
        };
        reconcile_prompts(
            &mut dashboard,
            &mut confirming,
            &screen,
            pending.as_ref().map(|request| request.id),
        );
        approval.reconcile(
            pending.as_ref().map(|request| request.id),
            screen.pending_generation,
            (width, height),
        );
        let mut review = None;
        let mut drawn_size = (0, 0);
        let mut frame_targets = mouse::MouseTargets::default();
        terminal.draw(|frame| {
            let area = frame.area();
            drawn_size = (area.width, area.height);
            if approval.size != Some(drawn_size) {
                approval.reconcile(
                    pending.as_ref().map(|request| request.id),
                    screen.pending_generation,
                    drawn_size,
                );
            }
            let hint = if confirming.is_open() {
                quit_hint(activity.running, area.width)
            } else if pending.is_some() {
                "Ctrl+C: quit".to_owned()
            } else {
                "q / Ctrl+C: quit".to_owned()
            };
            let targets =
                dashboard::render_with_targets(frame, &screen, &mut dashboard, hub.review());
            if confirming.is_open() && area.height > 0 {
                frame.render_widget(
                    Paragraph::new(hint),
                    Rect::new(area.x, area.bottom().saturating_sub(1), area.width, 1),
                );
            }
            if let Some(pending) = &pending
                && area.width >= 60
                && area.height >= 16
            {
                let dialog = Rect::new(
                    area.x,
                    area.y + area.height.min(2),
                    area.width,
                    area.height.saturating_sub(3),
                );
                let now = clock.now();
                let session = screen
                    .tasks
                    .iter()
                    .find(|task| {
                        task.project == pending.workspace && task.session_id == pending.session_id
                    })
                    .and_then(|task| task.title.as_deref())
                    .map(agy::escape_details)
                    .unwrap_or_else(|| {
                        format!(
                            "(untitled · {})",
                            agy::escape_details(
                                &pending.session_id.chars().take(8).collect::<String>()
                            )
                        )
                    });
                let previous_code = approval
                    .code
                    .as_ref()
                    .map_or("AAAA", |code| code.as_str())
                    .to_owned();
                let typed = approval.typed.clone();
                let data = agy::Dialog {
                    id: pending.id,
                    workspace: &pending.workspace,
                    session: &session,
                    details: &pending.details,
                    remaining: pending.deadline.saturating_duration_since(now),
                    count: screen.pending_count,
                    generation: screen.pending_generation,
                    code: &previous_code,
                    typed: &typed,
                };
                review = agy::render_dialog(frame, dialog, data);
                if review.is_some() && approval.drawn.is_none() {
                    approval.prepare_code();
                    let data = agy::Dialog {
                        code: approval.code.as_ref().map_or("AAAA", |code| code.as_str()),
                        ..data
                    };
                    review = agy::render_dialog(frame, dialog, data);
                }
            }
            let drawn_layer = mouse::active_layer(
                drawn_size,
                pending.is_some(),
                confirming.is_open() || dashboard.has_prompt(),
                dashboard.help,
                dashboard.details_id(),
            );
            frame_targets = if drawn_layer == targets.layer && drawn_layer.interactive() {
                targets
            } else {
                mouse::MouseTargets::empty(drawn_layer, drawn_size)
            };
        })?;
        let flushed = clock.now();
        mouse_state.mark_frame(frame_targets, flushed);
        match dashboard.visible_prompt_size() {
            Some(size) if !dashboard_prompt_shown.is_some_and(|(previous, _)| previous == size) => {
                dashboard_prompt_shown = Some((size, flushed))
            }
            None => dashboard_prompt_shown = None,
            _ => {}
        }
        let quit_hint = quit_hint(activity.running, drawn_size.0);
        confirming.mark_drawn(
            drawn_size,
            flushed,
            drawn_size.1 > 0 && cells::display_width(&quit_hint) <= usize::from(drawn_size.0),
        );
        let first_code_frame = review.is_some() && approval.drawn.is_none();
        if review.is_some() {
            if first_code_frame {
                approval.drawn = Some(flushed);
            }
        } else if pending.is_some() {
            approval.reset();
        }
        let new_request = track_request(
            &mut shown,
            pending.as_ref().map(|request| request.id),
            flushed,
        );
        if first_code_frame || new_request {
            let mut rejected = false;
            let mut redraw = false;
            while !stop.load(Ordering::Acquire) {
                let Some((input, stamp)) = source.try_recv()? else {
                    break;
                };
                match input::disposition(&input, stamp, shown, pending.as_ref().map(|p| p.id), true)
                {
                    input::Disposition::Reject(id) => {
                        hub.decide(id, false, None);
                        rejected = true;
                        break;
                    }
                    input::Disposition::Ignore => {}
                    input::Disposition::Process => {
                        approval.event(&input);
                        if matches!(input, Event::Resize(_, _) | Event::Paste(_)) {
                            redraw = true;
                        }
                        if let Event::Key(key) = input
                            && key.kind != KeyEventKind::Release
                            && key.code == KeyCode::Char('c')
                            && key.modifiers.contains(KeyModifiers::CONTROL)
                        {
                            if hub.activity().running == 0 {
                                return Ok(());
                            }
                            confirming.open(pending.as_ref().map(|p| p.id));
                            confirming.bind_running(dashboard::running_ids(&hub.screen(None)));
                            redraw = true;
                        }
                    }
                }
            }
            if first_code_frame && approval.drawn.is_some() && !redraw {
                approval.drawn = Some(clock.now());
            }
            if rejected {
                continue;
            }
            if redraw {
                terminal.clear()?;
                continue;
            }
        }
        let deadline = flushed + Duration::from_millis(250);
        loop {
            if stop.load(Ordering::Acquire) {
                return Ok(());
            }
            let remaining = deadline.saturating_duration_since(clock.now());
            let Some((input, read_at)) = source.recv_timeout(remaining)? else {
                break;
            };
            if let Event::Mouse(event) = input
                && event.kind == crossterm::event::MouseEventKind::Moved
            {
                mouse_state.end_drag();
                if clock.now() < deadline {
                    continue;
                }
                break;
            }
            match input::disposition(
                &input,
                read_at,
                shown,
                pending.as_ref().map(|p| p.id),
                false,
            ) {
                input::Disposition::Ignore => {
                    if matches!(input, Event::Mouse(_)) {
                        mouse_state.end_drag();
                    }
                    break;
                }
                input::Disposition::Reject(id) => {
                    hub.decide(id, false, None);
                    break;
                }
                input::Disposition::Process => {}
            }
            approval.event(&input);
            if matches!(input, Event::Resize(_, _)) && pending.is_some() {
                terminal.clear()?;
                break;
            }
            if let Event::Mouse(event) = input {
                if handle_mouse(
                    hub,
                    terminal,
                    size,
                    &mut dashboard,
                    &confirming,
                    &mut mouse_state,
                    event,
                    read_at,
                ) == dashboard::Action::Quit
                {
                    return Ok(());
                }
                break;
            }
            if let Event::Key(key) = input
                && key.kind != KeyEventKind::Release
            {
                let latest_queue = hub.screen(None);
                if latest_queue.pending_generation != screen.pending_generation {
                    approval.reset();
                    dashboard.dismiss_prompt();
                    break;
                }
                let current = if hub.review() {
                    latest_queue.pending.as_ref().map(|request| request.id)
                } else {
                    None
                };
                if current != pending.as_ref().map(|request| request.id) {
                    confirming.reconcile(current);
                    dashboard.dismiss_prompt();
                    approval.reset();
                    break;
                }
                let ctrl_c =
                    key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL);
                if ctrl_c && size.size(terminal).ok().is_some_and(|(width, _)| width < 9) {
                    if confirming.is_open() {
                        let running = dashboard::running_ids(&latest_queue);
                        confirming.reconcile_running(&running);
                        if !confirming.is_open() {
                            confirming.open(current);
                            confirming.bind_running(running);
                            break;
                        }
                    }
                    if confirming.valid(current) || dashboard.confirm_tiny_stop(&latest_queue) {
                        return Ok(());
                    }
                }
                if pending.is_none() && !confirming.is_open() {
                    let latest = hub.screen(None);
                    if hub.review() && latest.pending.is_some() {
                        dashboard.dismiss_prompt();
                        break;
                    }
                    let prompt_size = size.size(terminal);
                    dashboard.validate_prompt_size(
                        prompt_size
                            .as_ref()
                            .ok()
                            .copied()
                            .ok_or_else(|| std::io::Error::other("size unavailable")),
                    );
                    if key.code == KeyCode::Char('y')
                        && key.modifiers == KeyModifiers::NONE
                        && dashboard.visible_prompt_size().is_some()
                        && !dashboard_prompt_shown.is_some_and(|(size, at)| {
                            Some(size) == prompt_size.as_ref().ok().copied() && read_at >= at
                        })
                    {
                        break;
                    }
                    match dashboard.key(key, &latest, false) {
                        dashboard::Action::Quit => return Ok(()),
                        dashboard::Action::Cancel(id) => {
                            if hub.cancel_task(id) != crate::agy::CancelOutcome::Requested {
                                dashboard.note_finished();
                            }
                        }
                        dashboard::Action::None => {}
                    }
                    break;
                }
                if confirming.is_open() {
                    let latest = hub.screen(None);
                    confirming.reconcile_running(&dashboard::running_ids(&latest));
                    if !confirming.is_open() {
                        break;
                    }
                }
                if confirming.is_open()
                    && key.code == KeyCode::Char('y')
                    && key.modifiers == KeyModifiers::NONE
                    && !confirming.can_confirm(size.size(terminal).ok(), read_at)
                {
                    break;
                }
                let action = key_action(
                    key,
                    pending.is_some(),
                    review.is_some(),
                    confirming.valid(current),
                    hub.activity().running,
                );
                match action {
                    KeyAction::Quit => return Ok(()),
                    KeyAction::ShowPrompt => {
                        confirming.open(current);
                        confirming.bind_running(dashboard::running_ids(&hub.screen(None)));
                    }
                    KeyAction::ClearPrompt => confirming.clear(),
                    KeyAction::Reject => {
                        if let Some(pending) = &pending {
                            hub.decide(pending.id, false, None);
                        }
                    }
                    KeyAction::Review => {
                        if pending.is_some() {
                            if key.code == KeyCode::Enter
                                && size.confirmation_size(terminal).ok() != approval.size
                            {
                                approval.reset();
                                break;
                            }
                            let approve = approval.key(key, read_at);
                            if approve {
                                agy::decide(hub, review.as_ref(), key, true);
                            }
                        }
                    }
                    KeyAction::None => {}
                }
            }
            break;
        }
    }
}

#[cfg(test)]
#[path = "agy_bridge_loop_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "agy_bridge_loop_size_tests.rs"]
mod size_tests;
