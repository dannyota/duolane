use super::Accounts;
use crate::claude_accounts::profile_state::{NO_LIMITS_STATUS, ProfileState, Tone, WindowView};
use crate::tui::{
    BG, DIM, DIM_WHITE, PURPLE, RED, SELECTED_BG, TEAL, WHITE, YELLOW, cells,
    usage_limits::display::UsageDisplay,
};
use crossterm::event::KeyCode;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Paragraph};

const BAR: usize = 6;
const WINDOW: usize = BAR + 5;
const NAME_MAX: usize = 16;
const ACCOUNT_MAX: usize = 28;
const FOOTER: [(&str, &str, KeyCode); 5] = [
    ("Enter", " use  ", KeyCode::Enter),
    ("L", " sign in  ", KeyCode::Char('l')),
    ("A", " add  ", KeyCode::Char('a')),
    ("M", " manage  ", KeyCode::Char('m')),
    ("Esc", " close", KeyCode::Esc),
];
const ALONE_FOOTER: [(&str, &str, KeyCode); 2] = [
    ("A", " add  ", KeyCode::Char('a')),
    ("Esc", " close", KeyCode::Esc),
];
const ALONE_TEXT: &str = " Only one profile. Press A to add another.";

const MIN_HEIGHT: u16 = 6;

#[derive(Default)]
pub(in crate::tui) struct Picker {
    focus: String,
    first: usize,
    pub(super) rows: Vec<(Rect, String)>,
    pub(super) buttons: Vec<(Rect, KeyCode)>,
}

pub(in crate::tui) enum PickerAction {
    None,
    Manage,
    Add,
    Login(String),
}

fn signed_out(state: Option<&ProfileState>) -> bool {
    state.is_some_and(|state| {
        state.email.is_none()
            && state
                .login
                .as_ref()
                .is_some_and(|(_, tone)| *tone == Tone::Bad)
    })
}

fn expired(state: Option<&ProfileState>) -> bool {
    state.is_some_and(|state| {
        state.email.is_some()
            && state
                .login
                .as_ref()
                .is_some_and(|(_, tone)| *tone == Tone::Bad)
    })
}

pub(in crate::tui) fn used_color(percent: u64) -> Color {
    match percent {
        80.. => RED,
        50.. => YELLOW,
        _ => PURPLE,
    }
}

pub(in crate::tui) fn bar(
    percent: u64,
    cells: usize,
    display: UsageDisplay,
    with_word: bool,
) -> Vec<Span<'static>> {
    let shown = display.shown(percent) as usize;
    let filled = (shown * cells + 50) / 100;
    let suffix = if with_word && display.is_left() {
        " left"
    } else {
        ""
    };
    vec![
        Span::styled("█".repeat(filled), Style::default().fg(used_color(percent))),
        Span::styled("░".repeat(cells - filled), Style::default().fg(DIM)),
        Span::raw(format!(" {:>3}%{suffix}", shown)),
    ]
}

fn name_color(saved: bool, state: Option<&ProfileState>) -> Color {
    match state.map(|state| state.status_tone) {
        _ if saved => TEAL,
        Some(Tone::Bad) => RED,
        Some(Tone::Warn) => YELLOW,
        _ => WHITE,
    }
}

fn pad(text: &str, width: usize) -> String {
    let text = cells::ellipsize(text, width);
    let fill = width.saturating_sub(cells::display_width(&text));
    format!("{text}{}", " ".repeat(fill))
}

fn window(view: Option<&WindowView>, empty: &str, display: UsageDisplay) -> Vec<Span<'static>> {
    match view {
        Some(view) => bar(view.percent, BAR, display, false),
        None => vec![Span::styled(pad(empty, WINDOW), Style::default().fg(DIM))],
    }
}

impl Accounts {
    pub(super) fn current_states(&self) -> Vec<ProfileState> {
        self.current_states_at(self.clock_now())
    }

    pub(super) fn current_states_at(&self, time: std::time::SystemTime) -> Vec<ProfileState> {
        let now = time
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let roster = self.details.roster(&self.names, &self.identities);
        #[cfg(unix)]
        return roster.verified_states(&self.usage_limits(time), now);
        #[cfg(not(unix))]
        return roster.states(&self.usage_limits(time), now);
    }

