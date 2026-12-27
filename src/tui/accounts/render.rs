use super::Accounts;

impl Accounts {
    #[cfg(test)]
    pub(in crate::tui) fn render(
        &mut self,
        frame: &mut ratatui::Frame<'_>,
        area: ratatui::layout::Rect,
        snapshot: &crate::monitor::snapshot::MonitorSnapshot,
    ) {
        self.render_at(
            frame,
            area,
            snapshot,
            std::time::SystemTime::now(),
            jiff::tz::TimeZone::system(),
        );
    }

    #[cfg(test)]
    pub(in crate::tui) fn render_at(
        &mut self,
        frame: &mut ratatui::Frame<'_>,
        area: ratatui::layout::Rect,
        snapshot: &crate::monitor::snapshot::MonitorSnapshot,
        now: std::time::SystemTime,
        zone: jiff::tz::TimeZone,
    ) {
        self.render_at_with_raw(frame, area, snapshot, snapshot, now, zone);
    }

    pub(in crate::tui) fn render_at_with_raw(
        &mut self,
        frame: &mut ratatui::Frame<'_>,
        area: ratatui::layout::Rect,
        snapshot: &crate::monitor::snapshot::MonitorSnapshot,
        raw_snapshot: &crate::monitor::snapshot::MonitorSnapshot,
        now: std::time::SystemTime,
        zone: jiff::tz::TimeZone,
    ) {
        use ratatui::layout::{Constraint, Direction, Layout};
        let horizontal = !self.local && area.width >= 90;
        let claude_height = if self.local {
            let wanted = u16::try_from(self.names.len().saturating_add(5)).unwrap_or(u16::MAX);
            let reserved = 5;
            wanted.min(area.height.saturating_sub(
                if area.height >= wanted.saturating_add(reserved) {
                    reserved
                } else {
                    3
                },
            ))
        } else {
            let wanted = if self.display_notice.is_some() { 4 } else { 3 };
            wanted.min(area.height.saturating_sub(5))
        };
        let chat_focused = self.chat_focused();
        let stacked = self.chat.as_ref().map(|chat| {
            super::chat::stack(
                area.height,
                u16::try_from(self.names.len().saturating_add(5)).unwrap_or(u16::MAX),
                chat.height(),
                chat_focused,
            )
        });
        let panes = Layout::default()
            .direction(if horizontal {
                Direction::Horizontal
            } else {
                Direction::Vertical
            })
            .constraints(match stacked {
                Some((claude, chat)) => [Constraint::Length(claude), Constraint::Length(chat)],
                None if horizontal => [Constraint::Percentage(50), Constraint::Percentage(50)],
                None => [Constraint::Length(claude_height), Constraint::Min(0)],
            })
            .split(area);
        self.controls.clear_buttons();
        self.rows = Default::default();
        self.selection_border = Default::default();
        self.selection_message = Default::default();
        self.selection_claude = Default::default();
        if panes[0].height > 0 {
            self.render_profiles(frame, panes[0], raw_snapshot, now, zone.clone());
        }
        self.confirmation_visible = false;
        if self.chat.is_some() {
            self.subscription = Default::default();
            self.render_chat(frame, panes[1], now);
            return;
        }
        self.render_provider_panes(frame, panes[1], snapshot, now, zone);
    }

