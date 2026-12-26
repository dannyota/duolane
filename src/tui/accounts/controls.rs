use super::Accounts;
use super::chat::actions::{ChatAction, Overlay};
use crate::claude_accounts::profile_state::Tone;
use crate::tui::actions::{self, Finished};
use crossterm::event::KeyCode;

mod action;
mod draw;
mod name_entry;

pub(in crate::tui) use action::{Action, Kind};
pub(super) use action::{Handoff, outcome};
pub(super) use draw::{RESULT_MARK, popup, result_line};
pub(super) use name_entry::{Typed, name_refusal, type_name};

const CHECKING: &str = "Checking account details; wait a moment and retry";

#[derive(Default)]
pub(super) struct Controls {
    input: Option<String>,
    pending: Option<Action>,
    pub(super) chat: Option<Overlay>,
    visible: bool,
    drawn: Option<String>,
    flooded: bool,
    pub(super) passing: Option<String>,
    runner: actions::Runner,
    handoff: Option<Handoff>,
    message: String,
    tone: Tone,
    buttons: Vec<(ratatui::layout::Rect, KeyCode)>,
}

impl Controls {
    pub(super) fn active(&self) -> bool {
        self.input.is_some() || self.pending.is_some() || self.chat.is_some()
    }

    pub(super) fn busy(&self) -> bool {
        self.runner.running().is_some() || self.handoff.is_some()
    }

    pub(super) fn has_message(&self) -> bool {
        !self.message.is_empty()
    }

    pub(super) fn running_label(&self) -> Option<String> {
        self.runner
            .running()
            .map(str::to_owned)
            .or_else(|| self.handoff.as_ref().map(Handoff::label))
    }

    pub(super) fn visible(&self) -> bool {
        (self.pending.is_some() || matches!(self.chat, Some(Overlay::Confirm(_)))) && self.visible
    }

    fn confirmation(&self) -> Option<String> {
        match (&self.pending, &self.chat) {
            _ if !self.visible() => None,
            (Some(action), _) => Some(action.label()),
            (None, Some(Overlay::Confirm(action))) => Some(action.label()),
            _ => None,
        }
    }

    pub(super) fn take_chat_confirmation(&mut self) -> Option<ChatAction> {
        if !std::mem::take(&mut self.visible) {
            return None;
        }
        match self.chat.take() {
            Some(Overlay::Confirm(action)) => Some(*action),
            other => {
                self.chat = other;
                None
            }
        }
    }

    pub(super) fn queue(&mut self, handoff: Handoff) {
        self.handoff = Some(handoff);
    }

    pub(super) fn cancel(&mut self) {
        self.input = None;
        self.pending = None;
        self.chat = None;
        self.visible = false;
    }

    pub(super) fn clear_message(&mut self) {
        self.message.clear();
    }

    #[cfg(unix)]
    pub(super) fn clear_success_message(&mut self) {
        if self.tone == Tone::Good {
            self.message.clear();
        }
    }

    pub(in crate::tui::accounts) fn say(&mut self, tone: Tone, message: String) {
        self.tone = tone;
        self.message = message;
    }

    fn fitted_message(&self, width: usize) -> &str {
        let room = width.saturating_sub(RESULT_MARK);
        if self.tone != Tone::Bad || crate::tui::cells::display_width(&self.message) <= room {
            return &self.message;
        }
        let reason = self.message.split_once(": ").map(|(_, reason)| reason);
        reason.unwrap_or(&self.message)
    }

    pub(super) fn clear_buttons(&mut self) {
        self.buttons.clear();
    }

    pub(super) fn button_at(&self, at: ratatui::layout::Position) -> Option<KeyCode> {
        self.buttons
            .iter()
            .find(|(rect, _)| rect.contains(at))
            .map(|(_, key)| *key)
    }

    #[cfg(test)]
    pub(super) fn message(&self) -> Option<String> {
        match self.runner.running() {
            Some(label) => Some(format!("Running: {label}")),
            None => (!self.message.is_empty()).then(|| self.message.clone()),
        }
    }
}

fn local_roster() -> Option<(Vec<String>, String)> {
    #[cfg(unix)]
    {
        crate::claude_accounts::monitor_roster()
            .ok()
            .map(|roster| (roster.names, roster.selected))
    }
    #[cfg(not(unix))]
    {
        None
    }
}

impl Accounts {
    pub(in crate::tui) fn close_flooded_question(&mut self) {
        const CLOSED: &str = "Confirmation closed: keys kept arriving; nothing ran";
        let chat = self.controls.chat.is_some();
        self.cancel();
        if chat {
            self.say_chat(Tone::Warn, CLOSED);
        } else {
            self.say(Tone::Warn, CLOSED.into());
        }
    }

