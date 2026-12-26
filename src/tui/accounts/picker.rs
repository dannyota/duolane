use super::Accounts;
use crate::claude_accounts::profile_state::{NO_LIMITS_STATUS, ProfileState, Tone};
use crate::codex_accounts::view::{LoginBinding, SavedSelection};
use crate::tui::{DIM, PURPLE, RED, TEAL, WHITE, YELLOW, usage_limits::display::UsageDisplay};
use crossterm::event::KeyCode;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Color, Style};
use ratatui::text::Span;
use std::collections::BTreeMap;

#[path = "picker_chrome.rs"]
mod chrome;
pub(super) use chrome::{FooterButton, pad, render_overlay_footer, render_overlay_frame};

#[path = "picker_draw.rs"]
mod draw;

const BAR: usize = 6;
pub(super) const PRESS_L: &str = "press l on it";

pub(super) fn from_overview(text: String) -> String {
    match text.strip_suffix(PRESS_L) {
        Some(start) => {
            let start = start.replacen("rejected the login of ", "rejected ", 1);
            format!("{start}press n, select it, press L")
        }
        None => text,
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::tui) enum Provider {
    #[default]
    Claude,
    ChatGpt,
}

pub(super) struct SwitchRow {
    pub(super) name: String,
    pub(super) email: String,
    pub(super) saved: bool,
    pub(super) suggested: bool,
    pub(super) tone: Tone,
    pub(super) out: bool,
    pub(super) cells: Cells,
}

pub(super) enum Cells {
    Text {
        text: String,
        color: Color,
        widens: bool,
    },
    Bars {
        five: Option<u64>,
        week: Option<u64>,
        empty: &'static str,
    },
}

pub(super) struct Section {
    pub(super) provider: Provider,
    pub(super) rows: Vec<SwitchRow>,
    pub(super) blocked: Option<String>,
}

impl Section {
    fn takes_focus(&self) -> bool {
        self.blocked.is_none() && !self.rows.is_empty()
    }

    fn ordered(&self) -> impl Iterator<Item = &SwitchRow> {
        let out = |out: bool| self.rows.iter().filter(move |row| row.out == out);
        out(false).chain(out(true))
    }

    fn has(&self, name: &str) -> bool {
        self.rows.iter().any(|row| row.name == name)
    }
}

#[derive(Default)]
pub(in crate::tui) struct Picker {
    pub(super) provider: Provider,
    pub(super) focus: String,
    first: usize,
    pub(super) rows: Vec<(Rect, String)>,
    pub(super) chat_rows: Vec<(Rect, String)>,
    pub(super) buttons: Vec<(Rect, KeyCode)>,
    pub(super) drawn: Option<Drawn>,
}

pub(super) struct Drawn {
    #[cfg_attr(not(unix), allow(dead_code))]
    identities: BTreeMap<String, String>,
    saved: String,
    pub(super) chat: Vec<(String, LoginBinding)>,
    pub(super) selection: SavedSelection,
}

impl Drawn {
    pub(super) fn binding(&self, name: &str) -> Option<&LoginBinding> {
        self.chat
            .iter()
            .find(|(row, _)| row == name)
            .map(|(_, binding)| binding)
    }
}

pub(in crate::tui) enum PickerAction {
    None,
    Manage(Provider, String),
    Add(Provider),
    Login(Provider, String),
    Use(Provider, String),
}

pub(in crate::tui) struct Outcome {
    pub(in crate::tui) text: String,
    pub(in crate::tui) done: bool,
}

impl Outcome {
    pub(super) fn refused(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            done: false,
        }
    }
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

fn name_color(saved: bool, tone: Tone) -> Color {
    match tone {
        _ if saved => TEAL,
        Tone::Bad => RED,
        Tone::Warn => YELLOW,
        _ => WHITE,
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
        let mut states = roster.verified_states(&self.usage_limits(time), now);
        #[cfg(not(unix))]
        let mut states = roster.states(&self.usage_limits(time), now);
        let used = self.names.iter().position(|name| *name == self.selected);
        super::quick::settle_suggestion(&mut states, used);
        states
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
        let text = self.status.clone();
        self.show_overview_message(&text);
    }

    pub(super) fn drop_switcher(&mut self) {
        if self.picker.take().is_some() {
            self.show_overview_message("Unable to load local profiles");
        }
    }

    pub(super) fn reconcile_picker(&mut self) {
        let Some(picker) = &self.picker else {
            return;
        };
        if self.overridden && self.chat.is_none() {
            self.picker = None;
            return;
        }
        if picker.provider != Provider::Claude {
            return;
        }
        let focus = picker.focus.clone();
        let replaced = picker
            .drawn
            .as_ref()
            .is_some_and(|drawn| drawn.identities.get(&focus) != self.identities.get(&focus));
        if self.overridden {
            self.picker = None;
        } else if !focus.is_empty() && !self.names.contains(&focus) {
            self.picker = None;
            self.report_missing_profile(&focus);
        } else if replaced {
            self.picker = None;
            let text = format!("{focus} changed; check it and try again");
            let text = crate::text::terminal_text(&text);
            self.show_overview_message(&text);
            self.say(Tone::Warn, text);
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

    pub(in crate::tui) fn focus_row(&mut self, provider: Provider, name: &str) {
        match provider {
            Provider::Claude => {
                if let Some(index) = self.names.iter().position(|candidate| candidate == name) {
                    self.focus = index;
                }
            }
            Provider::ChatGpt => self.focus_chat_row(name),
        }
    }

    pub(in crate::tui) fn focus_section(&mut self, provider: Provider) {
        match provider {
            Provider::Claude => self.focus_claude(),
            Provider::ChatGpt => self.focus_chat_table(),
        }
    }

    pub(in crate::tui) fn login_row(&mut self, provider: Provider, name: &str) {
        self.load_roster(false, super::quick::StatusPolicy::PreserveUnread);
        match provider {
            Provider::Claude => self.login_named(name),
            Provider::ChatGpt if self.has_account(name) => {
                self.focus_chat_row(name);
                self.action_key('l');
            }
            Provider::ChatGpt => self.report_missing_account(name),
        }
    }

    pub(in crate::tui) fn use_row(
        &mut self,
        provider: Provider,
        name: &str,
        usage: bool,
    ) -> Option<Outcome> {
        match provider {
            Provider::Claude => self.use_claude(name, usage),
            Provider::ChatGpt => self.use_chat(name, usage),
        }
    }

    fn use_claude(&mut self, name: &str, usage: bool) -> Option<Outcome> {
        let index = self.names.iter().position(|candidate| candidate == name);
        if index.is_some_and(|index| signed_out(self.current_states().get(index))) {
            self.picker = None;
            let mut text = format!("{name} is not signed in; {PRESS_L}");
            if usage {
                self.focus_row(Provider::Claude, name);
            } else {
                text = from_overview(text);
            }
            let text = crate::text::terminal_text(&text);
            self.say(Tone::Warn, text.clone());
            return Some(Outcome::refused(text));
        }
        let done = self.use_focused(name)?;
        Some(Outcome {
            text: self.status.clone(),
            done,
        })
    }

    fn claude_section(&self, now: std::time::SystemTime) -> Section {
        let states = self.current_states_at(now);
        let labels = self.usage_labels(now);
        let rows = self
            .names
            .iter()
            .enumerate()
            .map(|(index, name)| {
                let state = states.get(index);
                SwitchRow {
                    name: name.clone(),
                    email: state
                        .and_then(|state| state.email.clone())
                        .unwrap_or_else(|| "-".into()),
                    saved: *name == self.selected,
                    suggested: state.is_some_and(|state| state.suggested),
                    tone: state.map_or(Tone::Dim, |state| state.status_tone),
                    out: signed_out(state),
                    cells: claude_cells(state, labels.get(name)),
                }
            })
            .collect();
        let blocked = if self.overridden {
            Some("! CLAUDE_CONFIG_DIR overrides selection".into())
        } else if self.names.is_empty() {
            Some("Unable to load local profiles".into())
        } else {
            None
        };
        let rows = if self.overridden { Vec::new() } else { rows };
        Section {
            provider: Provider::Claude,
            rows,
            blocked,
        }
    }

    pub(super) fn sections(&self, now: std::time::SystemTime) -> Vec<Section> {
        std::iter::once(self.claude_section(now))
            .chain(self.chat_section(now))
            .collect()
    }

    fn first_focus(&self, provider: Provider) -> String {
        match provider {
            Provider::Claude => {
                let states = self.current_states();
                super::quick::switcher_target(&self.names, &states, &self.selected, None)
                    .or_else(|| self.names.iter().position(|name| *name == self.selected))
                    .and_then(|index| self.names.get(index))
                    .or_else(|| self.names.first())
                    .cloned()
                    .unwrap_or_default()
            }
            Provider::ChatGpt => self.chat_first_focus(),
        }
    }

    pub(in crate::tui) fn open_picker(&mut self) {
        self.open_picker_with(None);
    }

    pub(in crate::tui) fn open_picker_in(&mut self, provider: Provider) {
        self.open_picker_with(Some(provider));
    }

    fn open_picker_with(&mut self, wanted: Option<Provider>) {
        if !self.local || self.controls.active() || self.action_busy() || self.reminder_open() {
            return;
        }
        if let Some(provider) = wanted
            && self.show_override(provider)
        {
            return;
        }
        if self.chat.is_none() && self.overridden {
            return;
        }
        let ok = self.load_roster(false, super::quick::StatusPolicy::PreserveUnread);
        let mut provider = Provider::Claude;
        if self.chat.is_some() {
            let wanted = wanted.unwrap_or_else(|| self.overview_provider());
            let sections = self.sections(self.clock_now());
            let focusable = |section: &&Section| section.takes_focus();
            let Some(section) = sections
                .iter()
                .filter(focusable)
                .find(|section| section.provider == wanted)
                .or_else(|| sections.iter().find(focusable))
            else {
                return;
            };
            provider = section.provider;
        } else if !ok || self.overridden {
            return;
        }
        self.clear_overview_banner();
        self.picker = Some(Picker {
            provider,
            focus: self.first_focus(provider),
            ..Default::default()
        });
    }

    fn show_override(&mut self, provider: Provider) -> bool {
        match provider {
            Provider::Claude if self.overridden => {
                self.say(Tone::Warn, "CLAUDE_CONFIG_DIR overrides selection".into());
            }
            Provider::ChatGpt if self.chat_overridden() => self.clear_chat_result(),
            _ => return false,
        }
        true
    }

    pub(in crate::tui) fn picker_key(&mut self, code: KeyCode) -> PickerAction {
        let Some((provider, focus)) = self
            .picker
            .as_ref()
            .map(|picker| (picker.provider, picker.focus.clone()))
        else {
            return PickerAction::None;
        };
        if self.chat.is_none() && self.names.len() <= 1 {
            return match code {
                KeyCode::Esc | KeyCode::Char('q') => {
                    self.picker = None;
                    PickerAction::None
                }
                KeyCode::Char('a' | 'A') => {
                    self.picker = None;
                    PickerAction::Add(Provider::Claude)
                }
                _ => PickerAction::None,
            };
        }
        let sections = self.sections(self.clock_now());
        let current = sections.iter().find(|section| section.provider == provider);
        if !focus.is_empty() && !current.is_some_and(|section| section.has(&focus)) {
            self.picker = None;
            match provider {
                Provider::Claude => self.report_missing_profile(&focus),
                Provider::ChatGpt => self.report_missing_account(&focus),
            }
            return PickerAction::None;
        }
        match code {
            KeyCode::Down | KeyCode::Char('j') => self.step_focus(&sections, 1),
            KeyCode::Up | KeyCode::Char('k') => self.step_focus(&sections, -1),
            KeyCode::Tab => {
                let other = sections
                    .iter()
                    .find(|section| section.provider != provider && section.takes_focus());
                if let Some(other) = other {
                    let name = self.first_focus(other.provider);
                    self.set_focus(other.provider, name);
                }
            }
            KeyCode::Char('n' | 'N') => {
                let after = (!focus.is_empty()).then_some(focus.as_str());
                let next = match provider {
                    Provider::Claude => {
                        let states = self.current_states();
                        super::quick::switcher_target(&self.names, &states, &self.selected, after)
                            .map(|index| self.names[index].clone())
                    }
                    Provider::ChatGpt => self.chat_target(after),
                };
                if let Some(name) = next {
                    self.set_focus(provider, name);
                }
            }
            KeyCode::Enter => return PickerAction::Use(provider, focus),
            KeyCode::Esc | KeyCode::Char('q') => self.picker = None,
            KeyCode::Char('m' | 'M') => {
                self.picker = None;
                return PickerAction::Manage(provider, focus);
            }
            KeyCode::Char('a' | 'A') => {
                self.picker = None;
                return PickerAction::Add(provider);
            }
            KeyCode::Char('l' | 'L') => {
                self.picker = None;
                return PickerAction::Login(provider, focus);
            }
            _ => {}
        }
        PickerAction::None
    }

    fn step_focus(&mut self, sections: &[Section], by: isize) {
        let order: Vec<(Provider, &str)> = sections
            .iter()
            .filter(|section| section.takes_focus())
            .flat_map(|section| {
                section
                    .ordered()
                    .map(|row| (section.provider, row.name.as_str()))
            })
            .collect();
        let Some(picker) = &self.picker else {
            return;
        };
        let at = order
            .iter()
            .position(|(provider, name)| *provider == picker.provider && *name == picker.focus)
            .unwrap_or(0);
        if !order.is_empty() {
            let index = (at as isize + by).rem_euclid(order.len() as isize) as usize;
            let (provider, name) = order[index];
            self.set_focus(provider, name.to_owned());
        }
    }

    fn set_focus(&mut self, provider: Provider, name: String) {
        if let Some(picker) = &mut self.picker {
            picker.provider = provider;
            picker.focus = name;
        }
    }

    fn use_focused(&mut self, name: &str) -> Option<bool> {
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
        })
    }

    pub(super) fn use_focused_with(
        &mut self,
        name: &str,
        save: impl FnOnce(&str, &str) -> Result<(), ()>,
    ) -> Option<bool> {
        let expected = self
            .picker
            .take()
            .and_then(|picker| picker.drawn)
            .map_or_else(|| self.selected.clone(), |drawn| drawn.saved);
        if !self.names.iter().any(|candidate| candidate == name) {
            self.report_missing_profile(name);
            return None;
        }
        self.display_notice = None;
        self.controls.clear_message();
        self.keep_status = true;
        let saved = save(name, &expected).is_ok();
        if saved {
            self.status = format!("{name} saved for the next launch");
            self.plain_selection_status = true;
            let previous = std::mem::replace(&mut self.selected, name.to_owned());
            self.on_selection_saved(&previous);
        } else {
            self.status = super::SELECTION_REFUSED.into();
            self.plain_selection_status = false;
        }
        Some(saved)
    }

    pub(in crate::tui) fn picker_click(&mut self, x: u16, y: u16) -> Option<KeyCode> {
        let at = Position::new(x, y);
        let picker = self.picker.as_ref()?;
        let clicked = [
            (Provider::Claude, &picker.rows),
            (Provider::ChatGpt, &picker.chat_rows),
        ]
        .into_iter()
        .find_map(|(provider, rows)| {
            let (_, name) = rows.iter().find(|(rect, _)| rect.contains(at))?;
            Some((provider, name.clone()))
        });
        if let Some((provider, name)) = clicked {
            if provider == Provider::Claude && !self.names.contains(&name) {
                self.picker = None;
                self.report_missing_profile(&name);
                return None;
            }
            self.set_focus(provider, name);
            return Some(KeyCode::Enter);
        }
        picker
            .buttons
            .iter()
            .find(|(rect, _)| rect.contains(at))
            .map(|(_, key)| *key)
    }
}

fn claude_cells(
    state: Option<&ProfileState>,
    label: Option<&crate::tui::profile_table::RowLabel>,
) -> Cells {
    let text = |text: String, color, widens| Cells::Text {
        text,
        color,
        widens,
    };
    let no_windows =
        state.is_none_or(|state| state.five_hour.is_none() && state.seven_day.is_none());
    if signed_out(state) {
        return text("not signed in".into(), DIM, false);
    }
    if expired(state) {
        let login = state
            .and_then(|state| state.login.as_ref())
            .map_or("expired", |(login, _)| login.as_str());
        return text(login.to_owned(), RED, false);
    }
    if let Some(label) = label
        && no_windows
    {
        let color = if label.warning { YELLOW } else { DIM };
        return text(label.text.clone(), color, true);
    }
    if no_windows && state.is_some_and(|state| state.stale) {
        let stale = state
            .and_then(|state| state.seen.as_deref())
            .map(|seen| format!("stale {}", seen.trim_end_matches(" ago")))
            .unwrap_or_else(|| "stale".into());
        return text(stale, YELLOW, false);
    }
    if no_windows && state.is_some_and(|state| state.status == NO_LIMITS_STATUS) {
        return text(NO_LIMITS_STATUS.into(), DIM, false);
    }
    let unread = label.is_none()
        && state.is_some_and(|state| {
            state.seen.is_none() && state.five_hour.is_none() && state.seven_day.is_none()
        });
    Cells::Bars {
        five: state
            .and_then(|state| state.five_hour.as_ref())
            .map(|view| view.percent),
        week: state
            .and_then(|state| state.seven_day.as_ref())
            .map(|view| view.percent),
        empty: if unread { "not checked" } else { "-" },
    }
}
