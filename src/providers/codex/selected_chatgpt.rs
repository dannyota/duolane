use std::sync::Arc;

use axum::response::Response;

use super::{
    CodexAccountChanged, CodexProvider,
    api::SendEvidence,
    client::CodexError,
    error_response::map_codex_error_to_response,
    request_state::apply_model_lane_for_request,
    search,
    source_selector::AttemptFailure,
    sources::{FailureKind, SourceAttempt, SourceFailure},
    translate::model_allowlist::ResolvedModel,
};
use crate::{
    anthropic::schema::MessagesRequest, config, provider::RequestContext,
    request_identity::ConversationIdentity,
};

impl CodexProvider {
    pub(super) async fn handle_messages_inner(
        &self,
        body: MessagesRequest,
        ctx: RequestContext,
        conversation_identity: Option<ConversationIdentity>,
    ) -> Response {
        let model = body.model.as_deref().unwrap_or("opus");
        let mut resolved =
            super::translate::model_allowlist::resolve_model_request_for_codex_request(
                model,
                !body.bypass_provider_model_override,
            );
        if let Err(e) = resolved.assert_allowed() {
            return crate::anthropic::error::json_error(
                http::StatusCode::BAD_REQUEST,
                "invalid_request_error",
                format!(
                    "Model \"{model}\" resolves to unsupported model \"{}\"",
                    e.model
                ),
            );
        }
        if !search::is_standalone_search_request(&body) {
            apply_model_lane_for_request(
                &mut resolved,
                &body,
                config::codex_full_lane().unwrap_or(true),
            );
        }
        if let Err(e) = resolved.assert_allowed() {
            return crate::anthropic::error::json_error(
                http::StatusCode::BAD_REQUEST,
                "invalid_request_error",
                format!(
                    "Model \"{model}\" resolves to unsupported model \"{}\"",
                    e.model
                ),
            );
        }
        let selection = match super::access_program::snapshot().await {
            Ok(selection) => selection,
            Err(error) => return error.response(),
        };
        let bound = match self.bind().await {
            Ok(bound) => bound,
            Err(failure) => return map_codex_error_to_response(&CodexError::selection(&failure)),
        };
        bound
            .handle_messages_resolved(&body, ctx, conversation_identity, resolved, selection)
            .await
    }

    pub(super) async fn handle_messages_resolved(
        &self,
        body: &MessagesRequest,
        ctx: RequestContext,
        conversation_identity: Option<ConversationIdentity>,
        mut resolved: ResolvedModel,
        selection: config::CodexAccessProgram,
    ) -> Response {
        let standalone_search = search::is_standalone_search_request(body);
        let use_responses_lite = !standalone_search
            && apply_model_lane_for_request(
                &mut resolved,
                body,
                config::codex_full_lane().unwrap_or(true),
            );
        let access_programs = if standalone_search {
            None
        } else {
            let catalog = super::translate::model_catalog::catalog_model(&resolved.model);
            match super::access_program::resolve_access_program(
                selection,
                catalog
                    .as_ref()
                    .and_then(|model| model.available_cyber_access_programs.as_deref()),
            ) {
                Ok(programs) => programs,
                Err(error) => {
                    return crate::anthropic::error::json_error(
                        http::StatusCode::BAD_REQUEST,
                        "invalid_request_error",
                        error.to_string(),
                    );
                }
            }
        };
        resolved.log_pin_fallbacks();
        let base = config::codex_base_instructions()
            .then(|| super::translate::model_catalog::base_instructions(&resolved.model))
            .flatten();
        let configured_transport = config::codex_transport();
        let websocket_sent = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let compaction_websocket_sent = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let handle_for_account = |ctx, conversation_identity| {
            self.handle_messages_for_account(
                body,
                ctx,
                conversation_identity,
                &resolved,
                base.as_deref(),
                standalone_search,
                use_responses_lite,
                configured_transport,
                access_programs,
                websocket_sent.clone(),
                compaction_websocket_sent.clone(),
            )
        };
        let response = handle_for_account(ctx.clone(), conversation_identity.clone()).await;
        if !should_rebind(&ctx, &response) {
            return response;
        }
        handle_for_account(ctx, conversation_identity).await
    }

