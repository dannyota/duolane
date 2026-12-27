pub mod auth;
pub mod catalog;
mod cli;
pub mod client;
pub mod errors;
pub mod schema;
pub mod stream;
#[cfg(test)]
mod tests;
pub mod translate;

use std::sync::Arc;

use async_trait::async_trait;
use axum::response::{IntoResponse, Response};
use http::StatusCode;

use crate::anthropic::error::json_error;
use crate::anthropic::schema::{CountTokensResponse, MessagesRequest};
use crate::provider::{CliHandlers, Provider, RequestContext};
use crate::providers::reasoning_signature::ReasoningAccount;

use self::client::{GeminiClient, GeminiSession};
use self::translate::estimate_tokens;

const ROUTE_OFF_MESSAGE: &str =
    "Gemini route is off; set gemini.enabled to true or DUOLANE_GEMINI=1 to enable it";
const LOGIN_HINT: &str = "run `duolane gemini auth login`";

pub struct GeminiProvider {
    client: Arc<GeminiClient>,
}

impl Default for GeminiProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl GeminiProvider {
    pub fn new() -> Self {
        Self {
            client: Arc::new(GeminiClient::new()),
        }
    }

    #[cfg(test)]
    pub(crate) fn with_client(client: Arc<GeminiClient>) -> Self {
        Self { client }
    }

    async fn handle_messages_inner(&self, body: MessagesRequest, ctx: RequestContext) -> Response {
        let off = || {
            local_error(
                StatusCode::BAD_REQUEST,
                "invalid_request_error",
                ROUTE_OFF_MESSAGE,
            )
        };
        if !crate::config::gemini_enabled() {
            return off();
        }
        let requested_model = body.model.clone().unwrap_or_default();
        let resolved = match catalog::resolve_request(&requested_model, &body) {
            Ok(resolved) => resolved,
            Err(message) => {
                return local_error(StatusCode::BAD_REQUEST, "invalid_request_error", &message);
            }
        };
        if let Some(monitor) = ctx.monitor.as_ref() {
            monitor.model_resolved(&ctx.req_id, &resolved.wire_model);
        }
        let session = match self.client.prepare().await {
            Ok(session) => session,
            Err(error) => return error.response(),
        };
        let reasoning = ReasoningAccount::for_gemini_project(&session.project);
        let request = match translate::translate_request(&body, &resolved.effort, &reasoning) {
            Ok(request) => request,
            Err(message) => {
                return local_error(StatusCode::BAD_REQUEST, "invalid_request_error", &message);
            }
        };
        let message_id = format!("msg_{}", uuid::Uuid::new_v4().simple());
        let model = if requested_model.is_empty() {
            &resolved.wire_model
        } else {
            &requested_model
        };
        self.execute(
            session,
            &resolved.wire_model,
            request,
            &message_id,
            model,
            body.stream,
            &ctx,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn execute(
        &self,
        mut session: GeminiSession,
        wire_model: &str,
        request: serde_json::Value,
        message_id: &str,
        model: &str,
        want_stream: bool,
        ctx: &RequestContext,
    ) -> Response {
        match self
            .client
            .execute(
                &mut session,
                wire_model,
                request,
                message_id,
                model,
                want_stream,
                ctx,
            )
            .await
        {
            Ok(response) => response,
            Err(error) => error.response(),
        }
    }

    fn count_tokens_response(&self, body: MessagesRequest, ctx: RequestContext) -> Response {
        if !crate::config::gemini_enabled() {
            return local_error(
                StatusCode::BAD_REQUEST,
                "invalid_request_error",
                ROUTE_OFF_MESSAGE,
            );
        }
        let requested_model = body.model.clone().unwrap_or_default();
        let resolved = match catalog::resolve_request(&requested_model, &body) {
            Ok(resolved) => resolved,
            Err(message) => {
                return local_error(StatusCode::BAD_REQUEST, "invalid_request_error", &message);
            }
        };
        if let Some(monitor) = ctx.monitor.as_ref() {
            monitor.model_resolved(&ctx.req_id, &resolved.wire_model);
        }
        let request = match translate::translate_request(
            &body,
            &resolved.effort,
            &ReasoningAccount::default(),
        ) {
            Ok(request) => request,
            Err(message) => {
                return local_error(StatusCode::BAD_REQUEST, "invalid_request_error", &message);
            }
        };
        let tokens = estimate_tokens(&request);
        if let Some(monitor) = ctx.monitor.as_ref() {
            monitor.usage_updated(&ctx.req_id, Some(tokens), None);
        }
        (
            StatusCode::OK,
            axum::Json(CountTokensResponse {
                input_tokens: tokens,
            }),
        )
            .into_response()
    }
}

fn local_error(status: StatusCode, kind: &'static str, message: &str) -> Response {
    let mut response = json_error(status, kind, message);
    response.headers_mut().insert(
        http::header::HeaderName::from_static("x-should-retry"),
        http::HeaderValue::from_static("false"),
    );
    response
}

#[async_trait]
impl Provider for GeminiProvider {
    fn name(&self) -> &'static str {
        "gemini"
    }

    fn supported_models(&self) -> Vec<String> {
        if !crate::config::gemini_enabled() {
            return Vec::new();
        }
        let mut models = Vec::new();
        for spec in &catalog::MODELS {
            models.push(spec.id.to_string());
            for alias in spec.aliases {
                models.push((*alias).to_string());
            }
        }
        models
    }

    fn missing_login_hint(&self) -> Option<&'static str> {
        if !crate::config::gemini_enabled() {
            return None;
        }
        match auth::load_login() {
            Ok(Some(_)) => None,
            _ => Some(LOGIN_HINT),
        }
    }

    fn cli(&self) -> &'static dyn CliHandlers {
        &GEMINI_CLI
    }

    async fn handle_messages(&self, body: MessagesRequest, ctx: RequestContext) -> Response {
        self.handle_messages_inner(body, ctx).await
    }

    async fn handle_count_tokens(&self, body: MessagesRequest, ctx: RequestContext) -> Response {
        self.count_tokens_response(body, ctx)
    }
}

pub struct GeminiCli;

pub static GEMINI_CLI: GeminiCli = GeminiCli;

impl CliHandlers for GeminiCli {
    fn login(&self) -> anyhow::Result<()> {
        cli::login(false)
    }

    fn device(&self) -> anyhow::Result<()> {
        cli::login(true)
    }

    fn status(&self) -> anyhow::Result<()> {
        cli::status()
    }

    fn logout(&self) -> anyhow::Result<()> {
        cli::logout()
    }
}

#[cfg(test)]
fn probe_translation(
    body: &MessagesRequest,
    effort: &catalog::EffortSelection,
    project: &str,
) -> Result<serde_json::Value, String> {
    translate::translate_request(body, effort, &ReasoningAccount::for_gemini_project(project))
}
