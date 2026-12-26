use super::super::Accounts;
use super::super::picker::{Cells, Outcome, Provider, Section, SwitchRow, from_overview};
use super::super::quick::{Chip, fullest, has_room};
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

    pub(in crate::tui::accounts) fn chat_overridden(&self) -> bool {
        self.chat
            .as_ref()
            .is_some_and(|chat| chat.view.overridden.is_some())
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
        let (_, states) = self.chat_states(self.clock_now());
        let selected = chat.view.selected.as_deref();
        let used = rows
            .iter()
            .position(|row| Some(row.name.as_str()) == selected)
            .and_then(|index| states.get(index));
        let fits = |index: usize| {
            self.is_target(&rows[index])
                && states.get(index).is_some_and(|state| has_room(state, used))
        };
        if after.is_none()
            && let Some(index) = states.iter().position(|state| state.suggested)
            && fits(index)
        {
            return Some(rows[index].name.clone());
        }
        let from = after.or(selected);
        let start = rows
            .iter()
            .position(|row| Some(row.name.as_str()) == from)
            .unwrap_or(0);
        (1..=rows.len())
            .map(|step| (start + step) % rows.len())
            .find(|&index| fits(index) && Some(rows[index].name.as_str()) != after)
            .map(|index| rows[index].name.clone())
    }

    pub(in crate::tui::accounts) fn chat_first_focus(&self) -> String {
        self.chat_target(None)
            .or_else(|| {
                let chat = self.chat.as_ref()?;
                chat.home_name().map(str::to_owned)
            })
            .unwrap_or_default()
    }

    pub(in crate::tui::accounts) fn overview_provider(&self) -> Provider {
        let rank = |tone| match tone {
            Tone::Bad => 2,
            Tone::Warn => 1,
            _ => 0,
        };
        let claude = self.chip().map_or(0, |chip| rank(chip.tone));
        let chat = self.chat_chip().map_or(0, |chip| match chip {
            ChatChip::NotUsable => 2,
            ChatChip::Account(chip) => rank(chip.tone),
        });
        let states = self.current_states();
        let claude_target = !self.overridden
            && super::super::quick::switcher_target(&self.names, &states, &self.selected, None)
                .is_some();
        let chat_target = self
            .chat
            .as_ref()
            .is_some_and(|chat| chat.view.overridden.is_none())
            && self.chat_target(None).is_some();
        match (chat > claude && chat_target, claude_target, chat_target) {
            (true, ..) | (false, false, true) => Provider::ChatGpt,
            _ => Provider::Claude,
        }
    }

    pub(in crate::tui::accounts) fn has_account(&self, name: &str) -> bool {
        self.chat
            .as_ref()
            .is_some_and(|chat| chat.view.row(name).is_some())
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

    fn refuse_chat(&mut self, text: String) -> Outcome {
        self.say_chat(Tone::Warn, &text);
        Outcome::refused(terminal_text(&text))
    }

    fn close_switcher_saying(&mut self, text: String) {
        let shown = self.refuse_chat(text).text;
        self.show_overview_message(&shown);
    }

    pub(in crate::tui::accounts) fn report_missing_account(&mut self, name: &str) {
        self.close_switcher_saying(format!("{name} no longer exists"));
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
        self.close_switcher_saying(text);
    }

    pub(in crate::tui::accounts) fn use_chat(
        &mut self,
        name: &str,
        usage: bool,
    ) -> Option<Outcome> {
        let drawn = self.picker.take().and_then(|picker| picker.drawn);
        self.clear_chat_result();
        self.reload_chat();
        let chat = self.chat.as_ref()?;
        let Some(row) = chat.view.row(name) else {
            return Some(self.refuse_chat(format!("{name} no longer exists")));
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
        let done = refusal.map_or_else(
            || {
                let expected = crate::codex_accounts::view::Expected {
                    selection: &selection,
                    binding: &binding,
                };
                crate::codex_accounts::select_expected(name, expected)
            },
            Err,
        );
        match done {
            Ok(text) => {
                self.reload_chat();
                self.say_chat(Tone::Good, &text);
                Some(Outcome {
                    text: terminal_text(&text),
                    done: true,
                })
            }
            Err(refusal) if usage => {
                self.focus_chat_row(name);
                Some(self.refuse_chat(refusal))
            }
            Err(refusal) => Some(self.refuse_chat(from_overview(refusal))),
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