    #[allow(clippy::result_large_err)]
    pub async fn tracked_messages_attempt(
        &self,
        body: &MessagesRequest,
        identity: Option<ConversationIdentity>,
        resolved: ResolvedModel,
        attempt: &SourceAttempt,
    ) -> Result<Response, AttemptFailure<Response>> {
        let selection = match super::access_program::snapshot().await {
            Ok(selection) => selection,
            Err(error) => return finish_tracked_response(error.response(), body.stream, attempt),
        };
        self.tracked_messages_attempt_with_program(body, identity, resolved, attempt, selection)
            .await
    }

    #[allow(clippy::result_large_err)]
    pub(super) async fn tracked_messages_attempt_with_program(
        &self,
        body: &MessagesRequest,
        identity: Option<ConversationIdentity>,
        resolved: ResolvedModel,
        attempt: &SourceAttempt,
        selection: config::CodexAccessProgram,
    ) -> Result<Response, AttemptFailure<Response>> {
        let response = self
            .handle_messages_resolved(body, attempt.context.clone(), identity, resolved, selection)
            .await;
        finish_tracked_response(response, body.stream, attempt)
    }
}

fn should_rebind(ctx: &RequestContext, response: &Response) -> bool {
    !ctx.recovery_budget.hosted() && response.extensions().get::<CodexAccountChanged>().is_some()
}

