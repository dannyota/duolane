use super::super::Accounts;
use super::super::picker::{Cells, Drawn, Provider, Section, SwitchRow};
use super::super::quick::{Chip, fullest};
use super::actions::{ChatKind, Overlay};
use super::table::account;
use crate::claude_accounts::profile_state::Tone;
use crate::codex_accounts::view::{LoginBinding, Row, SavedSelection, State};
use crate::text::terminal_text;
use crate::tui::overlay::SwitchHelp;
use crate::tui::{DIM, RED, YELLOW};
use std::time::SystemTime;

pub(in crate::tui) enum ChatChip {
    NotUsable,
    Account(Chip),
}

fn replaced(name: &str, drawn: &LoginBinding, now: &LoginBinding) -> bool {
    if name == "default" {
        !drawn.unchanged(name, now)
    } else {
        drawn != now
    }
}

fn changed_text(name: &str) -> String {
    format!("{name} changed; check it and try again")
}

impl Accounts {
    pub(in crate::tui) fn switch_help(&self) -> SwitchHelp {
        let claude = !self.overridden;
        let chat = self
            .chat
            .as_ref()
            .is_some_and(|chat| chat.view.overridden.is_none());
        let n = match (claude, chat) {
            (true, true) => "switch Claude or ChatGPT account",
            (true, false) => "switch Claude account",
            (false, true) => "switch ChatGPT account",
            (false, false) => "switch account",
        };
        SwitchHelp {
            n,
            tab: claude && chat,
        }
    }

    pub(in crate::tui) fn chat_views(&self) -> bool {
        self.chat.is_some()
    }

    pub(in crate::tui) fn confirming_chat_use(&self) -> bool {
        matches!(&self.controls.chat, Some(Overlay::Confirm(action)) if action.kind == ChatKind::Use)
    }

    pub(in crate::tui::accounts) fn chat_section(&self, now: SystemTime) -> Option<Section> {
        let chat = self.chat.as_ref()?;
        let provider = Provider::ChatGpt;
        if let Some(variable) = chat.view.overridden {
            return Some(Section {
                provider,
                rows: Vec::new(),
                blocked: Some(format!("! unset {variable} and restart duolane serve")),
            });
        }
        let (usages, states) = self.chat_states(now);
        let rows = chat
            .view
            .rows
            .iter()
            .zip(usages)
            .zip(states)
            .map(|((row, usage), state)| {
                let five = state.five_hour.as_ref().map(|view| view.percent);
                let week = state.seven_day.as_ref().map(|view| view.percent);
                let color = match state.status_tone {
                    Tone::Bad => RED,
                    Tone::Warn => YELLOW,
                    _ => DIM,
                };
                let text = |text: String, color, widens| Cells::Text {
                    text,
                    color,
                    widens,
                };
                let cells = if self.login_rejected(row) && row.state.usable() {
                    text(state.status.clone(), RED, true)
                } else if let Some(label) = usage.label {
                    let color = if label.warning { YELLOW } else { DIM };
                    text(label.text, color, true)
                } else if five.is_some() || week.is_some() {
                    Cells::Bars {
                        five,
                        week,
                        empty: "-",
                    }
                } else if row.state == State::SignedIn && usage.seen.is_none() {
                    text("not checked".into(), DIM, true)
                } else {
                    text(state.status.clone(), color, true)
                };
                SwitchRow {
                    name: row.name.clone(),
                    email: account(row),
                    saved: chat.is_selected(row),
                    suggested: state.suggested,
                    tone: state.status_tone,
                    out: row.state == State::NotSignedIn,
                    cells,
                }
            })
            .collect();
        Some(Section {
            provider,
            rows,
            blocked: None,
        })
    }

    fn is_target(&self, row: &Row) -> bool {
        let Some(chat) = &self.chat else {
            return false;
        };
        let selected = chat.view.selected.as_deref();
        let used = selected
            .and_then(|name| chat.view.row(name))
            .and_then(Row::identity);
        !chat.is_selected(row)
            && (used.is_none() || row.identity() != used)
            && row.state.usable()
            && !self.login_rejected(row)
    }

    pub(in crate::tui::accounts) fn chat_target(&self, after: Option<&str>) -> Option<String> {
        let chat = self.chat.as_ref()?;
        let rows = &chat.view.rows;
        if after.is_none() {
            let (_, states) = self.chat_states(self.clock_now());
            let suggested = rows
                .iter()
                .zip(&states)
                .find(|(row, state)| state.suggested && self.is_target(row));
            if let Some((row, _)) = suggested {
                return Some(row.name.clone());
            }
        }
        let from = after.or(chat.view.selected.as_deref());
        let start = rows
            .iter()
            .position(|row| Some(row.name.as_str()) == from)
            .unwrap_or(0);
        (1..=rows.len())
            .map(|step| &rows[(start + step) % rows.len()])
            .find(|row| self.is_target(row) && Some(row.name.as_str()) != after)
            .map(|row| row.name.clone())
    }

