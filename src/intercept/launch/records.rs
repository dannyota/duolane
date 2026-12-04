use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

use super::{canonical_session, valid_id};

pub(crate) const MAX_SESSION: u64 = 64;
pub(crate) const MAX_CONTROL_FILE: u64 = 512;
const MAX_IDENTITY: usize = 128;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum SwitchStatus {
    Accepted,
    Refused,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SwitchRequest {
    pub(crate) id: String,
    pub(crate) target: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) session: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) identity: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SwitchResult {
    pub(crate) id: String,
    pub(crate) status: SwitchStatus,
    pub(crate) message: String,
}

fn valid_identity(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_IDENTITY
        && value.bytes().all(|byte| byte.is_ascii_graphic())
}

impl SwitchRequest {
    pub(crate) fn new(
        id: String,
        target: String,
        session: Option<String>,
        identity: Option<String>,
    ) -> Result<Self> {
        let request = Self {
            id,
            target,
            session,
            identity,
        };
        request.validate()?;
        Ok(request)
    }

    pub(crate) fn validate(&self) -> Result<()> {
        ensure!(valid_id(&self.id), "invalid request id");
        ensure!(
            crate::claude_accounts::valid_profile_tag(&self.target),
            "invalid target profile"
        );
        if let Some(session) = &self.session {
            ensure!(
                canonical_session(session).as_deref() == Some(session.as_str()),
                "invalid session uuid"
            );
        }
        if let Some(identity) = &self.identity {
            ensure!(valid_identity(identity), "invalid profile identity");
        }
        Ok(())
    }

    pub(crate) fn encode(&self) -> Result<Vec<u8>> {
        self.validate()?;
        let bytes = serde_json::to_vec(self)?;
        ensure!(
            bytes.len() as u64 <= MAX_CONTROL_FILE,
            "switch request exceeds size limit"
        );
        Ok(bytes)
    }

    pub(crate) fn decode(bytes: &[u8]) -> Result<Self> {
        ensure!(
            bytes.len() as u64 <= MAX_CONTROL_FILE,
            "switch request exceeds size limit"
        );
        let request: Self = serde_json::from_slice(bytes)?;
        request.validate()?;
        Ok(request)
    }
}

impl SwitchResult {
    pub(crate) fn new(id: impl Into<String>, status: SwitchStatus, message: &str) -> Self {
        let id = id.into();
        let cleaned = crate::text::filter_terminal_text(message);
        let mut candidate = Self {
            id,
            status,
            message: cleaned,
        };
        while serde_json::to_vec(&candidate)
            .map(|bytes| bytes.len() as u64)
            .unwrap_or(u64::MAX)
            > MAX_CONTROL_FILE
        {
            if candidate.message.is_empty() {
                break;
            }
            let limit = candidate.message.len().saturating_sub(1);
            let cut = candidate.message.floor_char_boundary(limit);
            candidate.message.truncate(cut);
        }
        candidate
    }

    pub(crate) fn encode(&self) -> Result<Vec<u8>> {
        ensure!(valid_id(&self.id), "invalid result id");
        let bytes = serde_json::to_vec(self)?;
        ensure!(
            bytes.len() as u64 <= MAX_CONTROL_FILE,
            "switch result exceeds size limit"
        );
        Ok(bytes)
    }

    pub(crate) fn decode(bytes: &[u8]) -> Result<Self> {
        ensure!(
            bytes.len() as u64 <= MAX_CONTROL_FILE,
            "switch result exceeds size limit"
        );
        let mut result: Self = serde_json::from_slice(bytes)?;
        ensure!(valid_id(&result.id), "invalid result id");
        result.message = crate::text::filter_terminal_text(&result.message);
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::{MAX_CONTROL_FILE, SwitchRequest, SwitchResult, SwitchStatus};

    const ID: &str = "0123456789abcdef0123456789abcdef";
    const UUID: &str = "550e8400-e29b-41d4-a716-446655440000";

    #[test]
    fn request_record_roundtrips_and_rejects_hostile_fields_types_ids_and_size() {
        let valid = SwitchRequest::new(
            ID.into(),
            "backup".into(),
            Some(UUID.into()),
            Some("1:2:3:4".into()),
        )
        .unwrap();
        let encoded = valid.encode().unwrap();
        assert_eq!(SwitchRequest::decode(&encoded).unwrap(), valid);

        for hostile in [
            format!(r#"{{"id":"{ID}","target":"backup","args":["--model"]}}"#),
            format!(r#"{{"id":"{ID}","target":"--next"}}"#),
            r#"{"id":"short","target":"backup"}"#.to_string(),
            r#"{"id":"0123456789ABCDEF0123456789ABCDEF","target":"backup"}"#.to_string(),
            r#"{"id":123,"target":"backup"}"#.to_string(),
            format!(r#"{{"id":"{ID}","target":"backup","session":"not-a-uuid"}}"#),
            format!(r#"{{"id":"{ID}","target":"backup","identity":""}}"#),
            format!(r#"{{"id":"{ID}","target":"backup","identity":"bad\u001b[2J"}}"#),
        ] {
            assert!(
                SwitchRequest::decode(hostile.as_bytes()).is_err(),
                "{hostile}"
            );
        }
        let oversized = vec![b' '; MAX_CONTROL_FILE as usize + 1];
        assert!(SwitchRequest::decode(&oversized).is_err());
    }

    #[test]
    fn result_record_sanitizes_and_bounds_message_within_limit() {
        let dirty = format!("ok\x1b[31m\n{}", "é".repeat(400));
        let result = SwitchResult::new(ID, SwitchStatus::Accepted, &dirty);
        let encoded = result.encode().unwrap();
        assert!(encoded.len() as u64 <= MAX_CONTROL_FILE);
        let decoded = SwitchResult::decode(&encoded).unwrap();
        assert_eq!(decoded.id, ID);
        assert_eq!(decoded.status, SwitchStatus::Accepted);
        assert!(!decoded.message.contains('\x1b'));
        assert!(!decoded.message.contains('\n'));
        assert!(
            SwitchResult::decode(
                format!(r#"{{"id":"{ID}","status":"accepted","message":"ok","extra":1}}"#)
                    .as_bytes()
            )
            .is_err()
        );
    }
}
