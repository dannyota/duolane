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
        use ratatui::{
            layout::{Constraint, Direction, Layout},
            style::Style,
            text::Line,
            widgets::{Block, Borders, Paragraph},
        };
        let horizontal = area.width >= if self.local { 180 } else { 90 };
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
        let panes = Layout::default()
            .direction(if horizontal {
                Direction::Horizontal
            } else {
                Direction::Vertical
            })
            .constraints(match (horizontal, self.local) {
                (false, _) => [Constraint::Length(claude_height), Constraint::Min(0)],
                (true, true) => [Constraint::Min(0), Constraint::Length(52)],
                (true, false) => [Constraint::Percentage(50), Constraint::Percentage(50)],
            })
            .split(area);
        let seconds = now
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let roster = self.details.roster(&self.names, &self.identities);
        #[cfg(unix)]
        let usage = self.usage_limits(now);
        #[cfg(unix)]
        let states = if self.local {
            roster.verified_states(&usage, seconds)
        } else {
            roster.states(&self.limits, seconds)
        };
        #[cfg(not(unix))]
        let states = roster.states(&self.limits, seconds);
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
            block = block.title_top(
                Line::from(format!(
                    " ● Saved: {}  ★ Suggested ",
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
        let inner = block.inner(panes[0]);
        self.selection_border = panes[0];
        self.selection_claude = if self.local {
            Default::default()
        } else {
            inner
        };
        self.selection_message = Default::default();
        frame.render_widget(block, panes[0]);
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
            let rows: Vec<crate::tui::profile_table::Row<'_>> = self
                .names
                .iter()
                .enumerate()
                .map(|(index, name)| crate::tui::profile_table::Row {
                    name,
                    saved: *name == self.selected,
                    focused: index == self.focus,
                    state: states.get(index),
                    label: labels.get(name),
                })
                .collect();
            let columns = crate::tui::profile_table::Columns::fit(&rows, usize::from(inner.width));
            let height = usize::from(inner.height);
            let line = |y: u16| ratatui::layout::Rect::new(inner.x, y, inner.width, 1);
            let (buttons, message, header) = (
                height >= 2,
                height >= rows.len() + 2,
                height >= rows.len() + 3,
            );
            if header {
                frame.render_widget(Paragraph::new(columns.header(self.display)), line(inner.y));
                self.rows.y += 1;
            }
            self.rows.height = inner
                .height
                .saturating_sub(u16::from(header) + u16::from(buttons) + u16::from(message));
            let count = usize::from(self.rows.height);
            self.first = self
                .focus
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
                rows.get(self.focus),
                usize::from(inner.width),
                now,
                &zone,
                Some(raw_snapshot),
            );
            if message {
                self.keep_status = false;
                self.selection_message = line(inner.bottom() - 1);
                frame.render_widget(Paragraph::new(note), line(inner.bottom() - 1));
            }
            if buttons {
                self.render_buttons(frame, line(inner.bottom() - 1 - u16::from(message)));
            }
        }
        self.confirmation_visible = false;
        self.render_provider_panes(frame, panes[1], snapshot, now, zone);
    }
}