    pub(in crate::tui) fn input_flooded(&self) -> bool {
        self.controls.flooded
    }

    pub(in crate::tui) fn set_input_flooded(&mut self, flooded: bool) {
        self.controls.flooded = flooded;
    }

    pub(in crate::tui) fn forget_question(&mut self) {
        self.controls.drawn = None;
    }

    pub(in crate::tui) fn question_first_drawn(&mut self, quitting: bool, covered: bool) -> bool {
        let selection = self.pending.as_ref().filter(|_| self.confirmation_visible);
        let shown = if quitting {
            Some("Quit".to_owned())
        } else if covered {
            None
        } else {
            selection
                .map(|(name, ..)| format!("Select {name}"))
                .or_else(|| self.controls.confirmation())
        };
        let first = shown.is_some() && shown != self.controls.drawn;
        self.controls.drawn = shown;
        first
    }

    pub(super) fn say(&mut self, tone: Tone, message: String) {
        self.display_notice = None;
        self.controls.say(tone, message);
    }

    pub(in crate::tui) fn typing(&self) -> bool {
        self.controls.input.is_some() || matches!(self.controls.chat, Some(Overlay::Name(_)))
    }

    pub(in crate::tui) fn type_key(&mut self, code: KeyCode) {
        let Some(input) = &mut self.controls.input else {
            return self.type_chat_name(code);
        };
        match type_name(input, code) {
            Typed::Edited => self.controls.message.clear(),
            Typed::Cancelled => self.controls.cancel(),
            Typed::Entered(name) => {
                if let Some(refusal) = name_refusal(&name, self.names.contains(&name)) {
                    self.controls.say(Tone::Warn, refusal);
                } else {
                    self.controls.message.clear();
                    self.controls.input = None;
                    self.controls.pending = Some(Action {
                        kind: Kind::Add,
                        name,
                        account: None,
                        identity: None,
                        recorded: String::new(),
                    });
                }
            }
            Typed::Ignored => {}
        }
    }

    pub(in crate::tui) fn action_key(&mut self, key: char) {
        if !self.local || self.confirming() || self.reminder_open() {
            return;
        }
        if self.chat_focused() {
            return self.chat_key(key);
        }
        if let Some(label) = self.busy_label() {
            let busy = format!("Busy: {label}");
            self.say(Tone::Warn, busy);
            return;
        }
        if key == 'a' {
            self.controls.message.clear();
            self.controls.input = Some(String::new());
            return;
        }
        let Some(name) = self.names.get(self.focus).cloned() else {
            return;
        };
        let kind = match key {
            'l' => Kind::Login,
            'd' => Kind::Remove,
            's' => Kind::Switch,
            _ => return,
        };
        let refusal = match kind {
            Kind::Remove if name == "default" => {
                Some("default is managed by Claude Code".to_owned())
            }
            Kind::Switch if self.overridden => {
                Some("CLAUDE_CONFIG_DIR overrides selection".to_owned())
            }
            Kind::Switch if name == self.selected => Some(format!("{name} is already selected")),
            _ => None,
        };
        if let Some(refusal) = refusal {
            self.say(Tone::Warn, refusal);
            return;
        }
        let identity = self.identities.get(&name).cloned();
        let recorded = self.details.recorded_login(&name, identity.as_ref());
        if kind != Kind::Switch && recorded.is_none() {
            let refusal = if identity.is_some() {
                self.details.request(!self.details.checking());
                CHECKING.to_owned()
            } else {
                let command = if kind == Kind::Remove {
                    "remove"
                } else {
                    "login"
                };
                format!("{name}: identity unknown; run duolane accounts {command} {name}")
            };
            self.say(Tone::Warn, refusal);
            return;
        }
        let (recorded, newest) = recorded.unwrap_or_default();
        self.controls.message.clear();
        let seconds = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let account = self
            .details
            .roster(&self.names, &self.identities)
            .states(&self.limits, seconds)
            .into_iter()
            .nth(self.focus)
            .and_then(|state| state.account)
            .map(|account| match kind {
                Kind::Login | Kind::Remove if !newest => format!("last seen: {account}"),
                _ => account,
            });
        self.controls.pending = Some(Action {
            kind,
            identity,
            recorded,
            name,
            account,
        });
    }

    pub(super) fn confirm_action(&mut self) {
        if self.controls.chat.is_some() {
            return self.confirm_chat();
        }
        self.confirm_action_with(local_roster(), |args, cancel| match actions::program() {
            Ok(program) => actions::capture(&program, &args, actions::CAPTURE_TIMEOUT, &cancel),
            Err(error) => Finished {
                ok: false,
                warned: false,
                summary: format!("could not start: {}", error.kind()),
            },
        });
    }