    fn render_profiles(
        &mut self,
        frame: &mut ratatui::Frame<'_>,
        area: ratatui::layout::Rect,
        raw_snapshot: &crate::monitor::snapshot::MonitorSnapshot,
        now: std::time::SystemTime,
        zone: jiff::tz::TimeZone,
    ) {
        use ratatui::{
            style::Style,
            text::Line,
            widgets::{Block, Borders, Paragraph},
        };
        let seconds = now
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let roster = self.details.roster(&self.names, &self.identities);
        #[cfg(unix)]
        let usage = self.usage_limits(now);
        let recorded = || {
            let mut states = roster.states(&self.limits, seconds);
            crate::claude_accounts::profile_state::mark_suggestion(
                &self.names,
                &mut states,
                &self.selected,
            );
            states
        };
        #[cfg(unix)]
        let states = if self.local {
            self.current_states_at(now)
        } else {
            recorded()
        };
        #[cfg(not(unix))]
        let states = recorded();
        #[cfg(unix)]
        let totals = if self.local {
            roster.verified_totals(&usage, seconds)
        } else {
            roster.totals(&self.limits, seconds)
        };
        #[cfg(not(unix))]
        let totals = roster.totals(&self.limits, seconds);
        let labels = self.usage_labels(now);
        let mut block = Block::default()
            .title(" Claude profiles ")
            .borders(Borders::ALL)
            .border_type(ratatui::widgets::BorderType::Rounded)
            .style(Style::default().fg(crate::tui::SEPARATOR));
        if self.local {
            let legend = if states.iter().any(|state| state.suggested) {
                "  ★ Suggested"
            } else {
                ""
            };
            block = block.title_top(
                Line::from(format!(
                    " ● Saved: {}{legend} ",
                    if self.selected.is_empty() {
                        "Unknown"
                    } else {
                        &self.selected
                    }
                ))
                .style(Style::default().fg(crate::tui::DIM_WHITE))
                .right_aligned(),
            );
        }
        if !self.names.is_empty() {
            block = block.title_bottom(
                Line::from(format!(" {} ", self.format_total(totals)))
                    .style(Style::default().fg(crate::tui::DIM_WHITE)),
            );
        }
        let inner = block.inner(area);
        self.selection_border = area;
        self.selection_claude = if self.local {
            Default::default()
        } else {
            inner
        };
        self.selection_message = Default::default();
        frame.render_widget(block, area);
        self.rows = inner;
        self.row_height = 1;
        if !self.local {
            let mut lines = vec![Line::from("Claude profiles: Unknown")];
            if let Some(notice) = &self.display_notice {
                lines.push(
                    Line::from(format!(" ! {notice}"))
                        .style(Style::default().fg(crate::tui::YELLOW)),
                );
            }
            frame.render_widget(
                Paragraph::new(lines).wrap(ratatui::widgets::Wrap { trim: false }),
                inner,
            );
        } else {
            let chat_focused = self.chat_focused();
            let target = if chat_focused {
                self.selected_index()
            } else {
                self.focus
            };
            let rows: Vec<crate::tui::profile_table::Row<'_>> = self
                .names
                .iter()
                .enumerate()
                .map(|(index, name)| crate::tui::profile_table::Row {
                    name,
                    saved: *name == self.selected,
                    ignored: false,
                    focused: !chat_focused && index == self.focus,
                    state: states.get(index),
                    label: labels.get(name),
                })
                .collect();
            let columns = crate::tui::profile_table::Columns::fit(&rows, usize::from(inner.width));
            let height = usize::from(inner.height);
            let line = |y: u16| ratatui::layout::Rect::new(inner.x, y, inner.width, 1);
            let spare = usize::from(chat_focused);
            let (buttons, message, header) = (
                height >= if chat_focused { rows.len() + 3 } else { 2 },
                height >= (rows.len() + 2 - spare).max(2),
                height >= rows.len() + 3 - spare,
            );
            if header {
                frame.render_widget(Paragraph::new(columns.header(self.display)), line(inner.y));
                self.rows.y += 1;
            }
            self.rows.height = inner
                .height
                .saturating_sub(u16::from(header) + u16::from(buttons) + u16::from(message));
            let count = usize::from(self.rows.height);
            self.first = target
                .min(rows.len().saturating_sub(1))
                .saturating_add(1)
                .saturating_sub(count.max(1));
            let lines: Vec<Line<'_>> = rows
                .iter()
                .skip(self.first)
                .take(count)
                .map(|row| columns.line(row, self.display))
                .collect();
            frame.render_widget(Paragraph::new(lines), self.rows);
            let note = self.note_line_at(
                rows.get(target),
                usize::from(inner.width),
                now,
                &zone,
                Some(raw_snapshot),
            );
            if message {
                self.keep_status = false;
                self.selection_message = line(inner.bottom() - 1);
                let note = crate::tui::cells::cut(note, usize::from(inner.width));
                frame.render_widget(Paragraph::new(note), line(inner.bottom() - 1));
            }
            if buttons && !chat_focused {
                self.render_buttons(frame, line(inner.bottom() - 1 - u16::from(message)));
            }
        }
    }
}
