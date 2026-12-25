use super::super::lifecycle::elapsed;
use super::super::{CardRow, FRESH, LiveUsage, ResultState, Row};
use super::{Chats, slot_key};
use crate::codex_accounts::view::LoginBinding;
use crate::providers::codex::live_usage::{LiveChatGptFailure, LiveChatGptUsage};
use crate::providers::codex::translate::reasoning_signature::ReasoningAccount;
use std::time::SystemTime;

fn chatgpt_is_fresh(value: &LiveChatGptUsage, observed: SystemTime, now: SystemTime) -> bool {
    let age = elapsed(now, observed);
    let now_secs = now
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let reset = [&value.primary, &value.secondary]
        .into_iter()
        .flatten()
        .any(|window| crate::claude_accounts::roster::reset_passed(window.reset_at, now_secs));
    age < FRESH && !reset
}

impl Chats {
    fn holds(&self, bound: Option<&LoginBinding>, tag: Option<&str>, row: &LoginBinding) -> bool {
        self.targets.is_none()
            || (bound == Some(row)
                && tag.is_none_or(|tag| {
                    ReasoningAccount::new(row.account.as_deref()).tag() == Some(tag)
                }))
    }

    fn value(
        &self,
        row: &LoginBinding,
        now: SystemTime,
    ) -> Row<LiveChatGptUsage, String, LiveChatGptFailure> {
        let key = match &self.targets {
            None => Default::default(),
            Some(_) => slot_key(row),
        };
        let Some(slot) = self.slots.get(&key) else {
            return Row::Unknown;
        };
        if !self.holds(slot.bound.as_ref(), slot.tag.as_deref(), row) {
            return Row::Unknown;
        }
        match slot.state.as_ref() {
            Some(ResultState::Refreshing) => Row::Refreshing,
            Some(ResultState::Failed(error)) => Row::Failed(*error),
            Some(ResultState::Value(value, tag, observed)) => {
                if chatgpt_is_fresh(value, *observed, now) {
                    Row::Fresh(value.clone(), tag.clone(), *observed)
                } else {
                    Row::Stale {
                        age: elapsed(now, *observed),
                    }
                }
            }
            None => Row::Unknown,
        }
    }
}

impl LiveUsage {
    pub(in crate::tui::accounts) fn chat_value(
        &self,
        row: &LoginBinding,
        now: SystemTime,
    ) -> Row<LiveChatGptUsage, String, LiveChatGptFailure> {
        self.chats.value(row, now)
    }

    pub(in crate::tui::accounts) fn chatgpt_fresh(
        &self,
        current_tag: Option<&str>,
        now: SystemTime,
    ) -> Row<LiveChatGptUsage, String, LiveChatGptFailure> {
        let Some(login) = self.chats.in_use() else {
            return Row::Unknown;
        };
        let value = self.chats.value(&login, now);
        let slot = match &self.chats.targets {
            None => self.chats.slots.get(&Default::default()),
            Some(_) => self.chats.slots.get(&slot_key(&login)),
        };
        if !matches!(value, Row::Refreshing)
            && current_tag.is_some()
            && current_tag != slot.and_then(|slot| slot.tag.as_deref())
        {
            return Row::Unknown;
        }
        value
    }

    pub(in crate::tui::accounts) fn card_chatgpt(
        &self,
        current_tag: Option<&str>,
        now: SystemTime,
    ) -> CardRow<LiveChatGptUsage, String, LiveChatGptFailure> {
        let value = self.chatgpt_fresh(current_tag, now);
        if matches!(value, Row::Refreshing)
            && let Some(login) = self.chats.in_use()
        {
            let key = match &self.chats.targets {
                None => Default::default(),
                Some(_) => slot_key(&login),
            };
            if let Some(slot) = self.chats.slots.get(&key)
                && let Some((value, tag, observed, bound)) = &slot.previous
                && (current_tag.is_none() || current_tag == Some(tag.as_str()))
                && self.chats.holds(bound.as_ref(), Some(tag), &login)
                && chatgpt_is_fresh(value, *observed, now)
            {
                return CardRow::Fresh {
                    value: value.clone(),
                    account: tag.clone(),
                    observed: *observed,
                    identity: None,
                    refreshing: true,
                };
            }
        }
        match value {
            Row::Fresh(value, tag, observed) => CardRow::Fresh {
                value,
                account: tag,
                observed,
                identity: None,
                refreshing: false,
            },
            Row::Refreshing => CardRow::Refreshing,
            Row::Stale { age } => CardRow::Stale { age },
            Row::Failed(error) => CardRow::Failed(error),
            Row::Unknown => CardRow::Unknown,
        }
    }
}
