use axum::response::Response;
use http::StatusCode;

use super::{
    CodexProvider, api,
    auth::manager::ObservedCredential,
    error_response::{map_codex_error_to_response, unavailable_login},
    search,
    source_selector::{self, AttemptFailure, Selection, SkipReason},
    sources::{CredentialObservation, SkipMark},
    translate::{model_allowlist::ResolvedModel, request_tools::has_hosted_web_search},
};
use crate::{
    anthropic::{error::json_error, schema::MessagesRequest},
    codex_accounts::{SelectionFailure, without_catalog},
    config::codex_auth::AuthSource,
    provider::RequestContext,
    registry::Registry,
    request_identity::ConversationIdentity,
};

pub(crate) async fn handle(
    registry: &Registry,
    body: &MessagesRequest,
    context: &RequestContext,
    identity: Option<&ConversationIdentity>,
) -> Response {
    let Some(startup) = registry.source_startup() else {
        return json_error(
            StatusCode::UNAUTHORIZED,
            "authentication_error",
            "OpenAI API key unavailable; run duolane codex auth key set",
        );
    };
    let standalone_search = search::is_standalone_search_request(body);
    let selection = match super::access_program::snapshot().await {
        Ok(selection) => selection,
        Err(error) => return error.response(),
    };
    if !standalone_search
        && selection == crate::config::CodexAccessProgram::DaybreakBlue
        && startup.sources().order().sources() != [AuthSource::ChatGpt]
    {
        return json_error(
            StatusCode::BAD_REQUEST,
            "invalid_request_error",
            "Daybreak Blue requires ChatGPT-only auth order",
        );
    }
    let api = startup.api_client();
    if let Some(client) = api {
        client.refresh_models_if_due_in_background();
    }
    let Some(chatgpt) = registry.codex_provider() else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "api_error",
            "Codex source unavailable",
        );
    };
    let model = body.model.as_deref().unwrap_or("opus");
    let configured_model = (!body.bypass_provider_model_override)
        .then(crate::config::codex_model)
        .flatten();
    let pins = crate::config::codex_pin_version_for_request();
    let hosted = has_hosted_web_search(body) || search::is_standalone_search_request(body);
    let bound = tokio::sync::OnceCell::<CodexProvider>::new();
    let bound = &bound;
    let result = source_selector::select(
        startup.sources(),
        context,
        hosted,
        model,
        |source| async move {
            match source {
                AuthSource::ChatGpt => {
                    let chatgpt = bound.get_or_try_init(|| chatgpt.bind()).await?;
                    chatgpt.observed_credential(&context.recovery_budget).await
                }
                AuthSource::ApiKey => Ok(api.map(|client| ObservedCredential {
                    id: client.credential_id(),
                    observation: CredentialObservation(0),
                })),
            }
        },
        |source, requested| match source {
            AuthSource::ChatGpt => {
                if !requested.starts_with("claude-")
                    && !super::translate::model_allowlist::is_valid_model_for_codex(requested)
                {
                    return None;
                }
                let mut resolved =
                    super::translate::model_allowlist::resolve_model_request_for_request(
                        requested,
                        configured_model.as_deref(),
                        &pins,
                    );
                resolved.assert_allowed().ok()?;
                if !standalone_search {
                    super::request_state::apply_model_lane_for_request(
                        &mut resolved,
                        body,
                        crate::config::codex_full_lane().unwrap_or(true),
                    );
                }
                resolved.assert_allowed().ok().map(|()| resolved)
            }
            AuthSource::ApiKey => {
                let catalog = api.and_then(|client| client.catalog());
                super::translate::model_api::resolve_api_model_with_override_and_pin(
                    requested,
                    catalog.as_deref(),
                    configured_model.as_deref(),
                    &pins,
                )
                .map(ResolvedModel::from_api)
            }
        },
        |attempt, _, resolved| async move {
            match attempt.source {
                AuthSource::ChatGpt => {
                    bound
                        .get()
                        .unwrap_or(chatgpt)
                        .tracked_messages_attempt_with_program(
                            body,
                            identity.cloned(),
                            resolved,
                            &attempt,
                            selection,
                        )
                        .await
                }
                AuthSource::ApiKey => {
                    let Some(api) = api else { unreachable!() };
                    resolved.log_pin_fallbacks();
                    if let Some(monitor) = attempt.context.monitor.as_ref() {
                        monitor.model_resolved(&attempt.context.req_id, &resolved.model);
                        monitor.upstream_started(&attempt.context.req_id);
                    }
                    let result = without_catalog(async {
                        if search::is_standalone_search_request(body) {
                            api::search::handle(body, identity, &resolved, api, &attempt).await
                        } else {
                            api::messages::handle(body, identity, &resolved, api, &attempt).await
                        }
                    })
                    .await;
                    result.map_err(|failure| AttemptFailure {
                        failure,
                        response: None::<Response>,
                    })
                }
            }
        },
    )
    .await;
    match &result {
        Selection::Success {
            source, fallback, ..
        }
        | Selection::Failed {
            source, fallback, ..
        } => source_selector::record_selection(context, *source, *fallback),
        Selection::Skipped { source, .. } | Selection::ObservationError { source, .. } => {
            source_selector::record_selection(context, *source, None)
        }
    }
    match result {
        Selection::Success { value, .. } => value,
        Selection::Failed { failure, .. } => failure
            .response
            .unwrap_or_else(|| map_codex_error_to_response(&failure.failure.error)),
        Selection::Skipped {
            reason: SkipReason::ModelUnavailable,
            ..
        } => json_error(
            StatusCode::BAD_REQUEST,
            "invalid_request_error",
            "Model unavailable for selected Codex source",
        ),
        Selection::Skipped {
            source,
            reason: SkipReason::Marked(SkipMark::UsageLimit { until }),
            earliest_reset,
            ..
        } => quota_response(earliest_reset.unwrap_or(until), source),
        Selection::Skipped { .. }
            if let Some(account) = bound.get().filter(|bound| bound.missing_login().is_some()) =>
        {
            unavailable_login(&format!(
                "Codex credentials unavailable; run {} or duolane codex auth key set; check duolane codex auth order",
                account.login_command()
            ))
        }
        Selection::Skipped { .. } => json_error(
            StatusCode::UNAUTHORIZED,
            "authentication_error",
            if startup
                .sources()
                .order()
                .sources()
                .contains(&AuthSource::ChatGpt)
            {
                "Codex credentials unavailable; run codex login or duolane codex auth key set; check duolane codex auth order"
            } else {
                "OpenAI API key unavailable; run duolane codex auth key set; check duolane codex auth order"
            },
        ),
        Selection::ObservationError { error, .. } => json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "api_error",
            error.downcast_ref::<SelectionFailure>().map_or_else(
                || "Unable to observe Codex credentials".to_owned(),
                ToString::to_string,
            ),
        ),
    }
}