    pub(super) fn confirm_action_with(
        &mut self,
        roster: Option<(Vec<String>, String)>,
        capture: impl FnOnce(Vec<String>, std::sync::Arc<std::sync::atomic::AtomicBool>) -> Finished
        + Send
        + 'static,
    ) {
        if !self.controls.visible() {
            return;
        }
        let Some(action) = self.controls.pending.take() else {
            return;
        };
        self.controls.visible = false;
        let name = &action.name;
        let refusal = match (&roster, action.kind) {
            (None, _) => Some("Could not read the profiles".to_owned()),
            (Some((names, _)), Kind::Add) if names.contains(name) => {
                Some(format!("{name} already exists"))
            }
            (Some(_), Kind::Add) => None,
            (Some((names, _)), _) if !names.contains(name) => {
                Some(format!("{name} is no longer registered"))
            }
            (Some((_, selected)), Kind::Switch) if selected == name => {
                Some(format!("{name} is already selected"))
            }
            _ => None,
        };
        if let Some(refusal) = refusal {
            self.say(Tone::Warn, format!("{refusal}; nothing ran"));
            self.enter();
            return;
        }
        let target = action.name.clone();
        self.stop_live_usage_for_profile(&target);
        self.set_live_blocked_profile(Some(&target));
        if action.kind.handoff() {
            self.controls.queue(Handoff::Claude(action));
            return;
        }
        let args = action.args();
        if !self
            .controls
            .runner
            .start(action.label(), move |cancel| capture(args, cancel))
        {
            self.set_live_blocked_profile(None);
            self.say(Tone::Bad, format!("{}: could not start", action.label()));
        }
    }

    pub(in crate::tui) fn stop_action(&mut self) {
        self.stop_session_switch();
        self.controls.handoff = None;
        self.controls.runner.stop();
        self.set_live_blocked_profile(None);
    }

    pub(in crate::tui) fn take_handoff(&mut self) -> Option<Handoff> {
        self.controls.handoff.take()
    }

    pub(in crate::tui) fn handoff_pending(&self) -> bool {
        self.controls.handoff.is_some()
    }

    pub(super) fn handoff_mode(&self) -> actions::HandoffMode {
        let handoff = self.controls.handoff.as_ref();
        handoff.map(Handoff::mode).unwrap_or_default()
    }

    pub(in crate::tui) fn run_handoff(
        &mut self,
        terminal: &mut ratatui::Terminal<ratatui::backend::CrosstermBackend<std::io::Stdout>>,
        signal: &std::sync::atomic::AtomicBool,
    ) -> std::io::Result<bool> {
        let mode = self.handoff_mode();
        let mut interrupted = false;
        self.run_handoff_with(|label, args| {
            let (finished, stop) = actions::run_handoff(terminal, label, args, mode, signal)?;
            interrupted = stop;
            Ok(finished)
        })?;
        Ok(interrupted)
    }

    pub(in crate::tui) fn run_handoff_with(
        &mut self,
        run: impl FnOnce(&str, &[String]) -> std::io::Result<Finished>,
    ) -> std::io::Result<()> {
        if let Some(handoff) = self.take_handoff() {
            self.pause_live_usage();
            let finished = run(&handoff.label(), &handoff.args())?;
            match &handoff {
                Handoff::Claude(action) => self.finish_after_handoff(action, &finished),
                Handoff::ChatGpt(action) => self.finish_chat_handoff(action, &finished),
            }
        }
        Ok(())
    }

    fn finish_after_handoff(&mut self, action: &Action, finished: &Finished) {
        self.controls.clear_message();
        self.load_roster(true, super::quick::StatusPolicy::Clear);
        self.refresh_limits();
        self.refresh_used();
        if finished.ok && matches!(action.kind, Kind::Login | Kind::Add) {
            self.ask_signed_in_profile(&action.name);
        }
        self.resume_live_usage();
        if self.local {
            self.request_open_view_details();
        }
        if self.keep_status {
            self.status.clear();
            self.plain_selection_status = false;
            self.keep_status = false;
        }
        let (tone, text) = outcome(&action.label(), finished);
        self.say(tone, text);
    }

    pub(in crate::tui) fn finish(&mut self, label: &str, finished: &Finished) {
        self.reload();
        if self.keep_status {
            self.status.clear();
            self.plain_selection_status = false;
            self.keep_status = false;
        }
        let (tone, text) = outcome(label, finished);
        self.say(tone, text);
    }

