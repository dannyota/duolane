use crate::account_store::recorded_login::RecordedLogin;
use crate::codex_accounts::HomeIdentity;
#[cfg(unix)]
use crate::providers::codex::auth::token_store::StoredAuth;
use crate::providers::codex::sources::CredentialId;

pub(crate) const OVERRIDE_ROW: &str = "(override)";
pub(crate) const ACCOUNT_CHANGED: &str = "account changed or identity unknown; reload and retry";
pub(crate) const LIST_STEP: &str = "run duolane codex accounts list";
pub(crate) const DEFAULT_LOGIN: &str = "the default login belongs to Codex CLI; run codex login";
pub(crate) const DEFAULT_REMOVE: &str =
    "default (~/.codex) belongs to Codex CLI and cannot be removed";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum State {
    Busy,
    Unsafe,
    #[default]
    NotSignedIn,
    SignedIn,
    RefreshesOnUse,
    Expired,
}

impl State {
    pub(crate) fn usable(self) -> bool {
        matches!(self, Self::SignedIn | Self::RefreshesOnUse)
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Busy => "busy",
            Self::Unsafe => "file error",
            Self::NotSignedIn => "not signed in",
            Self::SignedIn => "signed in",
            Self::RefreshesOnUse => "signed in (idle)",
            Self::Expired => "expired",
        }
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct LoginBinding {
    pub(crate) home: Option<HomeIdentity>,
    pub(crate) account: Option<String>,
    pub(crate) email: Option<String>,
    pub(crate) subject: Option<String>,
}

impl LoginBinding {
    fn same_account(&self, other: &Self) -> bool {
        let same_user = match (&self.email, &other.email) {
            (Some(email), Some(other)) => email.to_lowercase() == other.to_lowercase(),
            _ => {
                self.subject == other.subject
                    && (self.subject.is_some() || (self.email.is_none() && other.email.is_none()))
            }
        };
        self.account == other.account && same_user
    }

    pub(crate) fn command_identity(&self) -> Option<String> {
        self.home.as_ref()?.command_identity()
    }

    pub(crate) fn unchanged(&self, name: &str, now: &Self) -> bool {
        if name == "default" {
            self.same_account(now)
        } else {
            self.command_identity().is_some() && self == now
        }
    }
}

impl PartialEq for LoginBinding {
    fn eq(&self, other: &Self) -> bool {
        self.home == other.home && self.same_account(other)
    }
}

impl Eq for LoginBinding {}

impl std::hash::Hash for LoginBinding {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.home.hash(state);
        self.account.hash(state);
    }
}

#[cfg(unix)]
pub(crate) struct SavedLogin {
    pub(crate) binding: LoginBinding,
    pub(crate) auth: StoredAuth,
}

#[derive(Clone)]
pub(crate) struct Row {
    pub(crate) name: String,
    pub(crate) binding: LoginBinding,
    pub(crate) expires: Option<u64>,
    pub(crate) credential: Option<CredentialId>,
    pub(crate) state: State,
    pub(crate) failure: Option<String>,
    pub(crate) unreadable: bool,
    pub(crate) same_as: Option<String>,
}

impl Row {
    pub(crate) fn email(&self) -> Option<&str> {
        self.binding.email.as_deref()
    }

    #[cfg_attr(not(unix), allow(dead_code))]
    pub(crate) fn identity(&self) -> Option<(&str, String)> {
        Some((
            self.binding.account.as_deref()?,
            self.email()?.to_lowercase(),
        ))
    }

    pub(crate) fn recorded_login(&self) -> String {
        if self.unreadable {
            return RecordedLogin::Unreadable.digest();
        }
        if self.credential.is_none() {
            return RecordedLogin::Absent.digest();
        }
        let email = self.email().map(str::to_lowercase);
        let subject = self.binding.subject.as_deref().filter(|_| email.is_none());
        RecordedLogin::Present(&[self.binding.account.as_deref(), email.as_deref(), subject])
            .digest()
    }
}

impl PartialEq for Row {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name
            && self.binding == other.binding
            && self.expires == other.expires
            && self.credential == other.credential
            && self.state == other.state
            && self.failure == other.failure
            && self.unreadable == other.unreadable
            && self.same_as == other.same_as
    }
}

impl std::fmt::Debug for Row {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Row")
            .field("name", &self.name)
            .field("binding", &self.binding)
            .field("expires", &self.expires)
            .field("state", &self.state)
            .field("failure", &self.failure)
            .field("same_as", &self.same_as)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum SavedSelection {
    #[default]
    Absent,
    Content(Vec<u8>),
    Unreadable,
}

impl From<Result<Option<Vec<u8>>, String>> for SavedSelection {
    fn from(read: Result<Option<Vec<u8>>, String>) -> Self {
        match read {
            Ok(None) => Self::Absent,
            Ok(Some(content)) => Self::Content(content),
            Err(_) => Self::Unreadable,
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Expected<'a> {
    pub(crate) selection: &'a SavedSelection,
    pub(crate) binding: &'a LoginBinding,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct View {
    pub(crate) rows: Vec<Row>,
    pub(crate) selected: Option<String>,
    pub(crate) selection: SavedSelection,
    pub(crate) unreadable: bool,
    pub(crate) overridden: Option<&'static str>,
    pub(crate) failure: Option<String>,
    pub(crate) login: Option<usize>,
    pub(crate) partial: bool,
}

impl View {
    pub(crate) fn login_row(&self) -> Option<&Row> {
        self.rows.get(self.login?)
    }

    pub(crate) fn row(&self, name: &str) -> Option<&Row> {
        self.rows.iter().find(|row| row.name == name)
    }
}

pub(crate) fn use_refusal(name: &str, state: State) -> Option<String> {
    let fix = login_fix(name);
    match state {
        State::Unsafe => Some(format!("{name}: {}; {LIST_STEP}", state.label())),
        State::Busy | State::NotSignedIn => Some(format!("{name} is not signed in; {fix}")),
        State::Expired => Some(format!("{name} login expired; {fix}")),
        State::SignedIn | State::RefreshesOnUse => None,
    }
}

pub(crate) fn login_fix(name: &str) -> &'static str {
    if name == "default" {
        "run codex login"
    } else {
        "press l on it"
    }
}

pub(crate) fn override_sentence(variable: &str) -> String {
    format!("{variable} is set, so duolane ignores the selected account")
}
