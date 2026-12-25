use super::super::Accounts;
use super::super::controls::result_line;
use super::actions::ChatKind;
use crate::account_store::clean;
use crate::claude_accounts::profile_state::{
    NEAR_LIMIT_PERCENT, ProfileState, Tone, WindowView, suggestion_key,
};
use crate::codex_accounts::view::{Row, State, override_sentence};
use crate::text::terminal_text;
use crate::tui::profile_table::{Columns, Row as TableRow, RowLabel};
use crate::tui::usage_limits::display::UsageDisplay;
use crate::tui::usage_limits::pace::{FIVE_HOUR_SECONDS, SEVEN_DAY_SECONDS};
use crate::tui::usage_limits::relative_span;
use crossterm::event::KeyCode;
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::Line;
use ratatui::widgets::{Block, BorderType, Borders, Paragraph};
use std::time::{SystemTime, UNIX_EPOCH};

struct Window {
    seconds: u64,
    percent: u64,
    reset_at: u64,
}

#[derive(Default)]
struct Usage {
    windows: Vec<Window>,
    label: Option<RowLabel>,
    seen: Option<String>,
}

impl Usage {
    fn view(&self, seconds: u64, now: u64) -> Option<WindowView> {
        let window = self.windows.iter().find(|w| w.seconds == seconds)?;
        let reset_in = (window.reset_at > now).then(|| window.reset_at - now);
        Some(WindowView {
            percent: window.percent,
            reset: reset_in.map(relative_span),
            reset_in,
        })
    }

    fn status(&self, now: u64) -> (String, Tone) {
        let limited = self
            .windows
            .iter()
            .filter(|w| w.percent >= 100 && w.reset_at > now)
            .map(|w| w.reset_at - now)
            .max();
        match self.windows.iter().map(|w| w.percent).max() {
            None => ("unknown".into(), Tone::Dim),
            _ if limited.is_some() => (
                limited.map_or_else(
                    || "limited".into(),
                    |left| format!("limited {}", relative_span(left)),
                ),
                Tone::Bad,
            ),
            Some(used) if used >= NEAR_LIMIT_PERCENT => ("near limit".into(), Tone::Warn),
            Some(_) => ("available".into(), Tone::Good),
        }
    }

    fn others(&self, display: UsageDisplay) -> Vec<String> {
        self.windows
            .iter()
            .filter(|w| ![FIVE_HOUR_SECONDS, SEVEN_DAY_SECONDS].contains(&w.seconds))
            .map(|w| {
                format!(
                    "{}m {}% {}",
                    w.seconds / 60,
                    display.shown(w.percent),
                    display.word()
                )
            })
            .collect()
    }
}

pub(super) fn account(row: &Row) -> String {
    row.email()
        .map(|email| terminal_text(&clean(email)))
        .filter(|email| !email.is_empty())
        .unwrap_or_else(|| "unknown".into())
}

fn profile(row: &Row, usage: &Usage, now: u64) -> ProfileState {
    let (status, status_tone) = match row.state {
        State::Unsafe | State::NotSignedIn | State::Expired => {
            (row.state.label().to_owned(), Tone::Bad)
        }
        State::Busy | State::RefreshesOnUse => (row.state.label().to_owned(), Tone::Dim),
        State::SignedIn => usage.status(now),
    };
    ProfileState {
        email: Some(account(row)),
        status,
        status_tone,
        five_hour: usage.view(FIVE_HOUR_SECONDS, now),
        seven_day: usage.view(SEVEN_DAY_SECONDS, now),
        seen: usage.seen.clone(),
        same_as: row.same_as.clone(),
        ..Default::default()
    }
}

fn suggestion(
    rows: &[Row],
    usages: &[Usage],
    states: &[ProfileState],
    rejected: &[bool],
) -> Option<usize> {
    if rows.len() < 2 {
        return None;
    }
    let candidates = rows
        .iter()
        .zip(usages)
        .zip(states)
        .enumerate()
        .filter(|(index, ((row, _), _))| {
            let covered = row.same_as.is_some()
                && rows[..*index]
                    .iter()
                    .zip(rejected)
                    .any(|(earlier, rejected)| !rejected && earlier.identity() == row.identity());
            !covered && row.state == State::SignedIn
        })
        .filter_map(|(index, ((_, usage), state))| {
            let fullest = usage.windows.iter().map(|window| window.percent).max()?;
            suggestion_key(&state.status, fullest, index)
        });
    candidates.min().map(|(_, _, index)| index)
}

impl Accounts {
    pub(super) fn chat_usage_detail(&self, index: usize, now: SystemTime) -> Option<String> {
        let row = self.chat.as_ref()?.view.rows.get(index)?;
        let usage = self.chat_usage(index, now);
        if usage.windows.is_empty() {
            return match usage.label {
                Some(label) => Some(label.text),
                None if row.state != State::SignedIn => Some(row.state.label().into()),
                None => usage.seen.is_none().then(|| "not checked".into()),
            };
        }
        let named = [("5h", FIVE_HOUR_SECONDS), ("week", SEVEN_DAY_SECONDS)]
            .into_iter()
            .filter_map(|(label, seconds)| {
                let window = usage.windows.iter().find(|w| w.seconds == seconds)?;
                let shown = self.display.shown(window.percent);
                Some(format!("{label} {shown}% {}", self.display.word()))
            });
        let parts: Vec<String> = named.chain(usage.others(self.display)).collect();
        Some(parts.join(" · "))
    }

