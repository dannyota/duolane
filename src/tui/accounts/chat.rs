use super::Accounts;
use super::cards::{CardContent, CardHeaderRight, PlanCardData};
#[cfg(unix)]
use super::live_usage::{ChatAsk, ChatReply, ChatTarget};
use crate::claude_accounts::profile_state::Tone;
use crate::codex_accounts::view::{LoginBinding, Row, State, View};
use crate::text::terminal_text;
use ratatui::layout::Rect;
#[cfg(unix)]
use std::time::SystemTime;
use std::time::{Duration, Instant};

pub(super) mod actions;
mod overlay;
pub(super) mod switch;
mod table;

const CHECK_EVERY: Duration = Duration::from_secs(1);

pub(super) struct Chat {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    reader: crate::codex_accounts::Reader,
    pub(super) view: View,
    result: Option<(Tone, String)>,
    focus: Option<String>,
    claude_held: Option<String>,
    checked: Option<Instant>,
    pub(super) configured: bool,
    pub(super) area: Rect,
    pub(super) rows: Rect,
    pub(super) message: Rect,
    first: usize,
}

impl Chat {
    pub(super) fn new(configured: bool) -> Self {
        Self {
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            reader: Default::default(),
            view: Default::default(),
            result: None,
            focus: None,
            claude_held: None,
            checked: None,
            configured,
            area: Default::default(),
            rows: Default::default(),
            message: Default::default(),
            first: 0,
        }
    }

    fn read(&mut self) {
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        {
            self.view = self.reader.read();
        }
        self.checked = Some(Instant::now());
        if self.focus.is_some() {
            self.focus = self.focused_name().map(str::to_owned);
        }
    }

    fn home_name(&self) -> Option<&str> {
        self.view
            .selected
            .as_deref()
            .filter(|name| self.view.row(name).is_some())
            .or_else(|| self.view.rows.first().map(|row| row.name.as_str()))
    }

    fn is_selected(&self, row: &Row) -> bool {
        self.view.selected.as_ref() == Some(&row.name)
    }

    pub(super) fn has_result(&self) -> bool {
        self.result.is_some()
    }

    pub(super) fn focused_name(&self) -> Option<&str> {
        self.focus
            .as_deref()
            .filter(|name| self.view.row(name).is_some())
            .or_else(|| self.home_name())
    }

    fn focused_index(&self) -> usize {
        let name = self.focused_name();
        self.view
            .rows
            .iter()
            .position(|row| Some(row.name.as_str()) == name)
            .unwrap_or(0)
    }

    fn focus_index(&mut self, index: usize) {
        if let Some(row) = self.view.rows.get(index) {
            self.focus = Some(row.name.clone());
        }
    }

    pub(super) fn row_at(&self, at: ratatui::layout::Position) -> Option<(&str, &LoginBinding)> {
        if !self.rows.contains(at) {
            return None;
        }
        let row = self
            .view
            .rows
            .get(self.first + usize::from(at.y - self.rows.y))?;
        Some((&row.name, &row.binding))
    }

    pub(super) fn height(&self) -> u16 {
        u16::try_from(self.view.rows.len().saturating_add(5)).unwrap_or(u16::MAX)
    }
}

#[cfg(unix)]
pub(super) fn reader(
    chat: super::ChatContext,
) -> impl Fn(ChatAsk, tokio::sync::watch::Receiver<bool>) -> ChatReply {
    move |ask, cancel| {
        #[cfg(test)]
        let endpoint = chat.endpoint.as_deref();
        #[cfg(not(test))]
        let endpoint = None;
        match ask {
            ChatAsk::InUse => chat.runtime.block_on(chat.provider.read_live_usage(
                &chat.sources,
                endpoint,
                cancel,
            )),
            ChatAsk::Saved(name) => chat.runtime.block_on(chat.provider.read_saved_usage(
                &chat.sources,
                || crate::codex_accounts::saved_login(&name),
                endpoint,
                cancel,
            )),
        }
    }
}

