use super::LiveUsage;
use crate::codex_accounts::view::LoginBinding;
use crate::providers::codex::live_usage::{LiveChatGptError, LiveChatGptUsage};
use crate::providers::codex::translate::reasoning_signature::ReasoningAccount;
use std::sync::Arc;
use tokio::sync::watch;

pub(in crate::tui::accounts) struct ChatReply {
    pub(in crate::tui::accounts) result: Result<LiveChatGptUsage, LiveChatGptError>,
    pub(in crate::tui::accounts) sent: Option<LoginBinding>,
}

impl LiveUsage {
    pub(in crate::tui::accounts) fn with_chat_reader(
        mut self,
        read: impl Fn(watch::Receiver<bool>) -> ChatReply + Send + Sync + 'static,
    ) -> Self {
        self.chat = Arc::new(read);
        self
    }

    pub(in crate::tui::accounts) fn set_chat_login(&mut self, login: Option<LoginBinding>) {
        self.chat_login = Some(login);
    }

    pub(super) fn chat_bound_holds(&self, bound: Option<&LoginBinding>, tag: Option<&str>) -> bool {
        match &self.chat_login {
            None => true,
            Some(login) => login.as_ref().is_some_and(|login| {
                bound == Some(login)
                    && tag.is_none_or(|tag| {
                        ReasoningAccount::new(login.account.as_deref()).tag() == Some(tag)
                    })
            }),
        }
    }
}

#[cfg(test)]
impl LiveUsage {
    pub(in crate::tui::accounts) fn expire_chat_timers(&mut self) {
        let now = std::time::Instant::now();
        if let Some(due) = &mut self.chat_due {
            *due = now;
        }
        self.chat_attempt = None;
    }
}

#[cfg(test)]
mod tests;
