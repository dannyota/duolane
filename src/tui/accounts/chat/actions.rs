use super::super::Accounts;
use super::super::controls::{Handoff, Typed, name_refusal, outcome, type_name};
use crate::claude_accounts::profile_state::Tone;
use crate::codex_accounts::view::{
    ACCOUNT_CHANGED, DEFAULT_LOGIN, DEFAULT_REMOVE, Expected, LIST_STEP, LoginBinding,
    OVERRIDE_ROW, Row, SavedSelection, State, login_fix, override_sentence, use_refusal,
};
use crate::text::terminal_text;
use crate::tui::actions::Finished;
use crossterm::event::KeyCode;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::tui::accounts) enum ChatKind {
    Use,
    Add,
    Login,
    Remove,
}

pub(in crate::tui) struct ChatAction {
    pub(in crate::tui::accounts) kind: ChatKind,
    pub(super) name: String,
    pub(super) login: LoginBinding,
    pub(super) recorded: String,
    pub(super) selection: SavedSelection,
    pub(super) title: &'static str,
    pub(super) details: Vec<String>,
}

impl ChatAction {
    pub(in crate::tui::accounts) fn label(&self) -> String {
        let verb = match self.kind {
            ChatKind::Use => "Use",
            ChatKind::Add => "Add",
            ChatKind::Login => "Sign in to",
            ChatKind::Remove => "Remove",
        };
        format!("{verb} ChatGPT {}", self.name)
    }

    pub(in crate::tui::accounts) fn args(&self) -> Vec<String> {
        let command = match self.kind {
            ChatKind::Use => "use",
            ChatKind::Add | ChatKind::Login => "login",
            ChatKind::Remove => "remove",
        };
        let mut args = ["codex", "accounts", command, &self.name]
            .map(str::to_owned)
            .to_vec();
        if self.kind == ChatKind::Remove {
            args.push("--yes".into());
        }
        match self.kind {
            ChatKind::Use => {}
            ChatKind::Add => args.push("--expect-absent".into()),
            ChatKind::Login | ChatKind::Remove => args.extend([
                "--expect".into(),
                self.login
                    .command_identity()
                    .unwrap_or_else(|| "unknown".into()),
                "--expect-login".into(),
                self.recorded.clone(),
            ]),
        }
        args
    }
}

pub(in crate::tui::accounts) enum Overlay {
    Name(String),
    Confirm(Box<ChatAction>),
}

const HINT_NAME: usize = 16;

fn rejected_text(name: &str) -> String {
    format!("ChatGPT rejected the login of {name}; {}", login_fix(name))
}

impl Accounts {
    pub(in crate::tui::accounts) fn say_chat(&mut self, tone: Tone, text: &str) {
        if let Some(chat) = &mut self.chat {
            chat.result = Some((tone, terminal_text(text)));
        }
    }

    fn chat_busy(&mut self) -> bool {
        let Some(label) = self.busy_label() else {
            return false;
        };
        self.say_chat(Tone::Warn, &format!("Busy: {label}"));
        true
    }

    pub(super) fn chat_refusal(&self, kind: ChatKind, row: &Row) -> Option<String> {
        let view = &self.chat.as_ref()?.view;
        let name = &row.name;
        if let Some(variable) = view.overridden
            && (kind == ChatKind::Use || name == OVERRIDE_ROW)
        {
            return Some(override_sentence(variable));
        }
        let unknown = name != "default" && row.binding.command_identity().is_none();
        let unidentified = || format!("{name}: home identity unknown; {LIST_STEP}");
        match kind {
            ChatKind::Login if name == "default" => Some(DEFAULT_LOGIN.into()),
            ChatKind::Remove if name == "default" => Some(DEFAULT_REMOVE.into()),
            ChatKind::Use => use_refusal(name, row.state)
                .or_else(|| self.login_rejected(row).then(|| rejected_text(name)))
                .or_else(|| unknown.then(unidentified)),
            ChatKind::Login | ChatKind::Remove => unknown.then(unidentified),
            ChatKind::Add => None,
        }
    }

    pub(in crate::tui::accounts) fn chat_key(&mut self, key: char) {
        match key {
            'a' if !self.chat_busy() => {
                self.clear_chat_result();
                self.controls.chat = Some(Overlay::Name(String::new()));
            }
            'l' => self.open_chat_confirmation(ChatKind::Login),
            'd' => self.open_chat_confirmation(ChatKind::Remove),
            's' if !self.chat_busy() => self.explain_switch(),
            _ => {}
        }
    }

    fn explain_switch(&mut self) {
        let Some(chat) = &self.chat else { return };
        let Some(row) = chat.view.rows.get(chat.focused_index()) else {
            return;
        };
        let name = &row.name;
        let text = self.chat_refusal(ChatKind::Use, row).unwrap_or_else(|| {
            if chat.is_selected(row) {
                format!("{name} is already selected")
            } else {
                let name = crate::tui::cells::ellipsize(name, HINT_NAME);
                format!("Enter uses {name} from the next Codex request, open sessions too")
            }
        });
        self.say_chat(Tone::Warn, &text);
    }

