use super::translate::request::{AccessPrograms, CyberAccessProgram};
use crate::config::CodexAccessProgram;

#[derive(Debug)]
pub(super) struct SnapshotError;

impl SnapshotError {
    pub(super) fn response(self) -> axum::response::Response {
        crate::anthropic::error::json_error(
            http::StatusCode::INTERNAL_SERVER_ERROR,
            "api_error",
            "Unable to read Codex access program",
        )
    }
}

pub(super) async fn snapshot() -> Result<CodexAccessProgram, SnapshotError> {
    snapshot_using(crate::config::codex_access_program).await
}

async fn snapshot_using(
    read: impl FnOnce() -> CodexAccessProgram + Send + 'static,
) -> Result<CodexAccessProgram, SnapshotError> {
    tokio::task::spawn_blocking(read)
        .await
        .map_err(|_| SnapshotError)
}

pub(super) fn resolve_access_program(
    selection: CodexAccessProgram,
    advertised: Option<&[String]>,
) -> anyhow::Result<Option<AccessPrograms>> {
    let (cyber, name) = match selection {
        CodexAccessProgram::Standard => (CyberAccessProgram::Standard, "standard"),
        CodexAccessProgram::DaybreakBlue => (CyberAccessProgram::DaybreakBlue, "daybreak_blue"),
        CodexAccessProgram::ServerDefault => return Ok(None),
    };
    if advertised.map_or(selection == CodexAccessProgram::Standard, |values| {
        values.iter().any(|value| value == name)
    }) {
        Ok(Some(AccessPrograms { cyber }))
    } else {
        anyhow::bail!("Selected Codex access program is unavailable for this model")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::CodexAccessProgram;

    #[tokio::test(flavor = "current_thread")]
    async fn access_program_snapshot_uses_blocking_pool_and_fails_closed() {
        let worker = std::thread::current().id();
        let value = snapshot_using(move || {
            assert_ne!(std::thread::current().id(), worker);
            CodexAccessProgram::DaybreakBlue
        })
        .await
        .unwrap();
        assert_eq!(value, CodexAccessProgram::DaybreakBlue);
        let response = snapshot_using(|| panic!("synthetic read failure"))
            .await
            .unwrap_err()
            .response();
        assert_eq!(response.status(), http::StatusCode::INTERNAL_SERVER_ERROR);
        let bytes = axum::body::to_bytes(response.into_body(), 65536)
            .await
            .unwrap();
        let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(
            body["error"]["message"],
            "Unable to read Codex access program"
        );
    }

    #[test]
    fn access_program_change_invalidates_continuation() {
        use super::super::client_test_support::buffered_request_with_texts;
        use super::super::continuation::{
            continuation_candidate_for_owner, lock_continuation_registry_for_tests,
            record_continuation_for_owner,
        };
        use crate::request_identity::ConversationIdentity;
        let _guard = lock_continuation_registry_for_tests();
        let owner = ConversationIdentity::Main("access-program-continuation".into());
        let mut original = buffered_request_with_texts(&["first"]);
        original.access_programs =
            resolve_access_program(CodexAccessProgram::Standard, None).unwrap();
        let candidate = continuation_candidate_for_owner(Some(&owner), &original, true);
        record_continuation_for_owner(&candidate, &original, Some("response"), Some(1), &[]);
        let mut next = buffered_request_with_texts(&["first", "second"]);
        next.access_programs = original.access_programs;
        let candidate = continuation_candidate_for_owner(Some(&owner), &next, true);
        assert!(candidate.candidate().previous_response_id.is_some());
        next.access_programs = None;
        let candidate = continuation_candidate_for_owner(Some(&owner), &next, true);
        assert!(candidate.candidate().previous_response_id.is_none());
    }

    #[test]
    fn access_program_compatibility_and_scope() {
        let standard = resolve_access_program(CodexAccessProgram::Standard, None).unwrap();
        assert_eq!(
            serde_json::to_value(standard).unwrap(),
            serde_json::json!({"cyber":"standard"})
        );
        let advertised = vec!["daybreak_blue".to_string()];
        let blue =
            resolve_access_program(CodexAccessProgram::DaybreakBlue, Some(&advertised)).unwrap();
        assert_eq!(
            serde_json::to_value(blue).unwrap(),
            serde_json::json!({"cyber":"daybreak_blue"})
        );
        assert!(resolve_access_program(CodexAccessProgram::Standard, Some(&advertised)).is_err());
        assert!(resolve_access_program(CodexAccessProgram::DaybreakBlue, None).is_err());
        assert!(
            resolve_access_program(CodexAccessProgram::ServerDefault, Some(&[]))
                .unwrap()
                .is_none()
        );
    }
}
