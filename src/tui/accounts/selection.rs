use super::Accounts;

impl Accounts {
    pub(in crate::tui) fn suppress_copy_notice(&self) -> bool {
        !self.status.is_empty() || self.controls.has_message()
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
            (
                RegionId::Agy,
                self.agy_pane.inner(Margin::new(1, 1)),
                self.agy_pane,
            ),
        ]
        .into_iter()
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
        if self
            .subscription
            .inner(ratatui::layout::Margin::new(1, 1))
            .contains(at)
        {
            Some(Action::Chat)
        } else if self.agy_visible()
            && self
                .agy_pane
                .inner(ratatui::layout::Margin::new(1, 1))
                .contains(at)
        {
            Some(Action::Agy)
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
        if self.subscription.contains(at) {
            self.focus = self.names.len();
            #[cfg(unix)]
            if let Some(live) = &mut self.live {
                live.refresh_chat(std::time::SystemTime::now());
            }
        } else if self.agy_visible() && self.agy_pane.contains(at) {
            self.focus = self.names.len() + 1;
            #[cfg(unix)]
            if let Some(live) = &mut self.live {
                live.refresh_agy(std::time::SystemTime::now());
            }
        } else if self.rows.contains(at) {
            let index = self.first + usize::from(y - self.rows.y) / self.row_height;
            if index < self.names.len() {
                self.focus = index;
            }
        }
        None
    }
}