    #[cfg(test)]
    pub(super) fn picker_focus_name(&self) -> Option<&str> {
        let focus = &self.picker.as_ref()?.focus;
        (!focus.is_empty()).then_some(focus.as_str())
    }

    #[cfg(test)]
    pub(super) fn picker_text(&mut self, width: u16) -> String {
        crate::tui::tests::buffer_text(&crate::tui::tests::draw(width, 24, |frame| {
            self.render_picker(frame, frame.area())
        }))
    }

    pub(in crate::tui) fn picker_open(&self) -> bool {
        self.picker.is_some()
    }

    fn report_missing_profile(&mut self, name: &str) {
        self.display_notice = None;
        self.controls.clear_message();
        self.status = format!("{} no longer exists", crate::text::terminal_text(name));
        self.plain_selection_status = false;
        self.keep_status = true;
    }

    pub(super) fn reconcile_picker(&mut self) {
        let Some(focus) = self.picker.as_ref().map(|picker| picker.focus.clone()) else {
            return;
        };
        if self.overridden {
            self.picker = None;
            return;
        }
        if !focus.is_empty() && !self.names.contains(&focus) {
            self.picker = None;
            self.report_missing_profile(&focus);
        }
    }

    pub(in crate::tui) fn login_named(&mut self, name: &str) {
        if let Some(index) = self.names.iter().position(|candidate| candidate == name) {
            self.focus = index;
            self.action_key('l');
        } else {
            self.report_missing_profile(name);
        }
    }

    pub(in crate::tui) fn open_picker(&mut self) {
        if !self.local || self.controls.active() || self.action_busy() || self.overridden {
            return;
        }
        let ok = self.load_roster(false, super::quick::StatusPolicy::PreserveUnread);
        if !ok || self.overridden {
            return;
        }
        let states = self.current_states();
        let focus = super::quick::target(&self.names, &states, &self.selected, None)
            .or_else(|| self.names.iter().position(|name| *name == self.selected))
            .and_then(|index| self.names.get(index))
            .or_else(|| self.names.first())
            .cloned()
            .unwrap_or_default();
        self.picker = Some(Picker {
            focus,
            ..Default::default()
        });
    }

    fn order(&self, states: &[ProfileState]) -> Vec<usize> {
        let (usable, out): (Vec<usize>, Vec<usize>) =
            (0..self.names.len()).partition(|index| !signed_out(states.get(*index)));
        usable.into_iter().chain(out).collect()
    }

    pub(in crate::tui) fn picker_key(&mut self, code: KeyCode) -> PickerAction {
        let Some(focus) = self.picker.as_ref().map(|picker| picker.focus.clone()) else {
            return PickerAction::None;
        };
        if self.names.len() <= 1 {
            return match code {
                KeyCode::Esc | KeyCode::Char('q') => {
                    self.picker = None;
                    PickerAction::None
                }
                KeyCode::Char('a' | 'A') => {
                    self.picker = None;
                    PickerAction::Add
                }
                _ => PickerAction::None,
            };
        }
        if !focus.is_empty() && !self.names.contains(&focus) {
            self.picker = None;
            self.report_missing_profile(&focus);
            return PickerAction::None;
        }
        let states = self.current_states();
        let order = self.order(&states);
        let at = order
            .iter()
            .position(|index| self.names[*index] == focus)
            .unwrap_or(0);
        let step = |by: isize| {
            let index = order[(at as isize + by).rem_euclid(order.len().max(1) as isize) as usize];
            self.names[index].clone()
        };
        match code {
            KeyCode::Down | KeyCode::Char('j') if !order.is_empty() => self.set_focus(step(1)),
            KeyCode::Up | KeyCode::Char('k') if !order.is_empty() => self.set_focus(step(-1)),
            KeyCode::Char('n' | 'N') => {
                if let Some(next) = super::quick::target(
                    &self.names,
                    &states,
                    &self.selected,
                    (!focus.is_empty()).then_some(focus.as_str()),
                ) {
                    self.set_focus(self.names[next].clone());
                }
            }
            KeyCode::Enter => self.use_focused(&focus),
            KeyCode::Esc | KeyCode::Char('q') => self.picker = None,
            KeyCode::Char('m' | 'M') => {
                self.picker = None;
                return PickerAction::Manage;
            }
            KeyCode::Char('a' | 'A') => {
                self.picker = None;
                return PickerAction::Add;
            }
            KeyCode::Char('l' | 'L') => {
                self.picker = None;
                return PickerAction::Login(focus);
            }
            _ => {}
        }
        PickerAction::None
    }