    fn chat_usage(&self, index: usize, now: SystemTime) -> Usage {
        let not_asked = || Usage {
            seen: Some("-".into()),
            ..Default::default()
        };
        let Some(chat) = &self.chat else {
            return not_asked();
        };
        let row = &chat.view.rows[index];
        let state = row.state;
        let in_use = chat.view.login == Some(index);
        let asked = if in_use {
            state.usable()
        } else {
            state == State::SignedIn
        };
        if !chat.configured || !asked || self.login_rejected(row) {
            return not_asked();
        }
        let unread = if state == State::SignedIn {
            Usage::default()
        } else {
            not_asked()
        };
        #[cfg(unix)]
        {
            use super::super::live_usage::Row as Live;
            let label = |text: String, warning| Usage {
                label: Some(RowLabel { text, warning }),
                ..Default::default()
            };
            let Some(live) = &self.live else {
                return unread;
            };
            match live.chat_value(&row.binding, now) {
                Live::Fresh(value, ..) => {
                    let age = now
                        .duration_since(value.observed_at)
                        .unwrap_or_default()
                        .as_secs();
                    let at = now.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
                    let windows = [value.primary, value.secondary]
                        .into_iter()
                        .flatten()
                        .filter_map(|window| {
                            let used = window.used_percent?;
                            Some(Window {
                                seconds: window.window_seconds,
                                percent: if window.reset_at <= at {
                                    0
                                } else {
                                    used.floor() as u64
                                },
                                reset_at: window.reset_at,
                            })
                        })
                        .collect();
                    Usage {
                        windows,
                        label: None,
                        seen: Some(seen(age)),
                    }
                }
                Live::Refreshing => label("refreshing".into(), false),
                Live::Stale { age } => label(
                    format!("stale {}", crate::tui::cells::format_duration(age)),
                    true,
                ),
                Live::Failed(error) => match error.reason() {
                    Some(reason) => label(format!("unknown · {reason}"), false),
                    None => not_asked(),
                },
                Live::Unknown => unread,
            }
        }
        #[cfg(not(unix))]
        {
            let _ = now;
            unread
        }
    }

    pub(in crate::tui::accounts) fn render_chat(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        now: SystemTime,
    ) {
        let focused = self.chat_focused();
        let seconds = now.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
        let Some(chat) = &self.chat else { return };
        let usages: Vec<Usage> = (0..chat.view.rows.len())
            .map(|index| self.chat_usage(index, now))
            .collect();
        let rejected: Vec<bool> = chat
            .view
            .rows
            .iter()
            .map(|row| self.login_rejected(row))
            .collect();
        let mut states: Vec<ProfileState> = chat
            .view
            .rows
            .iter()
            .zip(&usages)
            .zip(&rejected)
            .map(|((row, usage), rejected)| {
                let mut state = profile(row, usage, seconds);
                if *rejected && row.state.usable() {
                    state.status = "login rejected".into();
                    state.status_tone = Tone::Bad;
                }
                state
            })
            .collect();
        let suggested = suggestion(&chat.view.rows, &usages, &states, &rejected)
            .filter(|_| chat.view.overridden.is_none());
        if let Some(index) = suggested {
            states[index].suggested = true;
        }
        let names: Vec<String> = chat
            .view
            .rows
            .iter()
            .map(|row| terminal_text(&row.name))
            .collect();
        let target = if focused {
            chat.focused_index()
        } else {
            let selected = chat.view.selected.as_deref();
            chat.view
                .rows
                .iter()
                .position(|row| Some(row.name.as_str()) == selected)
                .unwrap_or(0)
        };
        let rows: Vec<TableRow<'_>> = chat
            .view
            .rows
            .iter()
            .enumerate()
            .map(|(index, row)| TableRow {
                name: &names[index],
                saved: chat.is_selected(row),
                focused: focused && index == target,
                state: states.get(index),
                label: usages[index].label.as_ref(),
            })
            .collect();
        let selected = chat
            .view
            .selected
            .as_deref()
            .map_or_else(|| "none".into(), terminal_text);
        let top = if chat.view.overridden.is_some() && chat.view.selected.is_some() {
            format!(" ● Selected: {selected}, ignored ")
        } else if chat.view.overridden.is_some() || chat.view.selected.is_none() {
            format!(" ● Selected: {selected} ")
        } else {
            format!(" ● Selected: {selected}  ★ Suggested ")
        };
        let block = Block::default()
            .title(" ChatGPT accounts ")
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .style(Style::default().fg(crate::tui::SEPARATOR))
            .title_top(
                Line::from(top)
                    .style(Style::default().fg(crate::tui::DIM_WHITE))
                    .right_aligned(),
            );
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let height = usize::from(inner.height);
        let line = |y: u16| Rect::new(inner.x, y, inner.width, 1);
        let spare = usize::from(!focused);
        let buttons = height >= if focused { 2 } else { rows.len() + 3 };
        let message = height >= rows.len() + 2 - spare && height >= 2;
        let header = height >= rows.len() + 3 - spare;
        let columns = Columns::chat(&rows, usize::from(inner.width));
        let mut body = inner;
        if header {
            frame.render_widget(Paragraph::new(columns.header(self.display)), line(inner.y));
            body.y += 1;
        }
        body.height = inner
            .height
            .saturating_sub(u16::from(header) + u16::from(buttons) + u16::from(message));
        let count = usize::from(body.height);
        let first = target.saturating_add(1).saturating_sub(count.max(1));
        let lines: Vec<Line<'_>> = rows
            .iter()
            .skip(first)
            .take(count)
            .map(|row| columns.line(row, self.display))
            .collect();
        frame.render_widget(Paragraph::new(lines), body);
        let note = self.chat_note(target, &usages, suggested == Some(target));
        let message_area = if message {
            line(inner.bottom() - 1)
        } else {
            Rect::default()
        };
        if message {
            frame.render_widget(Paragraph::new(note), message_area);
        }
        if buttons && focused {
            self.render_chat_buttons(frame, line(inner.bottom() - 1 - u16::from(message)));
        }
        if let Some(chat) = &mut self.chat {
            chat.area = area;
            chat.rows = body;
            chat.message = message_area;
            chat.first = first;
        }
    }

