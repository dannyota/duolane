use super::Accounts;

impl Accounts {
    pub(in crate::tui) fn suppress_copy_notice(&self) -> bool {
        !self.status.is_empty()
            || self.controls.has_message()
            || self.chat.as_ref().is_some_and(|chat| chat.has_result())
    }

    pub(in crate::tui) fn selection_regions(
        &self,
    ) -> Vec<(
        crate::tui::monitor_selection::RegionId,
        ratatui::layout::Rect,
        ratatui::layout::Rect,
    )> {
        use crate::tui::monitor_selection::RegionId;
        use ratatui::layout::Margin;
        let roster = self
            .names
            .iter()
            .map(|name| (name.clone(), self.identities.get(name).cloned()))
            .collect();
        let chat = self.chat.as_ref().map(|chat| {
            let rows = chat
                .view
                .rows
                .iter()
                .map(|row| (row.name.clone(), row.binding.clone()))
                .collect();
            [
                (RegionId::ChatRows(rows), chat.rows, chat.area),
                (RegionId::ChatMessage, chat.message, chat.area),
            ]
        });
        [
            (
                RegionId::Profiles(roster),
                if self.local {
                    self.rows
                } else {
                    Default::default()
                },
                self.selection_border,
            ),
            (
                RegionId::Claude,
                self.selection_claude,
                self.selection_border,
            ),
            (
                RegionId::Message,
                self.selection_message,
                self.selection_border,
            ),
            (
                RegionId::Chat,
                self.subscription.inner(Margin::new(1, 1)),
                self.subscription,
            ),
        ]
        .into_iter()
        .chain(chat.into_iter().flatten())
        .filter(|(_, area, _)| !area.is_empty())
        .collect()
    }

    pub(in crate::tui) fn selection_action(
        &self,
        at: ratatui::layout::Position,
    ) -> Option<crate::tui::monitor_selection::Action> {
        use crate::tui::monitor_selection::Action;
        if self.confirming() || self.controls.button_at(at).is_some() {
            return None;
        }
        if let Some(action) = self.chat_action(at) {
            return Some(action);
        }
        if self
            .subscription
            .inner(ratatui::layout::Margin::new(1, 1))
            .contains(at)
        {
            Some(Action::Chat)
        } else if self.rows.contains(at) && self.local {
            let index = self.first + usize::from(at.y - self.rows.y) / self.row_height;
            let name = self.names.get(index)?;
            Some(Action::Profile(
                name.clone(),
                self.identities.get(name)?.clone(),
            ))
        } else {
            None
        }
    }

    pub(in crate::tui) fn click(&mut self, x: u16, y: u16) -> Option<crossterm::event::KeyCode> {
        let at = ratatui::layout::Position::new(x, y);
        if self.confirming() {
            return None;
        }
        if let Some(key) = self.controls.button_at(at) {
            return Some(key);
        }
        if self.chat.is_some() {
            self.chat_click(at);
        } else if self.subscription.contains(at) {
            self.focus = self.names.len();
            #[cfg(unix)]
            if let Some(live) = &mut self.live {
                live.refresh_chat(std::time::SystemTime::now());
            }
        } else if self.rows.contains(at) {
            let index = self.first + usize::from(y - self.rows.y) / self.row_height;
            if index < self.names.len() {
                self.focus = index;
            }
        }
        None
    }

    pub(in crate::tui) fn confirm(&mut self) {
        if self.controls.active() {
            return self.confirm_action();
        }
        if self.pending.is_none() && self.chat_focused() {
            return self.open_chat_confirmation(super::chat::actions::ChatKind::Use);
        }
        let identity = self.pending.as_ref().and_then(|(_, _, id)| id.clone());
        self.confirm_with(|name, expected| {
            #[cfg(unix)]
            {
                crate::claude_accounts::save_selection_identity(
                    name,
                    Some(expected),
                    identity.as_deref(),
                    false,
                )
                .map(|_| ())
                .map_err(|_| ())
            }
            #[cfg(not(unix))]
            {
                let _ = (name, expected, identity);
                Err(())
            }
        });
    }

    pub(super) fn confirm_with(&mut self, save: impl FnOnce(&str, &str) -> Result<(), ()>) {
        if self.pending.is_some() && !self.confirmation_visible {
            return;
        }
        if let Some((name, expected, identity)) = self.pending.take() {
            self.display_notice = None;
            self.controls.clear_message();
            self.keep_status = false;
            self.confirmation_visible = false;
            if let Some(in_place) = self.session_switch.in_place.take() {
                self.send_in_place(&name, in_place);
            } else if let Some(label) = self.busy_label() {
                self.say(
                    crate::claude_accounts::profile_state::Tone::Warn,
                    format!("Busy: {label}"),
                );
            } else if save(&name, &expected).is_ok() {
                let previous = std::mem::replace(&mut self.selected, name);
                self.status = "Saved for next launch".into();
                self.plain_selection_status = true;
                self.on_selection_saved(&previous);
            } else if let Some(text) = self.replaced_since_asked(&name, identity) {
                self.say_stale(super::picker::Provider::Claude, &text);
            } else {
                self.status = super::SELECTION_REFUSED.into();
                self.plain_selection_status = false;
            }
        } else if let Some(label) = self.busy_label() {
            self.say(
                crate::claude_accounts::profile_state::Tone::Warn,
                format!("Busy: {label}"),
            );
        } else if self.local
            && !self.overridden
            && let Some(name) = self
                .names
                .get(self.focus)
                .filter(|name| **name != self.selected)
        {
            self.confirmation_visible = false;
            let identity = self.identities.get(name).cloned();
            self.pending = Some((name.clone(), self.selected.clone(), identity));
        }
    }
}