pub(super) fn stack(height: u16, claude: u16, chat: u16, chat_focused: bool) -> (u16, u16) {
    if height >= claude.saturating_add(chat) {
        return (claude, chat);
    }
    if height < 8 {
        return if chat_focused {
            (0, height)
        } else {
            (height, 0)
        };
    }
    let (focused, other) = if chat_focused {
        (chat, claude)
    } else {
        (claude, chat)
    };
    let deficit = focused.saturating_add(other) - height;
    let other = other - deficit.min(other.saturating_sub(4));
    let focused = height - other;
    if chat_focused {
        (other, focused)
    } else {
        (focused, other)
    }
}

impl Accounts {
    pub(in crate::tui) fn chat_focused(&self) -> bool {
        self.chat.is_some() && self.focus >= self.names.len()
    }

    pub(super) fn reload_chat(&mut self) {
        if let Some(chat) = &mut self.chat {
            chat.read();
        }
        self.sync_chat_targets();
        self.reconcile_picker();
    }

    #[cfg(unix)]
    pub(super) fn poll_chat(&mut self) {
        let due = self.chat.as_ref().is_some_and(|chat| {
            chat.checked
                .is_none_or(|checked| checked.elapsed() >= CHECK_EVERY)
        });
        if due {
            self.reload_chat();
        }
    }

    fn sync_chat_targets(&mut self) {
        #[cfg(unix)]
        if let (Some(chat), Some(live)) = (&self.chat, &mut self.live) {
            let targets = chat
                .view
                .rows
                .iter()
                .enumerate()
                .filter(|_| chat.configured)
                .map(|(index, row)| ChatTarget {
                    name: row.name.clone(),
                    binding: row.binding.clone(),
                    credential: row.credential,
                    in_use: chat.view.login == Some(index),
                    state: row.state,
                })
                .collect();
            live.set_chat_targets(targets, !chat.view.partial);
        }
    }

    #[cfg(unix)]
    pub(super) fn other_accounts(&self, requests: usize, now: SystemTime) -> Option<String> {
        let chat = self.chat.as_ref()?;
        let view = &chat.view;
        let others = view.rows.len() - usize::from(view.login_row().is_some());
        if others == 0 {
            return None;
        }
        if requests > 0 {
            return Some(format!(
                "{others} more accounts · API key requests {requests}"
            ));
        }
        let used = view.login_row().and_then(|row| row.identity());
        let fullest = view
            .rows
            .iter()
            .enumerate()
            .filter(|(index, row)| {
                view.login != Some(*index)
                    && row.state == State::SignedIn
                    && (used.is_none() || row.identity() != used)
                    && !self.login_rejected(row)
            })
            .filter_map(|(_, row)| {
                let week = self.week_used(&row.binding, now)?;
                Some((week, row.name.as_str()))
            })
            .reduce(|best, next| if next.0 > best.0 { next } else { best });
        Some(match fullest {
            Some((week, name)) => {
                let left = if self.display.is_left() { " left" } else { "" };
                let extreme = if self.display.is_left() {
                    "lowest"
                } else {
                    "fullest"
                };
                format!(
                    "{others} more · {extreme} week {}%{left} {}",
                    self.display.shown(week),
                    terminal_text(name)
                )
            }
            None if self.worth_asking(now) => {
                format!("{others} more accounts · press u to check")
            }
            None => format!("{others} more accounts · none fresh"),
        })
    }

    #[cfg(unix)]
    fn worth_asking(&self, now: SystemTime) -> bool {
        let (Some(chat), Some(live)) = (&self.chat, &self.live) else {
            return false;
        };
        let used = chat.view.login_row().and_then(|row| row.identity());
        let asked = chat
            .view
            .rows
            .iter()
            .enumerate()
            .filter(|(index, row)| {
                chat.view.login != Some(*index)
                    && row.state == State::SignedIn
                    && (used.is_none() || row.identity() != used)
                    && !self.login_rejected(row)
            })
            .map(|(_, row)| live.chat_value(&row.binding, now));
        chat.configured
            && asked
                .into_iter()
                .any(|value| !matches!(value, super::live_usage::Row::Fresh(..)))
    }

