use super::super::Accounts;
use crate::account_store::clean;
use crate::claude_accounts::profile_state::{
    NEAR_LIMIT_PERCENT, ProfileState, Tone, WindowView, suggestion_key,
};
use crate::codex_accounts::view::{Row, State};
use crate::text::terminal_text;
use crate::tui::cells;
use crate::tui::profile_table::{Columns, Row as TableRow, RowLabel};
use crate::tui::usage_limits::display::UsageDisplay;
use crate::tui::usage_limits::pace::{FIVE_HOUR_SECONDS, SEVEN_DAY_SECONDS};
use crate::tui::usage_limits::relative_span;
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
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

fn account(row: &Row) -> String {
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
        if chat.view.overridden.is_none()
            && let Some(index) = suggestion(&chat.view.rows, &usages, &states, &rejected)
        {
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
        } else if chat.view.overridden.is_some() {
            chat.view.login.unwrap_or(0)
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
                saved: match chat.view.overridden {
                    Some(_) => chat.view.login == Some(index),
                    None => chat.view.selected.as_ref() == Some(&row.name),
                },
                ignored: chat.view.overridden.is_some()
                    && chat.view.selected.as_ref() == Some(&row.name),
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
        let ignored = if chat.view.overridden.is_some() && chat.view.selected.is_some() {
            ", ignored"
        } else {
            ""
        };
        let legend = if states.iter().any(|state| state.suggested) {
            "  ★ Suggested"
        } else {
            ""
        };
        let mark = if ignored.is_empty() { "●" } else { "○" };
        let top = format!(" {mark} Selected: {selected}{ignored}{legend} ");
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
        let note = self.chat_note(
            target,
            &usages,
            Shown {
                columns,
                suggested: states.get(target).is_some_and(|state| state.suggested),
                width: usize::from(inner.width),
                now: seconds,
            },
        );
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

    fn chat_note(&self, target: usize, usages: &[Usage], shown: Shown) -> Line<'static> {
        let Some(chat) = &self.chat else {
            return Line::default();
        };
        if let Some(failure) = &chat.view.failure {
            let line = Line::from(format!(" {}", terminal_text(failure)))
                .style(Style::default().fg(crate::tui::RED));
            return if line.width() > shown.width {
                cut(line, shown.width)
            } else {
                line
            };
        }
        let Some(row) = chat.view.rows.get(target) else {
            return Line::default();
        };
        let who = vec![terminal_text(&row.name), account(row)];
        if let Some(variable) = chat.view.overridden {
            return fitted(who, vec![override_warning(variable)], shown.width);
        }
        let mut parts = Vec::new();
        if row.state == State::Unsafe
            && let Some(failure) = &row.failure
        {
            parts.push(terminal_text(failure));
        }
        if let Some(usage) = usages.get(target) {
            parts.extend(usage.others(self.display));
            parts.extend(hidden_times(usage, shown));
        }
        if let Some(other) = &row.same_as {
            parts.push(format!("same account as {}", terminal_text(other)));
        }
        let mut rest: Vec<Span<'static>> = parts.into_iter().map(Span::raw).collect();
        if shown.suggested {
            rest.push(suggestion_note());
        }
        fitted(who, rest, shown.width)
    }

    fn render_chat_buttons(&mut self, frame: &mut Frame<'_>, area: Rect) {
        let label = "[R Refresh]";
        let x = area.x.saturating_add(1);
        let width = label.len() as u16;
        if x.saturating_add(width) > area.right() {
            return;
        }
        let edge = Style::default().fg(crate::tui::WHITE);
        let hot = Style::default()
            .fg(crate::tui::TEAL)
            .add_modifier(Modifier::BOLD);
        let spans = vec![
            Span::raw(" "),
            Span::styled("[", edge),
            Span::styled("R", hot),
            Span::styled(" Refresh]", edge),
        ];
        self.controls.add_button(
            Rect::new(x, area.y, width, 1),
            crossterm::event::KeyCode::Char('r'),
        );
        frame.render_widget(Paragraph::new(Line::from(spans)), area);
    }
}

#[derive(Clone, Copy)]
struct Shown {
    columns: Columns,
    suggested: bool,
    width: usize,
    now: u64,
}

fn hidden_times(usage: &Usage, shown: Shown) -> Vec<String> {
    let resets: Vec<String> = [("5H", FIVE_HOUR_SECONDS), ("WEEK", SEVEN_DAY_SECONDS)]
        .into_iter()
        .filter(|_| shown.columns.drops_resets())
        .filter_map(|(name, seconds)| {
            let reset = usage.view(seconds, shown.now)?.reset?;
            Some((name, reset))
        })
        .enumerate()
        .map(|(index, (name, reset))| {
            let words = if index == 0 { " resets in" } else { "" };
            format!("{name}{words} {reset}")
        })
        .collect();
    let mut parts = Vec::new();
    if !resets.is_empty() {
        parts.push(resets.join(", "));
    }
    let seen = usage.seen.as_deref().filter(|seen| *seen != "-");
    if let Some(seen) = seen.filter(|_| shown.columns.drops_seen()) {
        parts.push(format!("seen {seen}"));
    }
    parts
}

fn suggestion_note() -> Span<'static> {
    Span::styled(
        "★ suggested: most room",
        Style::default().fg(crate::tui::TEAL),
    )
}

fn override_warning(variable: &str) -> Span<'static> {
    Span::styled(
        format!("! unset {variable} and restart duolane serve"),
        Style::default().fg(crate::tui::YELLOW),
    )
}

fn fitted(mut who: Vec<String>, mut rest: Vec<Span<'static>>, width: usize) -> Line<'static> {
    loop {
        let mut spans = vec![Span::raw(" ")];
        let parts = who
            .iter()
            .cloned()
            .map(Span::raw)
            .chain(rest.iter().cloned());
        for (index, part) in parts.enumerate() {
            if index > 0 {
                spans.push(Span::raw(" · "));
            }
            spans.push(part);
        }
        let line = Line::from(spans).style(Style::default().fg(crate::tui::DIM_WHITE));
        if line.width() <= width {
            return line;
        }
        if !rest.is_empty() && !who.is_empty() {
            who.remove(0);
        } else if let Some(age) = rest
            .iter()
            .position(|part| part.content.starts_with("seen "))
        {
            rest.remove(age);
        } else {
            return cut(line, width);
        }
    }
}

fn cut(mut line: Line<'static>, width: usize) -> Line<'static> {
    let mut room = width;
    let mut spans = Vec::new();
    for span in line.spans.drain(..) {
        let needed = cells::display_width(&span.content);
        if needed < room {
            room -= needed;
            spans.push(span);
        } else {
            let text = cells::ellipsize(&format!("{}…", span.content), room);
            spans.push(Span::styled(text, span.style));
            break;
        }
    }
    line.spans = spans;
    line
}

fn seen(age: u64) -> String {
    if age < 60 {
        return "now".into();
    }
    let text = relative_span(age);
    let first = text.split_inclusive(['m', 'h', 'd']).next().unwrap_or("");
    format!("{first} ago")
}