    #[cfg(test)]
    pub(super) fn note_line(
        &self,
        focused: Option<&crate::tui::profile_table::Row<'_>>,
    ) -> ratatui::text::Line<'static> {
        self.note_line_at(
            focused,
            usize::MAX,
            self.clock_now(),
            &jiff::tz::TimeZone::system(),
            None,
        )
    }

    pub(super) fn note_line_at(
        &self,
        focused: Option<&crate::tui::profile_table::Row<'_>>,
        width: usize,
        now: std::time::SystemTime,
        zone: &jiff::tz::TimeZone,
        snapshot: Option<&crate::monitor::snapshot::MonitorSnapshot>,
    ) -> ratatui::text::Line<'static> {
        use ratatui::style::Style;
        use ratatui::text::Line;
        if let Some(label) = self.controls.runner.running() {
            return Line::from(format!(" … Running: {label}"))
                .style(Style::default().fg(crate::tui::TEAL));
        }
        if let Some(label) = self.session_switch_busy_label() {
            return Line::from(format!(" … {label}…")).style(Style::default().fg(crate::tui::TEAL));
        }
        if let Some(notice) = &self.display_notice {
            return Line::from(format!(" ! {notice}"))
                .style(Style::default().fg(crate::tui::YELLOW));
        }
        if !self.controls.message.is_empty() {
            return result_line(self.controls.tone, self.controls.fitted_message(width));
        }
        if !self.status.is_empty() {
            return Line::from(format!(" {}", self.status))
                .style(Style::default().fg(crate::tui::DIM_WHITE));
        }
        if let Some((_, line)) = self.render_limit_notice(width, now, zone) {
            return line;
        }
        #[cfg(unix)]
        if let Some(snapshot) = snapshot
            && let Some(line) = self.render_session_reminder_banner(snapshot, width, now)
        {
            return line;
        }
        #[cfg(not(unix))]
        let _ = snapshot;
        if self.overridden {
            return Line::from(" ! CLAUDE_CONFIG_DIR overrides selection")
                .style(Style::default().fg(crate::tui::YELLOW));
        }
        match focused {
            Some(row) => crate::tui::profile_table::summary(row, &self.details.summary()),
            None => Line::from(format!(" {}", self.details.summary()))
                .style(Style::default().fg(crate::tui::DIM)),
        }
    }

    pub(super) fn render_buttons(
        &mut self,
        frame: &mut ratatui::Frame<'_>,
        area: ratatui::layout::Rect,
    ) {
        let name = self.names.get(self.focus);
        let named = name.is_some_and(|name| name != "default");
        let read = name.is_some_and(|name| {
            let identity = self.identities.get(name);
            self.details.recorded_login(name, identity).is_some()
        });
        let other = name.is_some_and(|name| *name != self.selected) && !self.overridden;
        let buttons = [
            ("Enter", " Use", KeyCode::Enter, other),
            ("L", " Sign in", KeyCode::Char('l'), read),
            ("D", " Remove", KeyCode::Char('d'), named && read),
            ("S", " Switch", KeyCode::Char('s'), other),
            ("A", " Add", KeyCode::Char('a'), true),
            ("R", " Refresh", KeyCode::Char('r'), true),
        ];
        self.controls.draw_buttons(frame, area, &buttons);
    }

    pub(super) fn poll_action(&mut self) {
        if let Some((label, finished)) = self.controls.runner.poll() {
            self.set_live_blocked_profile(None);
            self.finish(&label, &finished);
        }
    }

    pub(in crate::tui) fn render_action(
        &mut self,
        frame: &mut ratatui::Frame<'_>,
        area: ratatui::layout::Rect,
    ) {
        self.controls.visible = self.render_chat_overlay(frame, area);
        let lines: Vec<String> = if let Some(input) = &self.controls.input {
            vec![
                "New profile name".into(),
                format!("> {input}_"),
                self.controls.message.clone(),
                "Enter next  Esc cancel".into(),
            ]
        } else if let Some(action) = &self.controls.pending {
            vec![
                action.kind.title().into(),
                action.name.clone(),
                action.account.clone().unwrap_or_default(),
                match action.kind {
                    Kind::Switch => std::env::current_dir()
                        .map(|dir| actions::clean(format!("in {}", dir.display()).as_bytes()))
                        .unwrap_or_default(),
                    Kind::Remove => "Shared project folders stay in place".into(),
                    Kind::Add | Kind::Login => "Opens the Claude sign-in in this terminal".into(),
                },
                "Enter confirm  Esc cancel".into(),
            ]
        } else {
            return;
        };
        let name = self.controls.pending.as_ref().map(|action| &*action.name);
        self.controls.visible = popup(frame, area, &lines, name);
    }
}

#[cfg(test)]
#[path = "controls_tests.rs"]
mod tests;
