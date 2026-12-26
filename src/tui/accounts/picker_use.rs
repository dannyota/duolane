use super::{Provider, signed_out};
use crate::claude_accounts::profile_state::Tone;
use crate::codex_accounts::view::{LoginBinding, SavedSelection};
use crate::text::terminal_text;
use crate::tui::accounts::Accounts;

const PRESS_L: &str = "press l on it";

pub(in crate::tui::accounts) fn from_overview(text: String) -> String {
    match text.strip_suffix(PRESS_L) {
        Some(start) => {
            let start = start.replacen("rejected the login of ", "rejected ", 1);
            format!("{start}press n, move to it, press L")
        }
        None => text,
    }
}

#[derive(Clone)]
pub(in crate::tui) enum Stamp {
    Claude(Option<String>),
    ChatGpt(LoginBinding),
}

impl Stamp {
    fn replaced(&self, name: &str, now: &Self) -> bool {
        match (self, now) {
            (Self::Claude(before), Self::Claude(now)) => before != now,
            (Self::ChatGpt(before), Self::ChatGpt(now)) if name == "default" => {
                !before.unchanged(name, now)
            }
            (Self::ChatGpt(before), Self::ChatGpt(now)) => before != now,
            _ => true,
        }
    }
}

#[derive(Clone)]
pub(in crate::tui::accounts) struct Drawn {
    pub(super) rows: Vec<(Provider, String, Stamp)>,
    pub(in crate::tui::accounts) saved: String,
    pub(in crate::tui::accounts) selection: SavedSelection,
}

impl Drawn {
    pub(in crate::tui::accounts) fn stamp(&self, provider: Provider, name: &str) -> Option<Stamp> {
        self.rows
            .iter()
            .find(|(of, row, _)| *of == provider && row == name)
            .map(|(_, _, stamp)| stamp.clone())
    }
}

pub(in crate::tui) struct Outcome {
    pub(in crate::tui) text: String,
    pub(in crate::tui) done: bool,
}

impl Outcome {
    pub(in crate::tui::accounts) fn refused(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            done: false,
        }
    }
}

impl Accounts {
    pub(super) fn drawn_now(&self) -> Drawn {
        let claude = self.names.iter().map(|name| {
            let identity = self.identities.get(name).cloned();
            (Provider::Claude, name.clone(), Stamp::Claude(identity))
        });
        let chat = self
            .chat_bindings()
            .into_iter()
            .map(|(name, binding)| (Provider::ChatGpt, name, Stamp::ChatGpt(binding)));
        Drawn {
            rows: claude.chain(chat).collect(),
            saved: self.selected.clone(),
            selection: self.chat_selection(),
        }
    }

    fn stamp_now(&self, provider: Provider, name: &str) -> Option<Stamp> {
        match provider {
            Provider::Claude => self
                .names
                .iter()
                .any(|known| known == name)
                .then(|| Stamp::Claude(self.identities.get(name).cloned())),
            Provider::ChatGpt => self.chat_binding(name).map(Stamp::ChatGpt),
        }
    }

    fn unloaded(&mut self) -> Option<String> {
        let loaded = self.load_roster(false, super::super::quick::StatusPolicy::PreserveUnread);
        (!loaded).then(|| super::super::UNLOADED.to_owned())
    }

    pub(in crate::tui::accounts) fn replaced_since_asked(
        &mut self,
        name: &str,
        identity: Option<String>,
    ) -> Option<String> {
        let asked = identity.map(|identity| Stamp::Claude(Some(identity)));
        self.unloaded()
            .or_else(|| self.stale_row(Provider::Claude, name, asked.as_ref()))
    }

    pub(in crate::tui::accounts) fn stale_row(
        &self,
        provider: Provider,
        name: &str,
        drawn: Option<&Stamp>,
    ) -> Option<String> {
        let Some(now) = self.stamp_now(provider, name) else {
            return Some(format!("{name} no longer exists"));
        };
        drawn
            .filter(|before| before.replaced(name, &now))
            .map(|_| format!("{name} changed; check it and try again"))
    }

    pub(in crate::tui::accounts) fn say_stale(
        &mut self,
        provider: Provider,
        text: &str,
    ) -> Outcome {
        let text = terminal_text(text);
        match provider {
            Provider::Claude => {
                self.display_notice = None;
                self.controls.clear_message();
                self.status = text.clone();
                self.plain_selection_status = false;
                self.keep_status = true;
            }
            Provider::ChatGpt => self.say_chat(Tone::Warn, &text),
        }
        self.show_overview_message(&text);
        Outcome::refused(text)
    }

    pub(in crate::tui::accounts) fn report_missing(&mut self, provider: Provider, name: &str) {
        self.say_stale(provider, &format!("{name} no longer exists"));
    }

    pub(in crate::tui::accounts) fn drop_switcher(&mut self) {
        if self.picker.take().is_some() {
            self.show_overview_message("Unable to load local profiles");
        }
    }

