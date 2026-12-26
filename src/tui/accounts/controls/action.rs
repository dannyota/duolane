use crate::claude_accounts::profile_state::Tone;
use crate::codex_accounts::SIGN_OUT_SKIPPED;
use crate::tui::accounts::chat::actions::{ChatAction, ChatKind};
use crate::tui::actions::{Finished, HandoffMode};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::tui) enum Kind {
    Add,
    Login,
    Remove,
    Switch,
}

impl Kind {
    pub(super) fn title(self) -> &'static str {
        match self {
            Self::Add => "Add profile and sign in?",
            Self::Login => "Sign in again?",
            Self::Remove => "Sign out and delete profile?",
            Self::Switch => "Switch and resume here?",
        }
    }

    fn verb(self) -> &'static str {
        match self {
            Self::Add => "Add",
            Self::Login => "Sign in to",
            Self::Remove => "Remove",
            Self::Switch => "Switch to",
        }
    }

    pub(super) fn handoff(self) -> bool {
        self != Self::Remove
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::tui) struct Action {
    pub(in crate::tui) kind: Kind,
    pub(in crate::tui) name: String,
    pub(super) account: Option<String>,
    pub(super) identity: Option<String>,
    pub(super) recorded: String,
}

impl Action {
    pub(in crate::tui) fn label(&self) -> String {
        format!("{} {}", self.kind.verb(), self.name)
    }

    pub(in crate::tui) fn args(&self) -> Vec<String> {
        let command = match self.kind {
            Kind::Add | Kind::Login => "login",
            Kind::Remove => "remove",
            Kind::Switch => "switch",
        };
        let mut args = vec!["accounts".to_owned(), command.to_owned(), self.name.clone()];
        if self.kind == Kind::Remove {
            args.push("--yes".into());
        }
        if self.kind == Kind::Add {
            args.push("--expect-absent".into());
        } else {
            args.push("--expect".into());
            args.push(self.identity.clone().unwrap_or_else(|| "unknown".into()));
        }
        if matches!(self.kind, Kind::Login | Kind::Remove) {
            args.extend(["--expect-login".into(), self.recorded.clone()]);
        }
        args
    }
}

pub(in crate::tui) enum Handoff {
    Claude(Action),
    ChatGpt(ChatAction),
}

impl Handoff {
    pub(in crate::tui) fn label(&self) -> String {
        match self {
            Self::Claude(action) => action.label(),
            Self::ChatGpt(action) => action.label(),
        }
    }

    pub(in crate::tui) fn args(&self) -> Vec<String> {
        match self {
            Self::Claude(action) => action.args(),
            Self::ChatGpt(action) => action.args(),
        }
    }

    pub(super) fn mode(&self) -> HandoffMode {
        match self {
            Self::Claude(_) => HandoffMode::default(),
            Self::ChatGpt(action) => HandoffMode {
                terminal_stderr: true,
                returns_on_success: action.kind == ChatKind::Remove,
                warning: (action.kind == ChatKind::Remove)
                    .then_some((SIGN_OUT_SKIPPED, "removed, but its sign-out was skipped")),
            },
        }
    }
}

pub(in crate::tui::accounts) fn outcome(label: &str, finished: &Finished) -> (Tone, String) {
    let (tone, failed) = if finished.warned {
        (Tone::Warn, "")
    } else if finished.ok {
        (Tone::Good, "")
    } else {
        (Tone::Bad, "failed, ")
    };
    (tone, format!("{label}: {failed}{}", finished.summary))
}