fn quota_response(until: tokio::time::Instant, source: AuthSource) -> Response {
    let resets_at = std::time::SystemTime::now()
        .checked_add(until.saturating_duration_since(tokio::time::Instant::now()))
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|duration| duration.as_secs());
    super::error_response::usage_limit_response(&super::events::CodexUsageLimit {
        message: match source {
            AuthSource::ApiKey => "OpenAI API quota exhausted",
            AuthSource::ChatGpt => "ChatGPT quota exhausted",
        }
        .into(),
        resets_at,
        window: None,
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn cached_quota_includes_reset_headers_without_window() {
        let response = super::quota_response(
            tokio::time::Instant::now() + std::time::Duration::from_secs(3600),
            crate::config::codex_auth::AuthSource::ApiKey,
        );
        assert_eq!(response.status(), http::StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(
            response
                .headers()
                .get("x-should-retry")
                .and_then(|h| h.to_str().ok()),
            Some("false")
        );
        assert_eq!(
            response
                .headers()
                .get("anthropic-ratelimit-unified-status")
                .and_then(|h| h.to_str().ok()),
            Some("rejected")
        );
        assert!(
            response
                .headers()
                .contains_key("anthropic-ratelimit-unified-reset")
        );
        assert!(
            !response
                .headers()
                .contains_key("anthropic-ratelimit-unified-representative-claim")
        );
    }
}