    fn set_focus(&mut self, name: String) {
        if let Some(picker) = &mut self.picker {
            picker.focus = name;
        }
    }

    fn use_focused(&mut self, name: &str) {
        self.use_focused_with(name, |name, expected| {
            #[cfg(unix)]
            {
                crate::claude_accounts::save_selection(name, Some(expected)).map_err(|_| ())
            }
            #[cfg(not(unix))]
            {
                let _ = (name, expected);
                Err(())
            }
        });
    }

    pub(super) fn use_focused_with(
        &mut self,
        name: &str,
        save: impl FnOnce(&str, &str) -> Result<(), ()>,
    ) {
        self.picker = None;
        if !self.names.iter().any(|candidate| candidate == name) {
            self.report_missing_profile(name);
            return;
        }
        self.display_notice = None;
        self.controls.clear_message();
        self.keep_status = true;
        if save(name, &self.selected).is_ok() {
            self.status = format!("{name} saved for the next launch");
            self.plain_selection_status = true;
            let previous = std::mem::replace(&mut self.selected, name.to_owned());
            self.on_selection_saved(&previous);
        } else {
            self.status = super::SELECTION_REFUSED.into();
            self.plain_selection_status = false;
        }
    }

    pub(in crate::tui) fn picker_click(&mut self, x: u16, y: u16) -> Option<KeyCode> {
        let at = Position::new(x, y);
        let clicked = self.picker.as_ref().and_then(|picker| {
            picker
                .rows
                .iter()
                .find(|(rect, _)| rect.contains(at))
                .map(|(_, name)| name.clone())
        });
        if let Some(name) = clicked {
            if !self.names.contains(&name) {
                self.picker = None;
                self.report_missing_profile(&name);
                return None;
            }
            if let Some(picker) = &mut self.picker {
                picker.focus = name;
            }
            return Some(KeyCode::Enter);
        }
        self.picker
            .as_ref()?
            .buttons
            .iter()
            .find(|(rect, _)| rect.contains(at))
            .map(|(_, key)| *key)
    }

    pub(in crate::tui) fn render_picker(&mut self, frame: &mut ratatui::Frame<'_>, area: Rect) {
        self.render_picker_at(frame, area, std::time::SystemTime::now());
    }

