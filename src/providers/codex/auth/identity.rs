use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use super::jwt::{
    TokenResponse, extract_chatgpt_account_id, extract_email, extract_organization_id,
    extract_subject, lists_organization,
};
use super::token_store::StoredAuth;
use crate::providers::codex::sources::CredentialId;

const MAX_EXCHANGES: usize = 64;

#[derive(Clone)]
pub struct TokenSet {
    pub(crate) auth: StoredAuth,
    pub(crate) id_token: Option<String>,
}

impl From<StoredAuth> for TokenSet {
    fn from(auth: StoredAuth) -> Self {
        Self {
            auth,
            id_token: None,
        }
    }
}

impl TokenSet {
    pub(crate) fn email(&self) -> Option<String> {
        self.claim(extract_email)
    }

    pub(crate) fn subject(&self) -> Option<String> {
        self.claim(extract_subject)
    }

    pub(crate) fn is_known_other_account(&self, other: &Self) -> bool {
        let accounts = self.known_account().zip(other.known_account());
        accounts.is_some_and(|(account, other)| account != other)
    }

    pub(crate) fn refreshed_account_id(&self, tokens: &TokenResponse) -> Option<String> {
        let id_token = tokens.id_token.as_deref();
        id_token
            .and_then(extract_chatgpt_account_id)
            .or_else(|| extract_chatgpt_account_id(&tokens.access_token))
            .or_else(|| self.known_account().map(str::to_owned))
    }

    pub(crate) fn with_derived_account_id(mut self) -> Self {
        let known = self.known_account().map(str::to_owned);
        self.auth.account_id = known
            .or_else(|| self.claim(extract_chatgpt_account_id))
            .or_else(|| self.claim(extract_organization_id));
        self
    }

    pub(crate) fn known_account(&self) -> Option<&str> {
        self.account_id().filter(|_| !self.has_organization_id())
    }

    pub(crate) fn has_organization_id(&self) -> bool {
        let tokens = [self.id_token.as_deref(), Some(&*self.auth.access)];
        let mut held = tokens.into_iter().flatten();
        self.account_id().is_some_and(|id| {
            let claims = |token| extract_chatgpt_account_id(token).as_deref() == Some(id);
            held.clone().any(|token| lists_organization(token, id)) && !held.any(claims)
        })
    }

    pub(crate) fn account_id(&self) -> Option<&str> {
        let account = self.auth.account_id.as_deref();
        account.filter(|id| !id.is_empty())
    }

    fn claim(&self, extract: fn(&str) -> Option<String>) -> Option<String> {
        self.id_token
            .as_deref()
            .and_then(extract)
            .or_else(|| extract(&self.auth.access))
    }
}

pub(crate) struct LoginIdentity {
    credential: CredentialId,
    account: Option<String>,
    has_organization_id: bool,
    email: Option<String>,
    subject: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum LoginChange {
    Same,
    Other,
    UnknownAccount,
}

impl LoginIdentity {
    pub(crate) fn of(login: &TokenSet) -> Self {
        Self {
            credential: CredentialId::for_chatgpt_auth(&login.auth),
            account: login.account_id().map(str::to_owned),
            has_organization_id: login.has_organization_id(),
            email: login.email(),
            subject: login.subject(),
        }
    }

    pub(crate) fn change(&self, latest: &Self, home: &RefreshState) -> LoginChange {
        let accounts = self.account.as_ref().zip(latest.account.as_ref());
        let same_account = accounts.map(|(bound, latest)| bound == latest);
        let known = !self.has_organization_id && !latest.has_organization_id;
        let same_login = match same_account {
            Some(false) if known => false,
            _ if home.descends(self.credential, latest.credential) => true,
            Some(same_account) => same_account && self.same_user(latest),
            None => return LoginChange::UnknownAccount,
        };
        if same_login {
            LoginChange::Same
        } else {
            LoginChange::Other
        }
    }