    pub(in crate::tui::accounts) fn open_chat_confirmation(&mut self, kind: ChatKind) {
        if self.chat_busy() {
            return;
        }
        let Some(chat) = &self.chat else { return };
        let index = chat.focused_index();
        let Some(row) = chat.view.rows.get(index) else {
            return;
        };
        if let Some(refusal) = self.chat_refusal(kind, row) {
            self.say_chat(Tone::Warn, &refusal);
            return;
        }
        if kind == ChatKind::Use && chat.is_selected(row) {
            return;
        }
        let action = ChatAction {
            kind,
            name: row.name.clone(),
            login: row.binding.clone(),
            recorded: row.recorded_login(),
            selection: chat.view.selection.clone(),
            title: kind.title(row.state),
            details: self.confirmation_details(kind, index),
        };
        self.clear_chat_result();
        self.controls.chat = Some(Overlay::Confirm(Box::new(action)));
    }

    pub(in crate::tui::accounts) fn type_chat_name(&mut self, code: KeyCode) {
        let Some(Overlay::Name(input)) = &mut self.controls.chat else {
            return;
        };
        match type_name(input, code) {
            Typed::Edited => self.clear_chat_result(),
            Typed::Cancelled => self.controls.cancel(),
            Typed::Entered(name) => {
                let view = self.chat.as_ref().map(|chat| &chat.view);
                let listed = view.is_some_and(|view| view.row(&name).is_some());
                if let Some(refusal) = name_refusal(&name, listed) {
                    self.say_chat(Tone::Warn, &refusal);
                    return;
                }
                let details = self.confirmation_details(ChatKind::Add, usize::MAX);
                self.clear_chat_result();
                self.controls.chat = Some(Overlay::Confirm(Box::new(ChatAction {
                    kind: ChatKind::Add,
                    name,
                    login: Default::default(),
                    recorded: Default::default(),
                    selection: Default::default(),
                    title: ChatKind::Add.title(State::NotSignedIn),
                    details,
                })));
            }
            Typed::Ignored => {}
        }
    }

    fn confirmed_refusal(&self, action: &ChatAction) -> Option<String> {
        let view = &self.chat.as_ref()?.view;
        let name = &action.name;
        let row = view.row(name);
        if action.kind == ChatKind::Use {
            return view.overridden.map(override_sentence).or_else(|| {
                row.filter(|row| self.login_rejected(row))
                    .map(|_| rejected_text(name))
            });
        }
        if view.unreadable {
            return Some("Could not read the accounts; nothing ran".into());
        }
        match (action.kind, row) {
            (ChatKind::Add, None) => None,
            (ChatKind::Add, Some(_)) => Some(format!("{name} already exists; nothing ran")),
            (_, None) => Some(format!("{name} is no longer registered; nothing ran")),
            (_, Some(row)) => {
                let unchanged = action.login.unchanged(name, &row.binding)
                    && action.recorded == row.recorded_login();
                (!unchanged).then(|| ACCOUNT_CHANGED.to_owned())
            }
        }
    }

    pub(in crate::tui::accounts) fn confirm_chat(&mut self) {
        let Some(action) = self.controls.take_chat_confirmation() else {
            return;
        };
        if self.chat_busy() {
            return;
        }
        self.reload_chat();
        if let Some(refusal) = self.confirmed_refusal(&action) {
            self.say_chat(Tone::Warn, &refusal);
            return;
        }
        if action.kind != ChatKind::Use {
            self.controls.queue(Handoff::ChatGpt(action));
            return;
        }
        let expected = Expected {
            selection: &action.selection,
            binding: &action.login,
        };
        match crate::codex_accounts::select_expected(&action.name, expected) {
            Ok(done) => {
                self.reload_chat();
                self.say_chat(Tone::Good, &done);
            }
            Err(refusal) => self.say_chat(Tone::Warn, &refusal),
        }
    }

    pub(in crate::tui::accounts) fn finish_chat_handoff(
        &mut self,
        action: &ChatAction,
        finished: &Finished,
    ) {
        #[cfg(unix)]
        if let Some(live) = &mut self.live
            && action.kind != ChatKind::Add
        {
            live.forget_chat_login(&action.login);
        }
        self.reload_chat();
        #[cfg(unix)]
        if finished.ok
            && matches!(action.kind, ChatKind::Login | ChatKind::Add)
            && let Some(live) = &mut self.live
        {
            live.ask_signed_in_chat(&action.name);
        }
        self.resume_live_usage();
        let (tone, text) = outcome(&action.label(), finished);
        self.say_chat(tone, &text);
    }

    pub(in crate::tui::accounts) fn clear_chat_result(&mut self) {
        if let Some(chat) = &mut self.chat {
            chat.result = None;
        }
    }
}