    pub(in crate::tui::accounts) fn reconcile_picker(&mut self) {
        let Some(picker) = &self.picker else {
            return;
        };
        let (provider, focus) = (picker.provider, picker.focus.clone());
        let overridden = match provider {
            Provider::Claude => self.overridden,
            Provider::ChatGpt => self.chat_overridden(),
        };
        if overridden || self.overridden && !self.chat_views() {
            self.picker = None;
            return;
        }
        if focus.is_empty() {
            return;
        }
        let drawn = picker
            .drawn
            .as_ref()
            .and_then(|drawn| drawn.stamp(provider, &focus));
        if let Some(text) = self.stale_row(provider, &focus, drawn.as_ref()) {
            self.picker = None;
            self.say_stale(provider, &text);
        }
    }

    pub(in crate::tui::accounts) fn show_override(&mut self, provider: Provider) -> bool {
        match provider {
            Provider::Claude if self.overridden => {
                if self.session_switch.in_place.is_none() {
                    self.pending = None;
                    self.confirmation_visible = false;
                }
                self.controls
                    .say(Tone::Warn, "CLAUDE_CONFIG_DIR overrides selection".into());
            }
            Provider::ChatGpt if self.chat_overridden() => self.clear_chat_result(),
            _ => return false,
        }
        true
    }

    pub(in crate::tui) fn login_row(
        &mut self,
        provider: Provider,
        name: &str,
        drawn: Option<Stamp>,
    ) {
        let unloaded = self.unloaded();
        if let Some(text) = unloaded
            .filter(|_| provider == Provider::Claude)
            .or_else(|| self.stale_row(provider, name, drawn.as_ref()))
        {
            self.say_stale(provider, &text);
            return;
        }
        match provider {
            Provider::Claude => self.login_named(name),
            Provider::ChatGpt => {
                self.focus_chat_row(name);
                self.action_key('l');
            }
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
        let drawn = self.picker.take().and_then(|picker| picker.drawn);
        if let Some(text) = self.unloaded() {
            return Some(self.say_stale(Provider::Claude, &text));
        }
        let stamp = drawn
            .as_ref()
            .and_then(|drawn| drawn.stamp(Provider::Claude, name));
        if let Some(text) = self.stale_row(Provider::Claude, name, stamp.as_ref()) {
            return Some(self.say_stale(Provider::Claude, &text));
        }
        let index = self.names.iter().position(|candidate| candidate == name);
        if index.is_some_and(|index| signed_out(self.current_states().get(index))) {
            let mut text = format!("{name} is not signed in; {PRESS_L}");
            if usage {
                self.focus_row(Provider::Claude, name);
            } else {
                text = from_overview(text);
            }
            let text = terminal_text(&text);
            self.say(Tone::Warn, text.clone());
            return Some(Outcome::refused(text));
        }
        let expected = drawn.map_or_else(|| self.selected.clone(), |drawn| drawn.saved);
        if name == self.selected && expected == self.selected {
            self.display_notice = None;
            self.controls.clear_message();
            self.on_selection_saved(name);
            self.status = format!("{name} is already selected");
            self.plain_selection_status = true;
            self.keep_status = true;
            return Some(Outcome {
                text: self.status.clone(),
                done: true,
            });
        }
        let identity = match stamp {
            Some(Stamp::Claude(identity)) => identity,
            _ => None,
        };
        let done = self.save_choice(name, &expected, |name, expected| {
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
        })?;
        Some(Outcome {
            text: self.status.clone(),
            done,
        })
    }

    #[cfg(test)]
    pub(in crate::tui::accounts) fn use_focused_with(
        &mut self,
        name: &str,
        save: impl FnOnce(&str, &str) -> Result<(), ()>,
    ) -> Option<bool> {
        let expected = self
            .picker
            .take()
            .and_then(|picker| picker.drawn)
            .map_or_else(|| self.selected.clone(), |drawn| drawn.saved);
        self.save_choice(name, &expected, save)
    }

    fn save_choice(
        &mut self,
        name: &str,
        expected: &str,
        save: impl FnOnce(&str, &str) -> Result<(), ()>,
    ) -> Option<bool> {
        if !self.names.iter().any(|candidate| candidate == name) {
            self.report_missing(Provider::Claude, name);
            return None;
        }
        self.display_notice = None;
        self.controls.clear_message();
        self.keep_status = true;
        let saved = save(name, expected).is_ok();
        if saved {
            self.status = format!("{name} saved for the next launch");
            self.plain_selection_status = true;
            let previous = std::mem::replace(&mut self.selected, name.to_owned());
            self.on_selection_saved(&previous);
        } else {
            self.status = super::super::SELECTION_REFUSED.into();
            self.plain_selection_status = false;
        }
        Some(saved)
    }
}