#[allow(clippy::result_large_err)]
fn finish_tracked_response(
    response: Response,
    stream: bool,
    attempt: &SourceAttempt,
) -> Result<Response, AttemptFailure<Response>> {
    if let Some(failure) = response.extensions().get::<Arc<SourceFailure>>() {
        let failure = SourceFailure {
            kind: failure.kind,
            send: failure.send,
            error: failure.error.clone(),
            credential: failure.credential,
        };
        return Err(AttemptFailure {
            failure,
            response: Some(response),
        });
    }
    if response.status().is_success() {
        if !stream {
            attempt.gate.mark_committed();
        }
        return Ok(response);
    }
    Err(AttemptFailure {
        failure: SourceFailure {
            kind: FailureKind::Final,
            send: SendEvidence::OutcomeUnknown,
            credential: None,
            error: CodexError::new(response.status().as_u16(), "Codex request failed".into()),
        },
        response: Some(response),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::codex_auth::AuthSource;
    use crate::providers::codex::{
        error_response::map_codex_error_to_response,
        live_completion::empty_buffered_completion_error, sources::ReplayGate,
    };

    #[tokio::test]
    async fn access_program_snapshot_survives_recovery() {
        use super::super::client_test_support::{
            against_mock, assert_no_queued_connection, authenticated_http_test_client,
            read_http_request,
        };
        use super::super::provider_test_support::live_test_context;
        use tokio::io::AsyncWriteExt;
        unsafe {
            std::env::set_var("DUOLANE_CODEX_ACCESS_PROGRAM", "standard");
            std::env::set_var("DUOLANE_CODEX_TRANSPORT", "http");
        }
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            for attempt in 0..2 {
                let (mut socket, _) = listener.accept().await.unwrap();
                let request = read_http_request(&mut socket).await;
                let offset = request
                    .windows(4)
                    .position(|bytes| bytes == b"\r\n\r\n")
                    .unwrap()
                    + 4;
                let payload: serde_json::Value =
                    serde_json::from_slice(&request[offset..]).unwrap();
                assert!(payload["access_programs"]["cyber"] == "standard");
                let (status, body) = if attempt == 0 {
                    unsafe {
                        std::env::set_var("DUOLANE_CODEX_ACCESS_PROGRAM", "server-default");
                    }
                    ("503 Service Unavailable", "temporary")
                } else {
                    (
                        "200 OK",
                        "data: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"type\":\"message\"}}\n\ndata: {\"type\":\"response.output_text.delta\",\"output_index\":0,\"delta\":\"hello\"}\n\ndata: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"type\":\"message\"}}\n\ndata: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_1\",\"usage\":{\"input_tokens\":5,\"output_tokens\":2}}}\n\n",
                    )
                };
                let headers = format!(
                    "HTTP/1.1 {status}\r\ncontent-length: {}\r\nretry-after: 0\r\nconnection: close\r\n\r\n",
                    body.len()
                );
                socket.write_all(headers.as_bytes()).await.unwrap();
                socket.write_all(body.as_bytes()).await.unwrap();
            }
            listener
        });
        let client = authenticated_http_test_client(format!("http://{address}/responses"));
        let provider = CodexProvider::with_client(Arc::new(client));
        let body = serde_json::from_value(serde_json::json!({"model":"gpt-5.6-sol", "max_tokens":32, "messages":[{"role":"user", "content":"hello"}]})).unwrap();
        let (response, listener) = against_mock(
            server,
            provider.handle_messages_inner(body, live_test_context("recovery-program"), None),
        )
        .await;
        assert_eq!(response.status(), http::StatusCode::OK);
        assert_no_queued_connection(&listener);
    }

    #[tokio::test]
    async fn access_program_stream_handshake_unauthorized_never_refreshes() {
        use super::super::client_test_support::{
            against_mock, assert_no_queued_connection, authenticated_http_test_client,
            read_http_request,
        };
        use super::super::provider_test_support::live_test_context;
        use tokio::io::AsyncWriteExt;
        unsafe {
            std::env::set_var("DUOLANE_CODEX_TRANSPORT", "websocket");
        }
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let _ = read_http_request(&mut socket).await;
            let body =
                br#"{"error":{"code":"access_program_not_enabled","message":"policy denied"}}"#;
            socket.write_all(format!("HTTP/1.1 401 Unauthorized\r\ncontent-length: {}\r\nconnection: close\r\n\r\n", body.len()).as_bytes()).await.unwrap();
            socket.write_all(body).await.unwrap();
            listener
        });
        let provider = CodexProvider::with_client(Arc::new(authenticated_http_test_client(
            format!("http://{address}/responses"),
        )));
        let body = serde_json::from_value(serde_json::json!({"model":"gpt-5.6-sol", "stream":true, "max_tokens":32, "messages":[{"role":"user", "content":"hello"}]})).unwrap();
        let (response, listener) = against_mock(
            server,
            provider.handle_messages_inner(body, live_test_context("handshake-401-policy"), None),
        )
        .await;
        assert_eq!(response.status(), http::StatusCode::UNAUTHORIZED);
        let bytes = axum::body::to_bytes(response.into_body(), 65536)
            .await
            .unwrap();
        let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(value["error"]["message"], "policy denied");
        assert_no_queued_connection(&listener);
    }

    #[tokio::test]
    async fn access_program_exact_cap_handshake_denial_stops_auto_fallback() {
        use super::super::client_test_support::{
            against_mock, assert_no_queued_connection, authenticated_http_test_client,
            read_http_request,
        };
        use super::super::provider_test_support::live_test_context;
        use tokio::io::AsyncWriteExt;
        unsafe {
            std::env::set_var("DUOLANE_CODEX_TRANSPORT", "auto");
        }
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let _ = read_http_request(&mut socket).await;
            let mut body =
                br#"{"error":{"code":"access_program_not_enabled","message":"policy denied"}}"#
                    .to_vec();
            body.resize(1024, b' ');
            socket
                .write_all(
                    format!(
                        "HTTP/1.1 403 Forbidden\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                        body.len()
                    )
                    .as_bytes(),
                )
                .await
                .unwrap();
            socket.write_all(&body).await.unwrap();
            listener
        });
        let provider = CodexProvider::with_client(Arc::new(authenticated_http_test_client(
            format!("http://{address}/responses"),
        )));
        let body = serde_json::from_value(serde_json::json!({"model":"gpt-5.6-sol", "stream":true, "max_tokens":32, "messages":[{"role":"user", "content":"hello"}]})).unwrap();
        let (response, listener) = against_mock(
            server,
            provider.handle_messages_inner(body, live_test_context("handshake-cap-policy"), None),
        )
        .await;
        assert_eq!(response.status(), http::StatusCode::FORBIDDEN);
        let bytes = axum::body::to_bytes(response.into_body(), 65536)
            .await
            .unwrap();
        let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(value["error"]["message"], "policy denied");
        assert_no_queued_connection(&listener);
    }

    #[tokio::test]
    async fn access_program_chunked_denial_is_final_for_messages_and_compaction() {
        use super::super::client_test_support::{
            against_mock, assert_no_queued_connection, authenticated_http_test_client,
            read_http_request,
        };
        use super::super::provider_test_support::live_test_context;
        use tokio::io::AsyncWriteExt;
        unsafe {
            std::env::set_var("DUOLANE_CODEX_TRANSPORT", "http");
            std::env::set_var("DUOLANE_CODEX_SERVER_COMPACTION", "true");
        }
        for compact in [false, true] {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let server = tokio::spawn(async move {
                let (mut socket, _) = listener.accept().await.unwrap();
                let _ = read_http_request(&mut socket).await;
                let frame: &[u8] = if compact {
                    b"data: {\"type\":\"response.failed\",\"response\":{\"status\":\"failed\",\"error\":{\"status\":503,\"code\":\"cyber_policy\",\"message\":\"policy denied\"}}}\n\n"
                } else {
                    b"data: {\"type\":\"response.failed\",\"response\":{\"status\":\"failed\",\"error\":{\"code\":\"cyber_policy\",\"message\":\"policy denied\"}}}\n\n"
                };
                socket.write_all(b"HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\nconnection: close\r\n\r\n").await.unwrap();
                socket
                    .write_all(format!("{:x}\r\n", frame.len()).as_bytes())
                    .await
                    .unwrap();
                socket.write_all(frame).await.unwrap();
                socket.write_all(b"\r\n").await.unwrap();
                listener
            });
            let provider = CodexProvider::with_client(Arc::new(authenticated_http_test_client(
                format!("http://{address}/responses"),
            )));
            let mut body = serde_json::json!({"model":"gpt-5.6-sol", "max_tokens":32, "messages":[{"role":"user", "content":"hello"}]});
            if compact {
                body["system"] = serde_json::json!(
                    "You are a helpful AI assistant tasked with summarizing conversations."
                );
            }
            let body = serde_json::from_value(body).unwrap();
            let (response, listener) = against_mock(
                server,
                provider.handle_messages_inner(
                    body,
                    live_test_context(if compact {
                        "chunk-policy-compact"
                    } else {
                        "chunk-policy-message"
                    }),
                    None,
                ),
            )
            .await;
            assert_eq!(
                response.status(),
                if compact {
                    http::StatusCode::SERVICE_UNAVAILABLE
                } else {
                    http::StatusCode::BAD_REQUEST
                }
            );
            let bytes = axum::body::to_bytes(response.into_body(), 65536)
                .await
                .unwrap();
            let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(value["error"]["message"], "policy denied");
            assert_no_queued_connection(&listener);
        }
    }

    #[tokio::test]
    async fn access_program_websocket_handshake_denial_is_final() {
        use super::super::client_test_support::{
            against_mock, assert_no_queued_connection, authenticated_http_test_client,
            read_http_request,
        };
        use super::super::provider_test_support::live_test_context;
        use tokio::io::AsyncWriteExt;
        unsafe {
            std::env::set_var("DUOLANE_CODEX_TRANSPORT", "auto");
        }
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let _ = read_http_request(&mut socket).await;
            let body = br#"{"error":{"code":"unsupported_access_program","message":"denied"}}"#;
            let headers = format!(
                "HTTP/1.1 403 Forbidden\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                body.len()
            );
            socket.write_all(headers.as_bytes()).await.unwrap();
            socket.write_all(body).await.unwrap();
            listener
        });
        let provider = CodexProvider::with_client(Arc::new(authenticated_http_test_client(
            format!("http://{address}/responses"),
        )));
        let body = serde_json::from_value(serde_json::json!({"model":"gpt-5.6-sol", "max_tokens":32, "messages":[{"role":"user", "content":"hello"}]})).unwrap();
        let (response, listener) = against_mock(
            server,
            provider.handle_messages_inner(body, live_test_context("handshake-policy"), None),
        )
        .await;
        assert!(!response.status().is_success());
        assert_no_queued_connection(&listener);
    }

    #[tokio::test]
    async fn access_program_websocket_denial_is_final() {
        use super::super::client_test_support::{
            against_mock, assert_no_queued_connection, authenticated_http_test_client,
        };
        use super::super::provider_test_support::{
            emit_live_event, live_test_context, next_live_websocket_request,
        };
        unsafe {
            std::env::set_var("DUOLANE_CODEX_TRANSPORT", "websocket");
        }
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (socket, _) = listener.accept().await.unwrap();
            let mut websocket = tokio_tungstenite::accept_async(socket).await.unwrap();
            let request = next_live_websocket_request(&mut websocket).await;
            assert!(request["access_programs"]["cyber"] == "standard");
            emit_live_event(&mut websocket, &serde_json::json!({"type":"response.failed", "response":{"status":"failed", "error":{"status":503, "type":"unsupported_access_program", "message":"denied"}}})).await;
            listener
        });
        let provider = CodexProvider::with_client(Arc::new(authenticated_http_test_client(
            format!("http://{address}/responses"),
        )));
        let body = serde_json::from_value(serde_json::json!({"model":"gpt-5.6-sol", "max_tokens":32, "messages":[{"role":"user", "content":"hello"}]})).unwrap();
        let (response, listener) = against_mock(
            server,
            provider.handle_messages_inner(body, live_test_context("websocket-policy"), None),
        )
        .await;
        assert!(!response.status().is_success());
        assert_no_queued_connection(&listener);
    }

    #[tokio::test]
    async fn access_program_unrelated_compaction_error_allows_summary() {
        use super::super::client_test_support::{
            against_mock, assert_no_queued_connection, authenticated_http_test_client,
            read_http_request,
        };
        use super::super::provider_test_support::live_test_context;
        use tokio::io::AsyncWriteExt;
        unsafe {
            std::env::set_var("DUOLANE_CODEX_SERVER_COMPACTION", "true");
            std::env::set_var("DUOLANE_CODEX_TRANSPORT", "http");
        }
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            for attempt in 0..2 {
                let (mut socket, _) = listener.accept().await.unwrap();
                let _ = read_http_request(&mut socket).await;
                let (status, body) = if attempt == 0 {
                    (
                        "400 Bad Request",
                        "{\"error\":{\"code\":\"invalid_request\",\"message\":\"invalid\"}}",
                    )
                } else {
                    (
                        "200 OK",
                        "data: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"type\":\"message\"}}\n\ndata: {\"type\":\"response.output_text.delta\",\"output_index\":0,\"delta\":\"hello\"}\n\ndata: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"type\":\"message\"}}\n\ndata: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_1\",\"usage\":{\"input_tokens\":5,\"output_tokens\":2}}}\n\n",
                    )
                };
                let headers = format!(
                    "HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                    body.len()
                );
                socket.write_all(headers.as_bytes()).await.unwrap();
                socket.write_all(body.as_bytes()).await.unwrap();
            }
            listener
        });
        let provider = CodexProvider::with_client(Arc::new(authenticated_http_test_client(
            format!("http://{address}/responses"),
        )));
        let body = serde_json::from_value(serde_json::json!({"model":"gpt-5.6-sol", "max_tokens":32, "system":"You are a helpful AI assistant tasked with summarizing conversations.", "messages":[{"role":"user", "content":"hello"}]})).unwrap();
        let (response, listener) = against_mock(
            server,
            provider.handle_messages_inner(body, live_test_context("compact-unrelated"), None),
        )
        .await;
        assert_eq!(response.status(), http::StatusCode::OK);
        assert_no_queued_connection(&listener);
    }

    #[tokio::test]
    async fn access_program_compaction_denial_stops_messages() {
        use super::super::client_test_support::{
            against_mock, assert_no_queued_connection, authenticated_http_test_client,
            read_http_request,
        };
        use super::super::provider_test_support::live_test_context;
        use tokio::io::AsyncWriteExt;
        unsafe {
            std::env::set_var("DUOLANE_CODEX_SERVER_COMPACTION", "true");
            std::env::set_var("DUOLANE_CODEX_TRANSPORT", "http");
        }
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let _ = read_http_request(&mut socket).await;
            let body = br#"{"error":{"code":"cyber_policy","message":"denied"}}"#;
            let headers = format!(
                "HTTP/1.1 503 Service Unavailable\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                body.len()
            );
            socket.write_all(headers.as_bytes()).await.unwrap();
            socket.write_all(body).await.unwrap();
            listener
        });
        let client = authenticated_http_test_client(format!("http://{address}/responses"));
        let provider = CodexProvider::with_client(Arc::new(client));
        let body = serde_json::from_value(serde_json::json!({"model":"gpt-5.6-sol", "max_tokens":32, "system":"You are a helpful AI assistant tasked with summarizing conversations.", "messages":[{"role":"user", "content":"hello"}]})).unwrap();
        let (response, listener) = against_mock(
            server,
            provider.handle_messages_inner(body, live_test_context("compact-policy"), None),
        )
        .await;
        assert_eq!(response.status(), http::StatusCode::SERVICE_UNAVAILABLE);
        assert_no_queued_connection(&listener);
    }

    #[test]
    fn hosted_execution_vetoes_account_rebind() {
        let context = super::super::client_test_support::http_test_context();
        let mut response = crate::anthropic::error::json_error(
            http::StatusCode::CONFLICT,
            "api_error",
            "account changed",
        );
        response.extensions_mut().insert(CodexAccountChanged);
        assert!(should_rebind(&context, &response));
        let gate = ReplayGate::new(true);
        let attempt = SourceAttempt::new(AuthSource::ChatGpt, &context, gate.clone());
        assert!(should_rebind(&attempt.context, &response));
        gate.mark_hosted();
        assert!(!should_rebind(&attempt.context, &response));
    }

    #[test]
    fn compaction_error_retains_typed_quota_and_response_headers() {
        let context = super::super::client_test_support::http_test_context();
        let attempt = SourceAttempt::new(AuthSource::ChatGpt, &context, ReplayGate::new(false));
        let id = super::super::sources::CredentialId::for_chatgpt_auth(
            &super::super::client_test_support::http_test_auth(),
        );
        attempt.context.recovery_budget.stamp(
            FailureKind::UsageLimit,
            SendEvidence::DeniedBeforeExecution,
            Some(id),
        );
        let mut error = CodexError::new(429, "quota".into());
        error.usage_limit = Some(Box::new(super::super::events::CodexUsageLimit {
            message: "quota".into(),
            resets_at: Some(2_000_000_000),
            window: None,
        }));
        let response =
            super::super::live_response::tracked_error_response(&attempt.context, &error);
        assert_eq!(response.status(), http::StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(
            response
                .headers()
                .get("anthropic-ratelimit-unified-reset")
                .and_then(|v| v.to_str().ok()),
            Some("2000000000")
        );
        let failure = response.extensions().get::<Arc<SourceFailure>>().unwrap();
        assert!(failure.kind == FailureKind::UsageLimit);
        assert!(failure.send == SendEvidence::DeniedBeforeExecution);
        assert!(failure.credential == Some(id));
        let untracked = super::super::live_response::tracked_error_response(&context, &error);
        assert_eq!(untracked.status(), response.status());
        assert_eq!(untracked.headers(), response.headers());
        assert!(untracked.extensions().get::<Arc<SourceFailure>>().is_none());
    }

    #[test]
    fn compaction_recovery_exhaustion_retains_recorded_cause() {
        let context = super::super::client_test_support::http_test_context();
        let attempt = SourceAttempt::new(AuthSource::ChatGpt, &context, ReplayGate::new(false));
        let id = super::super::sources::CredentialId::for_chatgpt_auth(
            &super::super::client_test_support::http_test_auth(),
        );
        attempt.context.recovery_budget.stamp(
            FailureKind::TransientExhausted,
            SendEvidence::OutcomeUnknown,
            Some(id),
        );
        let cause = CodexError::new(503, "temporary failure".into());
        attempt.context.recovery_budget.record_cause(&cause);
        let response = super::super::live_response::tracked_error_response(
            &attempt.context,
            &CodexError::recovery_exhausted(),
        );
        let failure = response.extensions().get::<Arc<SourceFailure>>().unwrap();
        assert!(failure.kind == FailureKind::TransientExhausted);
        assert_eq!(failure.error.status, 503);
        assert_eq!(failure.error.message, "temporary failure");
        assert!(failure.credential == Some(id));
    }

    #[test]
    fn unproven_errors_and_empty_completion_are_never_replayable() {
        for response in [
            crate::anthropic::error::json_error(
                http::StatusCode::TOO_MANY_REQUESTS,
                "rate_limit_error",
                "unproven",
            ),
            crate::anthropic::error::json_error(
                http::StatusCode::BAD_REQUEST,
                "invalid_request_error",
                "unproven",
            ),
            map_codex_error_to_response(&empty_buffered_completion_error()),
        ] {
            let status = response.status();
            let gate = ReplayGate::new(false);
            let context = super::super::client_test_support::http_test_context();
            let attempt = SourceAttempt::new(AuthSource::ChatGpt, &context, gate.clone());
            let failure = match finish_tracked_response(response, false, &attempt) {
                Err(failure) => failure,
                Ok(_) => panic!("expected final failure"),
            };
            assert!(failure.failure.kind == FailureKind::Final);
            assert!(failure.failure.send == SendEvidence::OutcomeUnknown);
            assert!(failure.failure.credential.is_none());
            assert!(!gate.may_switch(failure.failure.kind, failure.failure.send));
            assert_eq!(failure.response.unwrap().status(), status);
        }
    }
}