    fn same_user(&self, latest: &Self) -> bool {
        match (&self.email, &latest.email) {
            (Some(bound), Some(latest)) => bound.to_lowercase() == latest.to_lowercase(),
            _ => self.subject.is_some() && self.subject == latest.subject,
        }
    }
}

#[derive(Default)]
pub(crate) struct RefreshState {
    pub(crate) mutex: Arc<tokio::sync::Mutex<()>>,
    exchanges: Mutex<VecDeque<(CredentialId, CredentialId)>>,
}

impl RefreshState {
    pub(crate) fn record_exchange(&self, spent: &StoredAuth, next: &StoredAuth) {
        let mut exchanges = self.exchanges.lock().unwrap_or_else(|err| err.into_inner());
        if exchanges.len() == MAX_EXCHANGES {
            exchanges.pop_front();
        }
        exchanges.push_back((
            CredentialId::for_chatgpt_auth(spent),
            CredentialId::for_chatgpt_auth(next),
        ));
    }

    fn descends(&self, bound: CredentialId, latest: CredentialId) -> bool {
        let mut line = vec![bound];
        let exchanges = self.exchanges.lock().unwrap_or_else(|err| err.into_inner());
        for (spent, next) in exchanges.iter() {
            if line.contains(spent) {
                line.push(*next);
            }
        }
        line.contains(&latest)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn login(label: &str, account: Option<&str>, claims: serde_json::Value) -> LoginIdentity {
        use base64::Engine;
        let claims = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(claims.to_string());
        LoginIdentity::of(&TokenSet {
            auth: stored(label, account),
            id_token: Some(format!("e30.{claims}.toy")),
        })
    }

    fn stored(label: &str, account: Option<&str>) -> StoredAuth {
        StoredAuth {
            access: "toy".into(),
            refresh: label.into(),
            expires: 0,
            account_id: account.map(str::to_owned),
        }
    }

    #[test]
    fn users_match_by_email_or_else_by_subject() {
        use serde_json::json;
        let home = RefreshState::default();
        let same = |bound, latest| {
            let account = Some("toy");
            login("one", account, bound).change(&login("two", account, latest), &home)
                == LoginChange::Same
        };
        assert!(same(
            json!({"email": "A@x", "sub": "1"}),
            json!({"https://api.openai.com/profile": {"email": "a@x"}, "sub": "2"})
        ));
        assert!(!same(
            json!({"email": "a@x", "sub": "1"}),
            json!({"email": "b@x", "sub": "1"})
        ));
        assert!(same(
            json!({"email": "a@x", "sub": "1"}),
            json!({"sub": "1"})
        ));
        assert!(!same(json!({"sub": "a"}), json!({"sub": "A"})));
        assert!(!same(json!({}), json!({})));
        let listed = json!({"email": "a@x", "organizations": [{"id": "toy-org"}]});
        let bound = login("one", Some("toy-org"), listed);
        let latest = login("two", Some("toy"), json!({"email": "a@x"}));
        assert!(bound.change(&latest, &home) == LoginChange::Other);
    }

    #[test]
    fn a_login_descends_only_through_recorded_exchanges() {
        let home = RefreshState::default();
        let change = |latest: &str| {
            let login = |label| LoginIdentity::of(&stored(label, None).into());
            login("0").change(&login(latest), &home)
        };
        for next in 1..=MAX_EXCHANGES {
            let spent = stored(&(next - 1).to_string(), None);
            home.record_exchange(&spent, &stored(&next.to_string(), None));
        }
        assert!(change("0") == LoginChange::Same);
        assert!(change(&MAX_EXCHANGES.to_string()) == LoginChange::Same);
        assert!(change("other") == LoginChange::UnknownAccount);
        let login = |label, account| LoginIdentity::of(&stored(label, Some(account)).into());
        let exchanged = |account| login("0", "toy").change(&login("1", account), &home);
        assert!(exchanged("toy") == LoginChange::Same);
        assert!(exchanged("other") == LoginChange::Other);
        home.record_exchange(&stored("other", None), &stored("another", None));
        assert!(change("another") == LoginChange::UnknownAccount);
        assert!(home.exchanges.lock().unwrap().len() == MAX_EXCHANGES);
    }
}