    pub(in crate::tui::accounts) fn chat_first_focus(&self) -> String {
        self.chat_target(None)
            .or_else(|| {
                let chat = self.chat.as_ref()?;
                chat.home_name().map(str::to_owned)
            })
            .unwrap_or_default()
    }

    pub(in crate::tui::accounts) fn chat_login_broken(&self, now: SystemTime) -> bool {
        let Some(chat) = &self.chat else {
            return false;
        };
        if chat.view.overridden.is_some() {
            return false;
        }
        let (_, states) = self.chat_states(now);
        chat.view.failure.is_some()
            || chat
                .view
                .login
                .and_then(|index| states.get(index))
                .is_some_and(|state| state.status_tone == Tone::Bad)
    }

    pub(in crate::tui) fn chat_chip(&self) -> Option<ChatChip> {
        let chat = self.chat.as_ref()?;
        if !self.local || chat.view.overridden.is_some() {
            return None;
        }
        if chat.view.failure.is_some() {
            return Some(ChatChip::NotUsable);
        }
        let index = chat.view.login?;
        let (_, states) = self.chat_states(self.clock_now());
        let state = states.get(index)?;
        Some(ChatChip::Account(Chip {
            name: terminal_text(&chat.view.rows.get(index)?.name),
            window: fullest(state),
            tone: state.status_tone,
        }))
    }

    pub(in crate::tui::accounts) fn chat_bindings(&self) -> Vec<(String, LoginBinding)> {
        self.chat
            .iter()
            .flat_map(|chat| &chat.view.rows)
            .map(|row| (row.name.clone(), row.binding.clone()))
            .collect()
    }

    pub(in crate::tui::accounts) fn chat_selection(&self) -> SavedSelection {
        self.chat
            .as_ref()
            .map(|chat| chat.view.selection.clone())
            .unwrap_or_default()
    }

    fn refuse_chat(&mut self, text: String) -> Option<String> {
        self.say_chat(Tone::Warn, &text);
        Some(terminal_text(&text))
    }

    pub(in crate::tui::accounts) fn report_missing_account(&mut self, name: &str) {
        self.refuse_chat(format!("{name} no longer exists"));
    }

    pub(in crate::tui::accounts) fn reconcile_chat_picker(&mut self) {
        let (Some(picker), Some(chat)) = (&self.picker, &self.chat) else {
            return;
        };
        if picker.provider != Provider::ChatGpt {
            return;
        }
        let name = &picker.focus;
        let drawn = picker.drawn.as_ref().and_then(|drawn| drawn.binding(name));
        let text = match chat.view.row(name) {
            None => format!("{name} no longer exists"),
            Some(row) if drawn.is_some_and(|drawn| replaced(name, drawn, &row.binding)) => {
                changed_text(name)
            }
            Some(_) => return,
        };
        self.picker = None;
        self.refuse_chat(text);
    }

    pub(in crate::tui::accounts) fn use_chat(
        &mut self,
        name: &str,
        drawn: Option<Drawn>,
    ) -> Option<String> {
        self.clear_chat_result();
        self.reload_chat();
        let chat = self.chat.as_ref()?;
        let Some(row) = chat.view.row(name) else {
            return self.refuse_chat(format!("{name} no longer exists"));
        };
        let binding = drawn
            .as_ref()
            .and_then(|drawn| drawn.binding(name))
            .unwrap_or(&row.binding)
            .clone();
        let selection = drawn.map_or_else(|| chat.view.selection.clone(), |drawn| drawn.selection);
        let refusal = if replaced(name, &binding, &row.binding) {
            Some(changed_text(name))
        } else {
            self.chat_refusal(ChatKind::Use, row)
                .or_else(|| self.busy_label().map(|label| format!("Busy: {label}")))
        };
        if let Some(refusal) = refusal {
            return self.refuse_chat(refusal);
        }
        let expected = crate::codex_accounts::view::Expected {
            selection: &selection,
            binding: &binding,
        };
        match crate::codex_accounts::select_expected(name, expected) {
            Ok(done) => {
                self.reload_chat();
                self.say_chat(Tone::Good, &done);
                None
            }
            Err(refusal) => self.refuse_chat(refusal),
        }
    }

    pub(in crate::tui::accounts) fn focus_chat_row(&mut self, name: &str) {
        let claude = self.names.len();
        if let Some(chat) = &mut self.chat {
            chat.claude_held = None;
            chat.focus = Some(name.to_owned());
            self.focus = claude;
        }
    }

    pub(in crate::tui::accounts) fn focus_chat_table(&mut self) {
        if !self.chat_focused()
            && let Some(name) = self
                .chat
                .as_ref()
                .and_then(|chat| chat.home_name().map(str::to_owned))
        {
            self.focus_chat_row(&name);
        }
    }
}
