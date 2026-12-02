use super::Accounts;
use crate::claude_accounts::profile_state::{ProfileState, Tone, WindowView};
use crate::tui::{
    BG, DIM, DIM_WHITE, PURPLE, RED, SELECTED_BG, TEAL, WHITE, YELLOW, cells, usage_limits::display,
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

#[derive(Default)]
pub(in crate::tui) struct Picker {
    focus: usize,
    rows: Vec<(Rect, usize)>,
    buttons: Vec<(Rect, KeyCode)>,
}

pub(in crate::tui) enum PickerAction {
    None,
    Manage,
    Act(char),
}

pub(in crate::tui) struct Chip {
    pub(in crate::tui) name: String,
    pub(in crate::tui) window: Option<(&'static str, u64)>,
    pub(in crate::tui) tone: Tone,
}

fn signed_out(state: Option<&ProfileState>) -> bool {
    state
        .and_then(|state| state.login.as_ref())
        .is_some_and(|(_, tone)| *tone == Tone::Bad)
}

fn fullest(state: &ProfileState) -> Option<(&'static str, u64)> {
    [
        ("5h", state.five_hour.as_ref()),
        ("week", state.seven_day.as_ref()),
    ]
    .into_iter()
    .filter_map(|(label, view)| view.map(|view| (label, view.percent)))
    .max_by_key(|(_, percent)| *percent)
}

pub(in crate::tui) fn used_color(percent: u64) -> Color {
    match percent {
        80.. => RED,
        50.. => YELLOW,
        _ => PURPLE,
    }
}

pub(in crate::tui) fn bar(percent: u64, cells: usize) -> Vec<Span<'static>> {
    let shown = display::shown(percent) as usize;
    let filled = (shown * cells + 50) / 100;
    vec![
        Span::styled("█".repeat(filled), Style::default().fg(used_color(percent))),
        Span::styled("░".repeat(cells - filled), Style::default().fg(DIM)),
        Span::raw(format!(" {:>3}%", shown)),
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

fn window(view: Option<&WindowView>, empty: &str) -> Vec<Span<'static>> {
    match view {
        Some(view) => bar(view.percent, BAR),
        None => vec![Span::styled(pad(empty, WINDOW), Style::default().fg(DIM))],
    }
}

impl Accounts {
    pub(super) fn current_states(&self) -> Vec<ProfileState> {
        let time = std::time::SystemTime::now();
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

    pub(in crate::tui) fn chip(&self) -> Option<Chip> {
        if !self.local || self.overridden {
            return None;
        }
        let index = self.names.iter().position(|name| *name == self.selected)?;
        let states = self.current_states();
        let state = states.get(index);
        Some(Chip {
            name: self.selected.clone(),
            window: state.and_then(fullest),
            tone: state.map_or(Tone::Dim, |state| state.status_tone),
        })
    }

    #[cfg(test)]
    pub(super) fn picker_focus_name(&self) -> Option<&str> {
        let focus = self.picker.as_ref()?.focus;
        self.names.get(focus).map(String::as_str)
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

    pub(in crate::tui) fn open_picker(&mut self) {
        if !self.local || self.controls.active() {
            return;
        }
        if self.names.is_empty() {
            self.enter();
        }
        self.cancel();
        if self.overridden {
            self.status = "CLAUDE_CONFIG_DIR overrides the selection".into();
            return;
        }
        let states = self.current_states();
        let focus = super::quick::target(&self.names, &states, &self.selected, None)
            .or_else(|| self.names.iter().position(|name| *name == self.selected))
            .unwrap_or(0);
        self.status.clear();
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
        let Some(focus) = self.picker.as_ref().map(|picker| picker.focus) else {
            return PickerAction::None;
        };
        let states = self.current_states();
        let order = self.order(&states);
        let at = order.iter().position(|index| *index == focus).unwrap_or(0);
        let step =
            |by: isize| order[(at as isize + by).rem_euclid(order.len().max(1) as isize) as usize];
        match code {
            KeyCode::Down | KeyCode::Char('j') if !order.is_empty() => self.set_focus(step(1)),
            KeyCode::Up | KeyCode::Char('k') if !order.is_empty() => self.set_focus(step(-1)),
            KeyCode::Char('n' | 'N') => {
                let after = self.names.get(focus).cloned();
                if let Some(next) =
                    super::quick::target(&self.names, &states, &self.selected, after.as_deref())
                {
                    self.set_focus(next);
                }
            }
            KeyCode::Enter => self.use_focused(focus),
            KeyCode::Esc | KeyCode::Char('q') => self.picker = None,
            KeyCode::Char('m' | 'M') => {
                self.picker = None;
                return PickerAction::Manage;
            }
            KeyCode::Char(key @ ('l' | 'L' | 'a' | 'A')) => {
                self.picker = None;
                self.focus = focus;
                return PickerAction::Act(key.to_ascii_lowercase());
            }
            _ => {}
        }
        PickerAction::None
    }

    fn set_focus(&mut self, index: usize) {
        if let Some(picker) = &mut self.picker {
            picker.focus = index;
        }
    }

    fn use_focused(&mut self, focus: usize) {
        self.picker = None;
        let Some(name) = self.names.get(focus).cloned() else {
            return;
        };
        if name == self.selected {
            self.status = format!("{name} is already saved for the next launch");
            return;
        }
        #[cfg(unix)]
        let saved = crate::claude_accounts::save_selection(&name, Some(&self.selected)).is_ok();
        #[cfg(not(unix))]
        let saved = false;
        if saved {
            self.status = format!("{name} saved for the next launch");
            self.selected = name;
        } else {
            self.status = "Selection not saved; reload and retry".into();
        }
    }

    pub(in crate::tui) fn picker_click(&mut self, x: u16, y: u16) -> Option<KeyCode> {
        let picker = self.picker.as_mut()?;
        let at = Position::new(x, y);
        if let Some((_, index)) = picker.rows.iter().find(|(rect, _)| rect.contains(at)) {
            picker.focus = *index;
            return Some(KeyCode::Enter);
        }
        picker
            .buttons
            .iter()
            .find(|(rect, _)| rect.contains(at))
            .map(|(_, key)| *key)
    }

    pub(in crate::tui) fn render_picker(&mut self, frame: &mut ratatui::Frame<'_>, area: Rect) {
        let Some(focus) = self.picker.as_ref().map(|picker| picker.focus) else {
            return;
        };
        let states = self.current_states();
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
        let footer_width = FOOTER
            .iter()
            .map(|(key, label, _)| key.len() + label.len())
            .sum::<usize>();
        let room = usize::from(area.width.saturating_sub(4));
        let base = 4 + name_width + 2 + WINDOW;
        let week = base + 2 + WINDOW <= room;
        let account = week && base + 2 + WINDOW + 2 + account_width <= room;
        let content =
            base + if week { 2 + WINDOW } else { 0 } + if account { 2 + account_width } else { 0 };
        let width = (content.max(footer_width + 1) + 2).min(usize::from(area.width)) as u16;
        let out = order
            .iter()
            .filter(|index| signed_out(states.get(**index)))
            .count();
        let alone = self.names.len() <= 1;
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
        let mut lines = Vec::new();
        let mut rows = Vec::new();
        if alone {
            lines.push(Line::from(Span::styled(
                " Only one profile. Press A to add another.",
                Style::default().fg(DIM_WHITE),
            )));
        } else {
            let mut header = format!("   {}", pad("PROFILE", name_width));
            if account {
                header.push_str(&format!("  {}", pad("ACCOUNT", account_width)));
            }
            header.push_str(&format!(
                "  {}",
                pad(&format!("5H{}", display::suffix()), WINDOW)
            ));
            if week {
                header.push_str(&format!(
                    "  {}",
                    pad(&format!("WEEK{}", display::suffix()), WINDOW)
                ));
            }
            lines.push(Line::from(Span::styled(header, dim)));
            for (position, index) in order.iter().enumerate() {
                let state = states.get(*index);
                if signed_out(state)
                    && order[..position]
                        .iter()
                        .all(|earlier| !signed_out(states.get(*earlier)))
                {
                    lines.push(Line::from(Span::styled(" Signed out", dim)));
                }
                let saved = self.names[*index] == self.selected;
                let row_style = if *index == focus {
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
                        pad(&self.names[*index], name_width),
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
                if signed_out(state) {
                    spans.push(Span::styled("not signed in", dim));
                } else {
                    let unread = state.is_some_and(|state| {
                        state.seen.is_none()
                            && state.five_hour.is_none()
                            && state.seven_day.is_none()
                    });
                    spans.extend(window(
                        state.and_then(|state| state.five_hour.as_ref()),
                        if unread { "not checked" } else { "-" },
                    ));
                    if week {
                        spans.push(Span::raw("  "));
                        spans.extend(window(
                            state.and_then(|state| state.seven_day.as_ref()),
                            "-",
                        ));
                    }
                }
                let y = inner.y + lines.len() as u16;
                if y < inner.bottom().saturating_sub(2) {
                    rows.push((Rect::new(inner.x, y, inner.width, 1), *index));
                }
                lines.push(Line::from(spans).style(row_style));
            }
        }
        let footer_y = inner.bottom().saturating_sub(1);
        let separator_y = footer_y.saturating_sub(1);
        let body = Rect::new(
            inner.x,
            inner.y,
            inner.width,
            separator_y.saturating_sub(inner.y),
        );
        frame.render_widget(Paragraph::new(lines), body);
        frame.render_widget(
            Paragraph::new(format!("├{}┤", "─".repeat(usize::from(inner.width))))
                .style(Style::default().fg(TEAL)),
            Rect::new(popup.x, separator_y, popup.width, 1),
        );
        let mut buttons = Vec::new();
        let mut x = inner.x + 1;
        for (key, label, code) in FOOTER {
            let key_width = (key.len() as u16).min(inner.right().saturating_sub(x));
            let rect = Rect::new(x, footer_y, key_width, 1);
            frame.render_widget(
                Paragraph::new(key).style(Style::default().fg(TEAL).bg(SELECTED_BG)),
                rect,
            );
            buttons.push((rect, code));
            x = x.saturating_add(key_width);
            let label_width = (label.len() as u16).min(inner.right().saturating_sub(x));
            frame.render_widget(
                Paragraph::new(label).style(dim),
                Rect::new(x, footer_y, label_width, 1),
            );
            x = x.saturating_add(label_width);
        }
        if let Some(picker) = &mut self.picker {
            picker.rows = rows;
            picker.buttons = buttons;
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crossterm::event::{KeyEvent, KeyModifiers};

    fn accounts() -> Accounts {
        let mut accounts = Accounts::new(true);
        accounts.names = vec!["default".into(), "backup".into(), "work".into()];
        accounts.selected = "work".into();
        accounts
    }

    fn press(app: &mut crate::tui::MonitorApp, code: KeyCode) {
        let state: crate::monitor::snapshot::MonitorSnapshot = crate::monitor::mock_state().into();
        app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &state);
    }

    #[test]
    fn n_opens_the_switcher_in_place_and_moves_through_targets_without_saving() {
        let mut app = crate::tui::mouse_tests::app_for_accounts_test(accounts());
        app.usage_open = false;
        press(&mut app, KeyCode::Char('n'));
        assert!(!app.usage_open && app.accounts.picker_open());
        assert_eq!(app.accounts.picker_focus_name(), Some("default"));
        press(&mut app, KeyCode::Char('n'));
        assert_eq!(app.accounts.picker_focus_name(), Some("backup"));
        press(&mut app, KeyCode::Down);
        assert_eq!(app.accounts.picker_focus_name(), Some("work"));
        let text = app.accounts.picker_text(100);
        assert!(
            text.contains("Claude profile") && text.contains("✓ work"),
            "{text}"
        );
        assert!(
            text.contains("Enter use  L sign in  A add  M manage  Esc close"),
            "{text}"
        );
        press(&mut app, KeyCode::Esc);
        assert!(!app.accounts.picker_open());
        assert_eq!(app.accounts.selected, "work");
    }

    #[test]
    fn a_row_click_saves_and_manage_opens_usage() {
        let mut app = crate::tui::mouse_tests::app_for_accounts_test(accounts());
        app.usage_open = false;
        press(&mut app, KeyCode::Char('n'));
        app.accounts.picker_text(100);
        let (row, _) = app.accounts.picker.as_ref().unwrap().rows[1];
        let code = app.accounts.picker_click(row.x + 2, row.y);
        assert_eq!(code, Some(KeyCode::Enter));
        assert_eq!(app.accounts.picker_focus_name(), Some("backup"));
        press(&mut app, KeyCode::Char('m'));
        assert!(app.usage_open && !app.accounts.picker_open());
    }

    #[test]
    fn the_switcher_stays_closed_when_read_only_overridden_or_busy() {
        let mut read_only = Accounts::new(false);
        read_only.names = vec!["default".into(), "backup".into()];
        read_only.open_picker();
        assert!(!read_only.picker_open());
        let mut overridden = accounts();
        overridden.overridden = true;
        overridden.open_picker();
        assert!(!overridden.picker_open());
        assert_eq!(
            overridden.status,
            "CLAUDE_CONFIG_DIR overrides the selection"
        );
        let mut acting = accounts();
        acting.focus = 1;
        acting.action_key('d');
        acting.open_picker();
        assert!(!acting.picker_open());
        let mut alone = accounts();
        alone.names.truncate(1);
        alone.selected = "default".into();
        alone.open_picker();
        assert!(
            alone
                .picker_text(80)
                .contains("Only one profile. Press A to add another.")
        );
    }

    #[test]
    fn narrow_switcher_drops_the_account_then_the_week_column() {
        let mut accounts = accounts();
        accounts.open_picker();
        let wide = accounts.picker_text(100);
        assert!(wide.contains("ACCOUNT") && wide.contains("WEEK"), "{wide}");
        let medium = accounts.picker_text(45);
        assert!(
            !medium.contains("ACCOUNT") && medium.contains("WEEK"),
            "{medium}"
        );
        let narrow = accounts.picker_text(30);
        assert!(
            !narrow.contains("WEEK") && narrow.contains("5H"),
            "{narrow}"
        );
    }
}