    #[cfg(unix)]
    fn week_used(&self, login: &LoginBinding, now: SystemTime) -> Option<u64> {
        use crate::tui::usage_limits::pace::SEVEN_DAY_SECONDS;
        let live = self.live.as_ref()?;
        let super::live_usage::Row::Fresh(value, ..) = live.chat_value(login, now) else {
            return None;
        };
        [value.primary, value.secondary]
            .into_iter()
            .flatten()
            .find(|window| window.window_seconds == SEVEN_DAY_SECONDS)
            .and_then(|window| window.used_percent)
            .map(|used| used.floor() as u64)
    }

    fn chat_refreshing(&self, row: &Row) -> bool {
        #[cfg(unix)]
        if let Some(live) = &self.live {
            return live.chat_refreshing(&row.binding);
        }
        let _ = row;
        false
    }

    pub(super) fn login_rejected(&self, row: &Row) -> bool {
        #[cfg(unix)]
        if let Some(live) = &self.live {
            return live.chat_rejected(row.credential);
        }
        let _ = row;
        false
    }

    #[cfg(unix)]
    pub(super) fn focused_chat_login(&self) -> Option<LoginBinding> {
        let chat = self.chat.as_ref().filter(|_| self.chat_focused())?;
        let row = chat.view.rows.get(chat.focused_index())?;
        Some(row.binding.clone())
    }

    pub(in crate::tui) fn refresh_by_key(&mut self) {
        self.refresh_gemini_card();
        self.clear_chat_result();
        let open = {
            #[cfg(unix)]
            {
                self.live
                    .as_ref()
                    .is_some_and(super::live_usage::LiveUsage::is_open)
            }
            #[cfg(not(unix))]
            {
                false
            }
        };
        if open {
            self.reload_as(true);
        } else {
            self.reload_overview();
        }
    }

    #[cfg(unix)]
    pub(super) fn show_chat_accounts(&mut self, enabled: bool) {
        if cfg!(any(target_os = "macos", target_os = "linux")) && enabled {
            self.chat = Some(Chat::new(self.chat_configured));
            self.reload_chat();
        }
    }

    pub(super) fn chat_loaded(&self) -> bool {
        self.chat
            .as_ref()
            .is_some_and(|chat| chat.checked.is_some())
    }

    pub(super) fn name_login_in_use(&self, mut card: PlanCardData) -> PlanCardData {
        let Some(view) = self
            .chat
            .as_ref()
            .filter(|chat| chat.checked.is_some())
            .map(|chat| &chat.view)
        else {
            return card;
        };
        let name = view.overridden.or(view.selected.as_deref());
        if let Some(name) = name {
            card.title = format!("{} · {}", card.title, terminal_text(name));
        }
        let unusable = if view.failure.is_some() {
            Some("account not usable")
        } else {
            view.login_row()
                .map(|row| row.state)
                .filter(|state| {
                    matches!(state, State::Unsafe | State::NotSignedIn | State::Expired)
                })
                .map(State::label)
        };
        if let Some(text) = unusable {
            card.content = CardContent::Unusable(text.into());
            card.header_right = CardHeaderRight::None;
            card.refresh_source = None;
        } else if view.login_row().is_some_and(|row| self.login_rejected(row))
            && !matches!(
                card.header_right,
                CardHeaderRight::Button {
                    refreshing: true,
                    ..
                }
            )
        {
            card.content = CardContent::Unusable("login rejected".into());
        }
        card
    }

    pub(super) fn keeping_focus<T>(&mut self, apply: impl FnOnce(&mut Self) -> T) -> T {
        let Some(chat) = &self.chat else {
            return apply(self);
        };
        let held = if self.focus < self.names.len() {
            Some(self.names[self.focus].clone())
        } else {
            chat.claude_held.clone()
        };
        let result = apply(self);
        let names_empty = self.names.is_empty();
        let chat_taken = self.chat.as_ref().is_some_and(|chat| chat.focus.is_some());
        match held {
            Some(held) if !names_empty => {
                self.focus = self
                    .names
                    .iter()
                    .position(|name| *name == held)
                    .unwrap_or_else(|| self.selected_index());
                self.forget_claude_row();
            }
            Some(held) => {
                if let Some(chat) = &mut self.chat {
                    chat.claude_held = Some(held);
                }
            }
            None if chat_taken => self.focus = self.names.len(),
            None if self.focus >= self.names.len() && !names_empty => {
                self.focus = self.selected_index();
            }
            None => {}
        }
        result
    }

