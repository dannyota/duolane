use super::*;

impl MonitorApp {
    pub(super) fn filtered_recent_indices(&self, state: &MonitorSnapshot) -> Vec<usize> {
        request_filter::filtered_indices(&state.recent, self.request_filter)
    }

    pub(super) fn filtered_recent_count(&self, state: &MonitorSnapshot) -> usize {
        self.filtered_recent_indices(state).len()
    }

    pub(super) fn selected_recent_raw_index(&self, state: &MonitorSnapshot) -> Option<usize> {
        let filtered = self.filtered_recent_indices(state);
        filtered
            .get(self.recent_selected.min(filtered.len().saturating_sub(1)))
            .copied()
    }

    pub(super) fn selected_recent_snapshot_index(&self, state: &MonitorSnapshot) -> usize {
        self.selected_recent_raw_index(state)
            .unwrap_or(state.recent.len())
    }

    pub(super) fn selected_recent_request<'a>(
        &self,
        state: &'a MonitorSnapshot,
    ) -> Option<&'a crate::monitor::snapshot::CompletedSnapshot> {
        self.selected_recent_raw_index(state)
            .and_then(|idx| state.recent.get(idx))
    }

    pub(super) fn set_request_filter(
        &mut self,
        filter: request_filter::RequestFilter,
        state: &MonitorSnapshot,
    ) {
        self.active_resize.selection.clear();
        if filter == self.request_filter {
            return;
        }
        let current_idx = self.selected_recent_raw_index(state);
        self.request_filter = filter;
        let next_filtered = self.filtered_recent_indices(state);
        self.recent_selected = current_idx
            .and_then(|raw_idx| next_filtered.iter().position(|&idx| idx == raw_idx))
            .unwrap_or(0);
    }

    pub(super) fn cycle_request_filter(&mut self, state: &MonitorSnapshot) {
        self.set_request_filter(self.request_filter.next(), state);
    }

    pub(super) fn move_down(&mut self, sessions: usize, recent: usize, switch_panes: bool) {
        match self.focus {
            FocusPane::Sessions => {
                if switch_panes && self.selected >= sessions.saturating_sub(1) && recent > 0 {
                    self.focus = FocusPane::Recent;
                    self.recent_selected = 0;
                } else {
                    self.selected = self
                        .selected
                        .saturating_add(1)
                        .min(sessions.saturating_sub(1));
                }
            }
            FocusPane::Recent => {
                self.recent_selected = self
                    .recent_selected
                    .saturating_add(1)
                    .min(recent.saturating_sub(1));
            }
        }
    }

    pub(super) fn move_up(&mut self, sessions: usize, recent: usize, switch_panes: bool) {
        match self.focus {
            FocusPane::Sessions => self.selected = self.selected.saturating_sub(1),
            FocusPane::Recent => {
                if switch_panes && self.recent_selected == 0 && sessions > 0 {
                    self.focus = FocusPane::Sessions;
                    self.selected = sessions.saturating_sub(1);
                } else {
                    self.recent_selected = self
                        .recent_selected
                        .saturating_sub(1)
                        .min(recent.saturating_sub(1));
                }
            }
        }
    }

    pub(super) fn can_switch_session(&self, state: &MonitorSnapshot) -> bool {
        self.accounts.local
            && !self.usage_open
            && self.focus == FocusPane::Sessions
            && state.sessions.get(self.selected).is_some()
            && !self.show_help
            && !self.show_setup
            && self.detail.is_none()
            && !self.accounts.picker_open()
            && !self.accounts.reminder_open()
            && !self.accounts.confirming()
            && self.phase == MonitorPhase::Running
            && !self.accounts.action_busy()
    }

    pub(super) fn help_keys(&self) -> overlay::Help {
        let keys = if !self.usage_open || !self.accounts.local {
            overlay::HelpKeys::All
        } else if self.accounts.chat_focused() {
            overlay::HelpKeys::ChatGptTable
        } else {
            overlay::HelpKeys::ClaudeTable
        };
        overlay::Help {
            keys,
            switch: self.accounts.switch_help(),
        }
    }

    fn usage_from_switcher(&mut self) {
        if !self.usage_open {
            self.accounts.clear_overview_banner();
            self.usage_open = true;
            self.detail = None;
            self.accounts.open();
        }
    }

    fn open_switcher(&mut self) {
        let confirmed = self.accounts.confirming_chat_use();
        if confirmed {
            self.accounts.cancel();
        }
        if confirmed || self.usage_open && self.accounts.chat_focused() {
            self.accounts.open_picker_in(accounts::Provider::ChatGpt);
        } else if self.usage_open {
            self.accounts.open_picker_in(accounts::Provider::Claude);
        } else {
            self.accounts.open_picker();
        }
    }

    pub(super) fn poll_accounts(&mut self) {
        if let Some(origin) = self.accounts.refresh_if_due() {
            let blocked = self.phase != MonitorPhase::Running
                || self.show_help
                || self.show_setup
                || self.accounts.picker_open()
                || self.accounts.reminder_open();
            if blocked {
                self.accounts.cancel();
            } else if !self.usage_open && origin == accounts::SwitchOrigin::Overview {
                self.usage_open = true;
                self.detail = None;
                self.accounts.open_for_session_switch();
            } else if self.usage_open && origin == accounts::SwitchOrigin::Usage {
            } else {
                self.accounts.cancel();
            }
        }
    }

    pub(super) fn handle_key_query(
        &mut self,
        key: crossterm::event::KeyEvent,
        state: &MonitorSnapshot,
        frame_size: (u16, u16),
        size: impl FnOnce() -> std::io::Result<(u16, u16)>,
    ) -> std::io::Result<Option<MonitorExit>> {
        if key.code == KeyCode::Enter
            && self.usage_open
            && self.phase == MonitorPhase::Running
            && !self.show_help
            && !self.show_setup
            && self.accounts.confirmation_visible()
        {
            self.active_resize.selection.clear();
            self.active_resize.armed.cancel();
            return Ok(match size() {
                Ok(size) => self.handle_key_sized(key, state, size, frame_size),
                Err(_) => None,
            });
        }
        Ok(self.handle_key(key, state))
    }

    pub(super) fn handle_key_sized(
        &mut self,
        key: crossterm::event::KeyEvent,
        state: &MonitorSnapshot,
        size: (u16, u16),
        frame_size: (u16, u16),
    ) -> Option<MonitorExit> {
        if key.code == KeyCode::Enter
            && self.usage_open
            && self.accounts.confirming()
            && size != frame_size
        {
            return None;
        }
        self.handle_key(key, state)
    }

    pub(super) fn handle_key(
        &mut self,
        key: crossterm::event::KeyEvent,
        state: &MonitorSnapshot,
    ) -> Option<MonitorExit> {
        let had_selection = self.active_resize.selection.selection.region().is_some();
        self.active_resize.selection.clear();
        self.active_resize.armed.cancel();
        if had_selection && key.code == KeyCode::Esc && key.modifiers == KeyModifiers::NONE {
            return None;
        }
        self.accounts.expire_overview_message();
        match key.code {
            KeyCode::Char('q') if self.is_attached() => return Some(MonitorExit::Detached),
            KeyCode::Char('c')
                if self.is_attached() && key.modifiers.contains(KeyModifiers::CONTROL) =>
            {
                return Some(MonitorExit::Detached);
            }
            KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                if self.handle_ctrl_c() {
                    return Some(MonitorExit::ForceQuit);
                }
            }
            _ if self.phase == MonitorPhase::ShuttingDown => {}
            KeyCode::Char('y') if self.phase == MonitorPhase::ConfirmingShutdown => {
                self.begin_shutdown()
            }
            KeyCode::Char('n') | KeyCode::Esc | KeyCode::Char('q')
                if self.phase == MonitorPhase::ConfirmingShutdown =>
            {
                self.cancel_shutdown_confirmation()
            }
            _ if self.phase == MonitorPhase::ConfirmingShutdown => {}
            _ if self.accounts.picker_open() && !self.show_help && !self.show_setup => {
                match self.accounts.picker_key(key.code) {
                    accounts::PickerAction::None => {}
                    accounts::PickerAction::Manage(provider, name) => {
                        self.usage_from_switcher();
                        self.accounts.focus_row(provider, &name);
                    }
                    accounts::PickerAction::Add(provider) => {
                        self.usage_from_switcher();
                        self.accounts.focus_section(provider);
                        self.accounts.action_key('a');
                    }
                    accounts::PickerAction::Login(provider, name, drawn) => {
                        self.usage_from_switcher();
                        self.accounts.login_row(provider, &name, drawn);
                    }
                    accounts::PickerAction::Use(provider, name) => {
                        let outcome = self.accounts.use_row(provider, &name, self.usage_open);
                        if !self.usage_open {
                            self.accounts.show_outcome(outcome);
                        }
                    }
                }
            }
            _ if self.accounts.reminder_open() && !self.show_help && !self.show_setup => {
                match key.code {
                    KeyCode::Char('?') => self.show_help = true,
                    KeyCode::Char('b') => self.show_setup = true,
                    KeyCode::Down | KeyCode::Char('j') => self.accounts.reminder_down(state),
                    KeyCode::Up | KeyCode::Char('k') => self.accounts.reminder_up(state),
                    KeyCode::Char('s' | 'S') => {
                        self.accounts
                            .reminder_switch_focused(state, self.usage_open);
                    }
                    KeyCode::Char('d' | 'D') => self.accounts.dismiss_session_reminder(),
                    KeyCode::Esc | KeyCode::Char('q') => {
                        self.accounts.close_session_reminder_overlay();
                    }
                    _ => {}
                }
            }
            _ if self.usage_open
                && !self.show_help
                && !self.show_setup
                && self.accounts.typing() =>
            {
                self.accounts.type_key(key.code)
            }
            KeyCode::Char('%')
                if !self.show_help
                    && !self.show_setup
                    && !self.accounts.picker_open()
                    && !self.accounts.reminder_open()
                    && !self.accounts.confirming() =>
            {
                self.accounts.toggle_display();
            }
            KeyCode::Char('o' | 'O')
                if self.accounts.has_session_reminder()
                    && !self.show_help
                    && !self.show_setup
                    && !self.accounts.picker_open()
                    && !self.accounts.confirming()
                    && !self.accounts.action_busy() =>
            {
                self.accounts.open_session_reminder();
            }
            KeyCode::Char('q') => self.request_shutdown_confirmation(),
            KeyCode::Char('?') => self.show_help = !self.show_help,
            KeyCode::Char('b') => self.show_setup = !self.show_setup,
            KeyCode::Char('u')
                if !self.usage_open
                    && !self.show_help
                    && !self.show_setup
                    && !self.accounts.confirming() =>
            {
                self.open_usage();
            }
            KeyCode::Char('n' | 'N')
                if self.usage_open
                    && self.accounts.switching_in_place()
                    && !self.show_help
                    && !self.show_setup =>
            {
                self.accounts.next_in_place();
            }
            KeyCode::Char('n' | 'N')
                if self.accounts.local && !self.show_help && !self.show_setup =>
            {
                self.open_switcher();
            }
            KeyCode::Char('r' | 'R') if self.usage_open && !self.show_help && !self.show_setup => {
                self.accounts.refresh_by_key();
            }
            KeyCode::Char('r' | 'R')
                if !self.usage_open
                    && !self.show_help
                    && !self.show_setup
                    && !self.accounts.confirming() =>
            {
                self.accounts.refresh_by_key();
            }
            KeyCode::Char('f' | 'F')
                if !self.usage_open
                    && !self.show_help
                    && !self.show_setup
                    && !self.accounts.confirming() =>
            {
                self.cycle_request_filter(state);
            }
            KeyCode::Char('l' | 'L')
                if !self.usage_open
                    && !self.show_help
                    && !self.show_setup
                    && !self.accounts.confirming() =>
            {
                self.drawer_open = !self.drawer_open;
            }
            KeyCode::Esc
                if self.usage_open
                    && self.accounts.confirming()
                    && !self.show_help
                    && !self.show_setup =>
            {
                self.accounts.cancel()
            }
            KeyCode::Enter if self.usage_open && !self.show_help && !self.show_setup => {
                self.accounts.confirm()
            }
            KeyCode::Char(action @ ('a' | 'l' | 'd' | 's' | 'A' | 'L' | 'D' | 'S'))
                if self.usage_open && !self.show_help && !self.show_setup =>
            {
                self.accounts.action_key(action.to_ascii_lowercase())
            }
            KeyCode::Down
                if self.usage_open
                    && !self.accounts.confirming()
                    && !self.show_help
                    && !self.show_setup =>
            {
                self.accounts.down()
            }
            KeyCode::Up
                if self.usage_open
                    && !self.accounts.confirming()
                    && !self.show_help
                    && !self.show_setup =>
            {
                self.accounts.up()
            }
            _ if (self.usage_open
                || self.accounts.picker_open()
                || self.accounts.reminder_open())
                && !matches!(key.code, KeyCode::Esc) => {}
            KeyCode::Char('s' | 'S') if self.can_switch_session(state) => {
                let session = state.sessions.get(self.selected);
                self.accounts.switch_session(
                    session.and_then(|session| session.session_id.as_deref()),
                    session.and_then(|session| session.project.as_deref()),
                );
            }
            KeyCode::Tab => self.focus = self.focus.next(),
            KeyCode::Down => self.move_down(
                state.sessions.len(),
                self.filtered_recent_count(state),
                true,
            ),
            KeyCode::Char('j') => self.move_down(
                state.sessions.len(),
                self.filtered_recent_count(state),
                false,
            ),
            KeyCode::Up => self.move_up(
                state.sessions.len(),
                self.filtered_recent_count(state),
                true,
            ),
            KeyCode::Char('k') => self.move_up(
                state.sessions.len(),
                self.filtered_recent_count(state),
                false,
            ),
            KeyCode::Right => self.focus = FocusPane::Recent,
            KeyCode::Left => self.focus = FocusPane::Sessions,
            KeyCode::Enter => {
                self.accounts.clear_overview_banner();
                self.detail = match self.focus {
                    FocusPane::Sessions => state.sessions.get(self.selected).map(|session| {
                        DetailView::Session(DetailSelection::Pinned(session.session_id.clone()))
                    }),
                    FocusPane::Recent => self.selected_recent_request(state).map(|request| {
                        DetailView::Request(DetailSelection::Pinned(request.request_id.clone()))
                    }),
                };
            }
            KeyCode::Esc => {
                if self.show_help {
                    self.show_help = false;
                } else if self.show_setup {
                    self.show_setup = false;
                } else if self.usage_open {
                    self.accounts.clear_overview_banner();
                    self.usage_open = false;
                    self.accounts.close();
                    self.accounts.cancel();
                } else if self.detail.is_some() {
                    self.detail = None;
                } else {
                    self.accounts.dismiss_drawn_footer_notice();
                }
            }
            _ => {}
        };
        None
    }
}
