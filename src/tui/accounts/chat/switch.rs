use super::super::Accounts;
use super::super::picker::{Cells, Outcome, Provider, Section, Stamp, SwitchRow, from_overview};
use super::super::quick::{Chip, target};
use super::actions::{ChatKind, Overlay};
use super::table::account;
use crate::claude_accounts::profile_state::Tone;
use crate::codex_accounts::view::{LoginBinding, SavedSelection, State};
use crate::text::terminal_text;
use crate::tui::overlay::SwitchHelp;
use crate::tui::{DIM, RED, YELLOW};
use std::time::SystemTime;

pub(in crate::tui) enum ChatChip {
    NotUsable,
    Account(Chip),
}

impl Accounts {
    pub(in crate::tui) fn switch_help(&self) -> SwitchHelp {
        let claude = !self.overridden;
        let chat = self.chat_views() && !self.chat_overridden();
        let n = match (claude, chat) {
            (true, true) => Some("switch Claude or ChatGPT account"),
            (true, false) => Some("switch Claude account"),
            (false, true) => Some("switch ChatGPT account"),
            (false, false) => None,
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
                let cells =
                    if usage.label.is_none() && self.login_rejected(row) && row.state.usable() {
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

    pub(in crate::tui::accounts) fn chat_target(&self, after: Option<&str>) -> Option<String> {
        let chat = self.chat.as_ref()?;
        let (_, states) = self.chat_states(self.clock_now());
        let names: Vec<String> = chat.view.rows.iter().map(|row| row.name.clone()).collect();
        let selected = chat.view.selected.as_deref().unwrap_or_default();
        target(&names, &states, selected, after).map(|index| names[index].clone())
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
        if !self.chat_views() || self.chat_overridden() {
            return Provider::Claude;
        }
        if self.overridden {
            return Provider::ChatGpt;
        }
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
        let claude_target = || {
            let states = self.current_states();
            target(&self.names, &states, &self.selected, None).is_some()
        };
        match chat.cmp(&claude) {
            std::cmp::Ordering::Greater => Provider::ChatGpt,
            std::cmp::Ordering::Less => Provider::Claude,
            std::cmp::Ordering::Equal if !claude_target() && self.chat_target(None).is_some() => {
                Provider::ChatGpt
            }
            std::cmp::Ordering::Equal => Provider::Claude,
        }
    }

    pub(in crate::tui::accounts) fn chat_binding(&self, name: &str) -> Option<LoginBinding> {
        let row = self.chat.as_ref()?.view.row(name)?;
        Some(row.binding.clone())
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
            mark: None,
            window: crate::claude_accounts::profile_state::fullest(state),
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

    pub(in crate::tui::accounts) fn use_chat(
        &mut self,
        name: &str,
        usage: bool,
    ) -> Option<Outcome> {
        let drawn = self.picker.take().and_then(|picker| picker.drawn);
        self.clear_chat_result();
        self.reload_chat();
        let stamp = drawn
            .as_ref()
            .and_then(|drawn| drawn.stamp(Provider::ChatGpt, name));
        if let Some(text) = self.stale_row(Provider::ChatGpt, name, stamp.as_ref()) {
            return Some(self.say_stale(Provider::ChatGpt, &text));
        }
        let chat = self.chat.as_ref()?;
        let row = chat.view.row(name)?;
        let binding = match stamp {
            Some(Stamp::ChatGpt(binding)) => binding,
            _ => row.binding.clone(),
        };
        let selection = drawn.map_or_else(|| chat.view.selection.clone(), |drawn| drawn.selection);
        let refusal = self
            .chat_refusal(ChatKind::Use, row)
            .or_else(|| self.busy_label().map(|label| format!("Busy: {label}")));
        if refusal.is_none() && chat.is_selected(row) && selection == chat.view.selection {
            let text = format!("{name} is already selected");
            self.say_chat(Tone::Dim, &text);
            return Some(Outcome {
                text: terminal_text(&text),
                done: true,
            });
        }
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
