use super::*;

impl MonitorApp {
    pub(super) fn can_switch_session(&self, state: &MonitorSnapshot) -> bool {
        self.accounts.local
            && !self.usage_open
            && self.focus == FocusPane::Sessions
            && state.sessions.get(self.selected).is_some()
            && !self.show_help
            && !self.show_setup
            && self.detail.is_none()
            && !self.accounts.picker_open()
            && !self.accounts.confirming()
            && self.phase == MonitorPhase::Running
            && !self.accounts.action_busy()
    }

    pub(super) fn poll_accounts(&mut self) {
        if self.accounts.refresh_if_due() {
            if !self.usage_open
                && self.phase == MonitorPhase::Running
                && !self.show_help
                && !self.show_setup
                && !self.accounts.picker_open()
            {
                self.usage_open = true;
                self.detail = None;
                self.accounts.open_for_session_switch();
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
                    accounts::PickerAction::Manage => {
                        self.accounts.clear_overview_banner();
                        self.usage_open = true;
                        self.detail = None;
                        self.accounts.open();
                    }
                    accounts::PickerAction::Add => {
                        if !self.usage_open {
                            self.accounts.clear_overview_banner();
                            self.usage_open = true;
                            self.detail = None;
                            self.accounts.open();
                        }
                        self.accounts.action_key('a');
                    }
                    accounts::PickerAction::Login(name) => {
                        if !self.usage_open {
                            self.accounts.clear_overview_banner();
                            self.usage_open = true;
                            self.detail = None;
                            self.accounts.open();
                        }
                        self.accounts.login_named(&name);
                    }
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
                    && !self.accounts.confirming() =>
            {
                self.accounts.toggle_display();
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
                self.accounts.open_picker();
            }
            KeyCode::Char('r' | 'R') if self.usage_open && !self.show_help && !self.show_setup => {
                self.accounts.reload();
            }
            KeyCode::Char('r' | 'R')
                if !self.usage_open
                    && !self.show_help
                    && !self.show_setup
                    && !self.accounts.confirming() =>
            {
                self.accounts.reload_overview();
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
            _ if (self.usage_open || self.accounts.picker_open())
                && !matches!(key.code, KeyCode::Esc) => {}
            KeyCode::Char('s' | 'S') if self.can_switch_session(state) => {
                let session = state.sessions.get(self.selected);
                self.accounts.switch_session(
                    session.and_then(|session| session.session_id.as_deref()),
                    session.and_then(|session| session.project.as_deref()),
                );
            }
            KeyCode::Tab => self.focus = self.focus.next(),
            KeyCode::Down => self.move_down(state.sessions.len(), state.recent.len(), true),
            KeyCode::Char('j') => self.move_down(state.sessions.len(), state.recent.len(), false),
            KeyCode::Up => self.move_up(state.sessions.len(), state.recent.len(), true),
            KeyCode::Char('k') => self.move_up(state.sessions.len(), state.recent.len(), false),
            KeyCode::Right => self.focus = FocusPane::Recent,
            KeyCode::Left => self.focus = FocusPane::Sessions,
            KeyCode::Enter => {
                self.accounts.clear_overview_banner();
                self.detail = match self.focus {
                    FocusPane::Sessions if !state.sessions.is_empty() => {
                        Some(DetailView::Session(DetailSelection::Keyboard))
                    }
                    FocusPane::Recent if !state.recent.is_empty() => {
                        Some(DetailView::Request(DetailSelection::Keyboard))
                    }
                    _ => None,
                }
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
                } else {
                    self.detail = None;
                }
            }
            _ => {}
        };
        None
    }
}