    fn chat_note(&self, target: usize, usages: &[Usage], suggested: bool) -> Line<'static> {
        let Some(chat) = &self.chat else {
            return Line::default();
        };
        if let Some((tone, text)) = &chat.result
            && (*tone != Tone::Good || chat.view.failure.is_none())
        {
            return result_line(*tone, text);
        }
        if let Some(failure) = &chat.view.failure {
            return Line::from(format!(" {}", terminal_text(failure)))
                .style(Style::default().fg(crate::tui::RED));
        }
        if let Some(variable) = chat.view.overridden {
            return Line::from(format!(" ! {}", override_sentence(variable)))
                .style(Style::default().fg(crate::tui::YELLOW));
        }
        let Some(row) = chat.view.rows.get(target) else {
            return Line::default();
        };
        let mut parts = vec![terminal_text(&row.name), account(row)];
        if row.state == State::Unsafe
            && let Some(failure) = &row.failure
        {
            parts.push(terminal_text(failure));
        }
        if let Some(usage) = usages.get(target) {
            parts.extend(usage.others(self.display));
        }
        if let Some(other) = &row.same_as {
            parts.push(format!("same account as {}", terminal_text(other)));
        }
        if suggested {
            parts.push("★ suggested: most room".into());
        }
        parts.extend(self.next_step(row, chat.view.login == Some(target)));
        Line::from(format!(" {}", parts.join(" · ")))
            .style(Style::default().fg(crate::tui::DIM_WHITE))
    }

    fn next_step(&self, row: &Row, in_use: bool) -> Option<String> {
        let step = match row.state {
            State::Busy | State::Unsafe => return None,
            State::RefreshesOnUse | State::SignedIn if self.login_rejected(row) => {
                "press l to sign in again"
            }
            State::RefreshesOnUse if !in_use => {
                return Some("select it to refresh the login and see its limits".into());
            }
            State::RefreshesOnUse | State::SignedIn => return None,
            State::NotSignedIn => "press l to sign in",
            State::Expired => "press l to sign in again",
        };
        let step = if row.name == "default" {
            "run codex login in a terminal"
        } else {
            step
        };
        Some(step.into())
    }

    fn render_chat_buttons(&mut self, frame: &mut Frame<'_>, area: Rect) {
        let Some(chat) = &self.chat else { return };
        let row = chat.view.rows.get(chat.focused_index());
        let allowed = |kind| row.is_some_and(|row| self.chat_refusal(kind, row).is_none());
        let other = row.is_some_and(|row| !chat.is_selected(row));
        let key = KeyCode::Char;
        let buttons = [
            (
                "Enter",
                " Use",
                KeyCode::Enter,
                other && allowed(ChatKind::Use),
            ),
            ("L", " Sign in", key('l'), allowed(ChatKind::Login)),
            ("D", " Remove", key('d'), allowed(ChatKind::Remove)),
            ("A", " Add", key('a'), true),
            ("R", " Refresh", key('r'), true),
        ];
        self.controls.draw_buttons(frame, area, &buttons);
    }
}

fn seen(age: u64) -> String {
    if age < 60 {
        return "now".into();
    }
    let text = relative_span(age);
    let first = text.split_inclusive(['m', 'h', 'd']).next().unwrap_or("");
    format!("{first} ago")
}