    pub(super) fn render_picker_at(
        &mut self,
        frame: &mut ratatui::Frame<'_>,
        area: Rect,
        now: std::time::SystemTime,
    ) {
        let Some(focus) = self.picker.as_ref().map(|picker| picker.focus.clone()) else {
            return;
        };
        let alone = self.names.len() <= 1;
        let footer: &[(&str, &str, KeyCode)] = if alone { &ALONE_FOOTER } else { &FOOTER };
        let footer_width = footer
            .iter()
            .map(|(key, label, _)| key.len() + label.len())
            .sum::<usize>();
        let min_width = (footer_width.max(ALONE_TEXT.len()) + 3) as u16;
        if area.width < min_width || area.height < MIN_HEIGHT {
            self.picker = None;
            return;
        }
        if !alone && !focus.is_empty() && !self.names.contains(&focus) {
            self.picker = None;
            self.report_missing_profile(&focus);
            return;
        }
        let states = self.current_states_at(now);
        let labels = self.usage_labels(now);
        let order = self.order(&states);
        let name_width = self
            .names
            .iter()
            .map(|name| cells::display_width(name))
            .chain([7])
            .max()
            .unwrap_or(7)
            .min(NAME_MAX);
        let account_width = states
            .iter()
            .filter_map(|state| state.email.as_deref())
            .map(cells::display_width)
            .chain([7])
            .max()
            .unwrap_or(7)
            .min(ACCOUNT_MAX);
        let room = usize::from(area.width.saturating_sub(4));
        let min_slot = WINDOW + 2 + WINDOW;
        let account = 4 + name_width + 2 + min_slot + 2 + account_width <= room;
        let max_slot = if account {
            room - (4 + name_width + 2 + 2 + account_width)
        } else {
            min_slot
        };
        let slot = order
            .iter()
            .filter_map(|&index| {
                let state = states.get(index);
                let no_windows = state
                    .is_none_or(|state| state.five_hour.is_none() && state.seven_day.is_none());
                (!signed_out(state) && !expired(state) && no_windows)
                    .then(|| labels.get(&self.names[index]))
                    .flatten()
                    .map(|label| cells::display_width(&label.text))
            })
            .fold(min_slot, usize::max)
            .min(max_slot);
        let base = 4 + name_width + 2 + slot;
        let content = if alone {
            ALONE_TEXT.len() + 1
        } else {
            base + if account { 2 + account_width } else { 0 }
        };
        let width = (content.max(footer_width + 1) + 2).min(usize::from(area.width)) as u16;
        let out = order
            .iter()
            .filter(|index| signed_out(states.get(**index)))
            .count();
        let wanted = 5 + if alone {
            1
        } else {
            order.len() + usize::from(out > 0)
        };
        let height = (wanted as u16).min(area.height);
        let popup = Rect::new(
            area.x + area.width.saturating_sub(width) / 2,
            area.y + area.height.saturating_sub(height) / 2,
            width,
            height,
        );
        let inner = Rect::new(
            popup.x + 1,
            popup.y + 1,
            popup.width.saturating_sub(2),
            popup.height.saturating_sub(2),
        );
        frame.render_widget(Clear, popup);
        frame.render_widget(
            Block::default()
                .title(Span::styled(" Claude profile ", Style::default().fg(TEAL)))
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .border_style(Style::default().fg(TEAL))
                .style(Style::default().bg(BG)),
            popup,
        );
        let dim = Style::default().fg(DIM);
        let footer_y = inner.bottom().saturating_sub(1);
        let separator_y = footer_y.saturating_sub(1);
        let body = Rect::new(
            inner.x,
            inner.y,
            inner.width,
            separator_y.saturating_sub(inner.y),
        );
        let mut lines = Vec::new();
        let mut rows = Vec::new();
        let mut first = self.picker.as_ref().map_or(0, |picker| picker.first);
        if alone {
            first = 0;
            lines.push(Line::from(Span::styled(
                ALONE_TEXT,
                Style::default().fg(DIM_WHITE),
            )));
        } else {
            let show_header = body.height >= 2;
            let visible = usize::from(body.height.saturating_sub(u16::from(show_header)));
            if show_header {
                let mut header = format!("   {}", pad("PROFILE", name_width));
                if account {
                    header.push_str(&format!("  {}", pad("ACCOUNT", account_width)));
                }
                header.push_str(&format!(
                    "  {}",
                    pad(&format!("5H{}", self.display.header_suffix()), WINDOW)
                ));
                header.push_str(&format!(
                    "  {}",
                    pad(&format!("WEEK{}", self.display.header_suffix()), WINDOW)
                ));
                lines.push(Line::from(Span::styled(header, dim)));
            }
            let mut entries: Vec<(Option<String>, Line<'static>)> = Vec::new();
            let mut focused_entry = None;
            for (position, index) in order.iter().enumerate() {
                let state = states.get(*index);
                if signed_out(state)
                    && order[..position]
                        .iter()
                        .all(|earlier| !signed_out(states.get(*earlier)))
                {
                    entries.push((None, Line::from(Span::styled(" Signed out", dim))));
                }
                let name = &self.names[*index];
                let saved = *name == self.selected;
                let row_style = if *name == focus {
                    focused_entry = Some(entries.len());
                    Style::default().bg(SELECTED_BG)
                } else {
                    Style::default()
                };
                let mark = match state {
                    _ if saved => Span::styled(" ✓ ", Style::default().fg(TEAL)),
                    Some(state) if state.suggested => {
                        Span::styled(" ★ ", Style::default().fg(TEAL))
                    }
                    _ => Span::raw("   "),
                };
                let mut spans = vec![
                    mark,
                    Span::styled(
                        pad(name, name_width),
                        Style::default()
                            .fg(name_color(saved, state))
                            .add_modifier(if saved {
                                Modifier::BOLD
                            } else {
                                Modifier::empty()
                            }),
                    ),
                ];
                if account {
                    spans.push(Span::raw("  "));
                    spans.push(Span::styled(
                        pad(
                            state
                                .and_then(|state| state.email.as_deref())
                                .unwrap_or("-"),
                            account_width,
                        ),
                        dim,
                    ));
                }
                spans.push(Span::raw("  "));
                let label = labels.get(name);
                let no_windows = state
                    .is_none_or(|state| state.five_hour.is_none() && state.seven_day.is_none());
                if signed_out(state) {
                    spans.push(Span::styled("not signed in", dim));
                } else if expired(state) {
                    let text = state
                        .and_then(|state| state.login.as_ref())
                        .map(|(text, _)| text.as_str())
                        .unwrap_or("expired");
                    spans.push(Span::styled(pad(text, slot), Style::default().fg(RED)));
                } else if let Some(label) = label
                    && no_windows
                {
                    let style = if label.warning {
                        Style::default().fg(YELLOW)
                    } else {
                        dim
                    };
                    spans.push(Span::styled(pad(&label.text, slot), style));
                } else if no_windows && state.is_some_and(|state| state.stale) {
                    let text = state
                        .and_then(|state| state.seen.as_deref())
                        .map(|seen| format!("stale {}", seen.trim_end_matches(" ago")))
                        .unwrap_or_else(|| "stale".into());
                    spans.push(Span::styled(pad(&text, slot), Style::default().fg(YELLOW)));
                } else if no_windows && state.is_some_and(|state| state.status == NO_LIMITS_STATUS)
                {
                    spans.push(Span::styled(pad(NO_LIMITS_STATUS, slot), dim));
                } else {
                    let unread = label.is_none()
                        && state.is_some_and(|state| {
                            state.seen.is_none()
                                && state.five_hour.is_none()
                                && state.seven_day.is_none()
                        });
                    spans.extend(window(
                        state.and_then(|state| state.five_hour.as_ref()),
                        if unread { "not checked" } else { "-" },
                        self.display,
                    ));
                    spans.push(Span::raw("  "));
                    spans.extend(window(
                        state.and_then(|state| state.seven_day.as_ref()),
                        "-",
                        self.display,
                    ));
                }
                entries.push((Some(name.clone()), Line::from(spans).style(row_style)));
            }
            if visible == 0 {
                first = 0;
            } else {
                let max_first = entries.len().saturating_sub(visible);
                first = first.min(max_first);
                if let Some(focused_pos) = focused_entry {
                    if focused_pos < first {
                        first = focused_pos;
                    } else if focused_pos >= first + visible {
                        first = focused_pos + 1 - visible;
                    }
                }
            }
            for (name, line) in entries.into_iter().skip(first).take(visible) {
                let y = inner.y + lines.len() as u16;
                if let Some(name) = name {
                    rows.push((Rect::new(inner.x, y, inner.width, 1), name));
                }
                lines.push(line);
            }
        }
        frame.render_widget(Paragraph::new(lines), body);
        frame.render_widget(
            Paragraph::new(format!("├{}┤", "─".repeat(usize::from(inner.width))))
                .style(Style::default().fg(TEAL)),
            Rect::new(popup.x, separator_y, popup.width, 1),
        );
        let mut buttons = Vec::new();
        let mut x = inner.x + 1;
        for &(key, label, code) in footer {
            let key_width = (key.len() as u16).min(inner.right().saturating_sub(x));
            if key_width > 0 {
                let rect = Rect::new(x, footer_y, key_width, 1);
                frame.render_widget(
                    Paragraph::new(key).style(Style::default().fg(TEAL).bg(SELECTED_BG)),
                    rect,
                );
                buttons.push((rect, code));
                x = x.saturating_add(key_width);
            }
            let label_width = (label.len() as u16).min(inner.right().saturating_sub(x));
            if label_width > 0 {
                frame.render_widget(
                    Paragraph::new(label).style(dim),
                    Rect::new(x, footer_y, label_width, 1),
                );
                x = x.saturating_add(label_width);
            }
        }
        if let Some(picker) = &mut self.picker {
            picker.first = first;
            picker.rows = rows;
            picker.buttons = buttons;
        }
    }
}