    fn forget_claude_row(&mut self) {
        if let Some(chat) = &mut self.chat {
            chat.claude_held = None;
        }
    }

    pub(super) fn chat_down(&mut self) -> bool {
        let claude = self.names.len();
        let focused = self.chat_focused();
        let Some(chat) = &mut self.chat else {
            return false;
        };
        if focused {
            chat.claude_held = None;
            let next = chat.focused_index().saturating_add(1);
            chat.focus_index(next.min(chat.view.rows.len().saturating_sub(1)));
        } else if self.focus.saturating_add(1) >= claude && !chat.view.rows.is_empty() {
            self.focus = claude;
            chat.focus_index(0);
        } else {
            return false;
        }
        true
    }

    pub(super) fn chat_up(&mut self) -> bool {
        if !self.chat_focused() {
            return false;
        }
        let claude = self.names.len();
        let Some(chat) = &mut self.chat else {
            return false;
        };
        chat.claude_held = None;
        match chat.focused_index() {
            0 if claude > 0 => self.focus = claude - 1,
            index => chat.focus_index(index.saturating_sub(1)),
        }
        true
    }

    pub(in crate::tui) fn focus_claude(&mut self) {
        if self.chat_focused() {
            self.focus = self.selected_index();
        }
    }

    pub(super) fn selected_index(&self) -> usize {
        self.names
            .iter()
            .position(|name| *name == self.selected)
            .unwrap_or(0)
    }

    pub(super) fn chat_click(&mut self, at: ratatui::layout::Position) {
        let claude = self.names.len();
        let focused = self.chat_focused();
        let Some(chat) = &mut self.chat else {
            return;
        };
        if chat.area.contains(at) {
            chat.claude_held = None;
            if let Some((name, _)) = chat.row_at(at) {
                chat.focus = Some(name.to_owned());
                self.focus = claude;
            } else if !focused {
                chat.focus = chat.home_name().map(str::to_owned);
                self.focus = claude;
            }
        } else if self.selection_border.contains(at) {
            if self.rows.contains(at) {
                let index = self.first + usize::from(at.y - self.rows.y) / self.row_height;
                if index < claude {
                    self.focus = index;
                }
            } else if focused {
                self.focus = self.selected_index();
            }
        }
    }

    pub(super) fn chat_action(
        &self,
        at: ratatui::layout::Position,
    ) -> Option<crate::tui::monitor_selection::Action> {
        use crate::tui::monitor_selection::Action;
        let chat = self.chat.as_ref()?;
        if let Some((name, binding)) = chat.row_at(at) {
            return Some(Action::ChatRow(name.to_owned(), binding.clone()));
        }
        if chat.area.contains(at) && !self.chat_focused() {
            return Some(Action::ChatPane);
        }
        (self.chat_focused() && self.selection_border.contains(at) && !self.rows.contains(at))
            .then_some(Action::ClaudePane)
    }
}

#[cfg(test)]
impl Accounts {
    pub(super) fn use_memory_roster(&mut self) {
        self.test_roster = super::quick::TestRoster::InMemory;
    }

    pub(super) fn open_live(&mut self) {
        #[cfg(unix)]
        {
            let now = std::time::SystemTime::now();
            if let Some(live) = &mut self.live {
                live.open(&self.names, &self.identities, now);
            }
        }
    }

    pub(super) fn expire_chat_check(&mut self) {
        if let Some(chat) = &mut self.chat {
            chat.checked = None;
        }
    }
}

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
mod action_support;
#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
mod action_tests;
#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
mod button_tests;
#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
mod chips_tests;
#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
mod filing_tests;
#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
mod overlay_tests;
#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
mod privacy_tests;
#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
mod readability_tests;
#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
mod sign_in_tests;
#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
mod switcher_review_tests;
#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
mod switcher_rules_tests;
#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
mod switcher_support;
#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
mod switcher_tests;
#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
mod table_tests;
#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
mod test_support;
#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
mod usage_mock;
#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
mod usage_tests;
#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
mod view_tests;
