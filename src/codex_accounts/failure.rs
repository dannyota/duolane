use crate::logging::create_logger;
use serde_json::{Map, json};

pub(crate) const LOGIN_UNAVAILABLE: &str = "ChatGPT login unavailable";

#[derive(Debug, Clone, Copy)]
pub(crate) struct SelectionFailure;

impl SelectionFailure {
    pub(crate) fn new(cause: &str) -> Self {
        create_logger("codex").warn(
            "codex_selection_failed",
            Some(Map::from_iter([("error".to_owned(), json!(cause))])),
        );
        Self
    }
}

impl std::fmt::Display for SelectionFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("The selected ChatGPT account is not usable. Run duolane codex accounts list.")
    }
}

impl std::error::Error for SelectionFailure {}

#[derive(Debug)]
pub(crate) struct LoginBusy {
    pub(crate) cause: String,
}

impl std::fmt::Display for LoginBusy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the selected ChatGPT account is in use by another duolane process")
    }
}

impl std::error::Error for LoginBusy {}
