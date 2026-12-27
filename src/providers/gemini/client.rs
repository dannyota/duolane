use std::pin::Pin;
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};

use axum::body::Body;
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use futures_util::{Stream, StreamExt};
use http::{HeaderValue, StatusCode};
use ring::digest;
use serde_json::{Value, json};

use crate::provider::{MAX_BUFFERED_RESPONSE_BYTES, RequestContext};
use crate::providers::reasoning_signature::ReasoningAccount;

use super::auth::{AuthManager, GeminiLogin, LoginError};
use super::errors::{GeminiError, anthropic_error_type};
use super::stream::{
    FrameParser, GeminiStreamError, GeminiStreamErrorKind, GeminiTranslator,
    accumulate_anthropic_sse,
};
use super::translate::envelope;

const HEADER_TIMEOUT: Duration = Duration::from_secs(300);
const BODY_IDLE_TIMEOUT: Duration = Duration::from_secs(300);
const LOAD_ASSIST_TIMEOUT: Duration = Duration::from_secs(10);
const LOAD_ASSIST_LIMIT: usize = 1024 * 1024;
const ERROR_BODY_LIMIT: usize = 1024 * 1024;
const MAX_RETRIES: u32 = 3;
const MAX_EMPTY_RETRIES: u32 = 2;
const RETRY_WINDOW: Duration = Duration::from_secs(60);
const USER_AGENT: &str = concat!("duolane/", env!("CARGO_PKG_VERSION"));

struct ProjectCache {
    tag: String,
    project: String,
}

struct TosLatch {
    tag: String,
    message: String,
}

#[derive(Debug)]
pub struct GeminiSession {
    pub login: GeminiLogin,
    pub project: String,
}

pub struct GeminiClient {
    http: reqwest::Client,
    base_url: String,
    auth: AuthManager,
    project: Mutex<Option<ProjectCache>>,
    project_lock: tokio::sync::Mutex<()>,
    tos: Mutex<Option<TosLatch>>,
}

struct RetryBudget {
    attempts: u32,
    empty_attempts: u32,
    deadline: Option<Instant>,
}

impl RetryBudget {
    fn new() -> Self {
        Self {
            attempts: 0,
            empty_attempts: 0,
            deadline: None,
        }
    }

    fn try_retry(&mut self, delay: Duration, empty: bool) -> bool {
        let now = Instant::now();
        let deadline = *self.deadline.get_or_insert(now + RETRY_WINDOW);
        if self.attempts >= MAX_RETRIES
            || (empty && self.empty_attempts >= MAX_EMPTY_RETRIES)
            || now + delay >= deadline
        {
            return false;
        }
        self.attempts += 1;
        self.empty_attempts += u32::from(empty);
        true
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AttemptKind {
    Retryable,
    Empty,
    Authentication,
    Final,
}

struct AttemptError {
    error: GeminiError,
    kind: AttemptKind,
}

impl AttemptError {
    fn final_error(error: GeminiError) -> Self {
        Self {
            error,
            kind: AttemptKind::Final,
        }
    }

    fn retryable(error: GeminiError) -> Self {
        Self {
            error,
            kind: AttemptKind::Retryable,
        }
    }
}

type UpstreamStream = Pin<Box<dyn Stream<Item = Result<Bytes, reqwest::Error>> + Send>>;

impl Default for GeminiClient {
    fn default() -> Self {
        Self::new()
    }
}

impl GeminiClient {
    pub fn new() -> Self {
        let http = crate::tls::client_builder()
            .connect_timeout(Duration::from_secs(15))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .expect("failed to create Gemini HTTP client");
        Self::with_parts(
            http,
            crate::config::gemini_base_url(),
            AuthManager::from_environment(),
        )
    }

    pub(crate) fn with_parts(http: reqwest::Client, base_url: String, auth: AuthManager) -> Self {
        Self {
            http,
            base_url: base_url.trim_end_matches('/').to_string(),
            auth,
            project: Mutex::new(None),
            project_lock: tokio::sync::Mutex::new(()),
            tos: Mutex::new(None),
        }
    }

    fn endpoint(&self, method: &str) -> String {
        format!("{}/v1internal:{method}", self.base_url)
    }

    fn stream_url(&self) -> String {
        format!("{}?alt=sse", self.endpoint("streamGenerateContent"))
    }

    fn authorize(
        &self,
        builder: reqwest::RequestBuilder,
        token: &str,
    ) -> Result<reqwest::RequestBuilder, GeminiError> {
        let value = HeaderValue::from_str(&format!("Bearer {token}"))
            .map_err(|_| GeminiError::login_required())?;
        Ok(builder
            .header("authorization", value)
            .header("content-type", "application/json")
            .header("user-agent", USER_AGENT))
    }

    fn check_latch(&self, login: &GeminiLogin) -> Result<(), GeminiError> {
        let tag = token_tag(login.access_token());
        let latched = self
            .tos
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .filter(|latch| latch.tag == tag)
            .map(|latch| latch.message.clone());
        if let Some(message) = latched {
            return Err(GeminiError {
                status: 403,
                kind: "permission_error",
                message,
                retry_after: None,
                quota_reset: None,
                transient: false,
                tos_violation: true,
            });
        }
        Ok(())
    }

    fn latch_tos(&self, login: &GeminiLogin, error: &GeminiError) {
        if error.tos_violation {
            *self.tos.lock().unwrap_or_else(|e| e.into_inner()) = Some(TosLatch {
                tag: token_tag(login.access_token()),
                message: error.message.clone(),
            });
        }
    }

    fn auth_error(error: LoginError) -> GeminiError {
        match error {
            LoginError::Required => GeminiError::login_required(),
            LoginError::Unavailable => GeminiError::login_unavailable(error.message()),
        }
    }

    pub async fn prepare(&self) -> Result<GeminiSession, GeminiError> {
        let login = self.auth.login().await.map_err(Self::auth_error)?;
        self.check_latch(&login)?;
        match self.project_for(&login).await {
            Ok(project) => Ok(GeminiSession { login, project }),
            Err(error) if error.status == 401 => {
                let Some(new_login) = self
                    .auth
                    .renew_after_unauthorized(login.access_token())
                    .await
                    .map_err(Self::auth_error)?
                else {
                    return Err(GeminiError::login_required());
                };
                self.check_latch(&new_login)?;
                let project = self.project_for(&new_login).await.map_err(|error| {
                    if error.status == 401 {
                        GeminiError::login_required()
                    } else {
                        error
                    }
                })?;
                Ok(GeminiSession {
                    login: new_login,
                    project,
                })
            }
            Err(error) => Err(error),
        }
    }

    fn cached_project(&self, tag: &str) -> Option<String> {
        self.project
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .filter(|cache| cache.tag == tag)
            .map(|cache| cache.project.clone())
    }

    async fn project_for(&self, login: &GeminiLogin) -> Result<String, GeminiError> {
        self.check_latch(login)?;
        let tag = token_tag(login.access_token());
        if let Some(project) = self.cached_project(&tag) {
            return Ok(project);
        }
        let _guard = self.project_lock.lock().await;
        self.check_latch(login)?;
        if let Some(project) = self.cached_project(&tag) {
            return Ok(project);
        }
        let body = json!({
            "metadata": {
                "ideType": "IDE_UNSPECIFIED",
                "platform": "PLATFORM_UNSPECIFIED",
                "pluginType": "PLUGIN_UNSPECIFIED"
            }
        });
        let url = self.endpoint("loadCodeAssist");
        let body =
            serde_json::to_vec(&body).map_err(|_| GeminiError::internal("invalid request"))?;
        let mut budget = RetryBudget::new();
        let mut attempt = 0u32;
        loop {
            let result = tokio::time::timeout(LOAD_ASSIST_TIMEOUT, async {
                let request = self.authorize(self.http.post(&url), login.access_token())?;
                let response = request.body(body.clone()).send().await.map_err(|error| {
                    GeminiError::transport(format!("Gemini transport error: {error}"))
                })?;
                let status = response.status().as_u16();
                let body =
                    read_bounded(response, LOAD_ASSIST_LIMIT, "Gemini project lookup").await?;
                Ok::<_, GeminiError>((status, body))
            })
            .await;
            let (status, response_body) = match result {
                Ok(Ok(result)) => result,
                Ok(Err(error)) => {
                    if error.transient {
                        let delay = crate::retry::compute_backoff_delay(attempt, None);
                        if !delay.exceeds_budget
                            && budget.try_retry(Duration::from_millis(delay.wait_ms), false)
                        {
                            attempt += 1;
                            crate::retry::sleep(delay.wait_ms).await;
                            continue;
                        }
                    }
                    return Err(error);
                }
                Err(_) => {
                    let error = GeminiError::transport("Gemini project lookup timed out");
                    let delay = crate::retry::compute_backoff_delay(attempt, None);
                    if !delay.exceeds_budget
                        && budget.try_retry(Duration::from_millis(delay.wait_ms), false)
                    {
                        attempt += 1;
                        crate::retry::sleep(delay.wait_ms).await;
                        continue;
                    }
                    return Err(error);
                }
            };
            if (200..300).contains(&status) {
                let value: Value = serde_json::from_slice(&response_body).map_err(|_| {
                    GeminiError::internal("Gemini project lookup returned invalid JSON")
                })?;
                let project = match value.get("cloudaicompanionProject") {
                    Some(Value::String(project)) if !project.trim().is_empty() => {
                        project.trim().to_string()
                    }
                    Some(Value::Object(map)) => map
                        .get("id")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|project| !project.is_empty())
                        .map(str::to_string)
                        .ok_or_else(no_project)?,
                    _ => return Err(no_project()),
                };
                *self.project.lock().unwrap_or_else(|e| e.into_inner()) = Some(ProjectCache {
                    tag,
                    project: project.clone(),
                });
                return Ok(project);
            }
            let error = GeminiError::from_upstream(status, &response_body, SystemTime::now());
            self.latch_tos(login, &error);
            if error.transient {
                let delay = crate::retry::compute_backoff_delay(attempt, None);
                if !delay.exceeds_budget
                    && budget.try_retry(Duration::from_millis(delay.wait_ms), false)
                {
                    attempt += 1;
                    crate::retry::sleep(delay.wait_ms).await;
                    continue;
                }
            }
            return Err(error);
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn execute(
        &self,
        session: &mut GeminiSession,
        wire_model: &str,
        request: Value,
        message_id: &str,
        display_model: &str,
        want_stream: bool,
        ctx: &RequestContext,
    ) -> Result<Response, GeminiError> {
        let mut budget = RetryBudget::new();
        let mut auth_retried = false;
        let mut attempt = 0u32;
        loop {
            let outcome = self
                .send_once(
                    session,
                    wire_model,
                    &request,
                    message_id,
                    display_model,
                    want_stream,
                    ctx,
                )
                .await;
            match outcome {
                Ok(response) => return Ok(response),
                Err(failure) => match failure.kind {
                    AttemptKind::Authentication => {
                        if auth_retried {
                            return Err(failure.error);
                        }
                        auth_retried = true;
                        let Some(new_login) = self
                            .auth
                            .renew_after_unauthorized(session.login.access_token())
                            .await
                            .map_err(Self::auth_error)?
                        else {
                            return Err(GeminiError::login_required());
                        };
                        self.check_latch(&new_login)?;
                        let project = self.project_for(&new_login).await.map_err(|error| {
                            if error.status == 401 {
                                GeminiError::login_required()
                            } else {
                                error
                            }
                        })?;
                        if project != session.project {
                            return Err(GeminiError::account_changed());
                        }
                        session.login = new_login;
                    }
                    AttemptKind::Final => {
                        self.latch_tos(&session.login, &failure.error);
                        return Err(failure.error);
                    }
                    AttemptKind::Retryable | AttemptKind::Empty => {
                        let empty = failure.kind == AttemptKind::Empty;
                        let delay = crate::retry::compute_backoff_delay(
                            attempt,
                            failure.error.retry_after.as_deref(),
                        );
                        if delay.exceeds_budget
                            || !budget.try_retry(Duration::from_millis(delay.wait_ms), empty)
                        {
                            return Err(failure.error);
                        }
                        attempt += 1;
                        crate::retry::sleep(delay.wait_ms).await;
                    }
                },
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn send_once(
        &self,
        session: &GeminiSession,
        wire_model: &str,
        request: &Value,
        message_id: &str,
        display_model: &str,
        want_stream: bool,
        ctx: &RequestContext,
    ) -> Result<Response, AttemptError> {
        self.check_latch(&session.login)
            .map_err(AttemptError::final_error)?;
        let body = envelope(wire_model, &session.project, request.clone());
        let body_bytes = serde_json::to_vec(&body)
            .map_err(|_| AttemptError::final_error(GeminiError::internal("invalid request")))?;
        let url = self.stream_url();
        let builder = self
            .authorize(self.http.post(&url), session.login.access_token())
            .map_err(AttemptError::final_error)?;
        let response =
            match tokio::time::timeout(HEADER_TIMEOUT, builder.body(body_bytes).send()).await {
                Ok(Ok(response)) => response,
                Ok(Err(error)) => {
                    return Err(AttemptError::retryable(GeminiError::transport(format!(
                        "Gemini transport error: {error}"
                    ))));
                }
                Err(_) => {
                    return Err(AttemptError::retryable(GeminiError::transport(
                        "Timed out waiting for Gemini response headers",
                    )));
                }
            };
        let status = response.status().as_u16();
        if !(200..300).contains(&status) {
            let body = read_bounded(response, ERROR_BODY_LIMIT, "Gemini error body")
                .await
                .map_err(AttemptError::retryable)?;
            let error = GeminiError::from_upstream(status, &body, SystemTime::now());
            let kind = if error.status == 401 {
                AttemptKind::Authentication
            } else if error.transient {
                AttemptKind::Retryable
            } else {
                AttemptKind::Final
            };
            return Err(AttemptError { error, kind });
        }
        if let Some(monitor) = ctx.monitor.as_ref() {
            monitor.upstream_started(&ctx.req_id);
        }
        let account = ReasoningAccount::for_gemini_project(&session.project);
        let translator = GeminiTranslator::new(
            message_id,
            display_model,
            super::translate::estimate_tokens(request),
            account,
        );
        let stream: UpstreamStream = Box::pin(response.bytes_stream());
        if want_stream {
            self.stream_response(stream, translator, ctx).await
        } else {
            self.buffered_response(stream, translator, message_id, display_model, ctx)
                .await
        }
    }

    async fn stream_response(
        &self,
        mut stream: UpstreamStream,
        mut translator: GeminiTranslator,
        ctx: &RequestContext,
    ) -> Result<Response, AttemptError> {
        let mut parser = FrameParser::default();
        let mut initial = Vec::new();
        loop {
            let next = tokio::time::timeout(BODY_IDLE_TIMEOUT, stream.next()).await;
            let chunk = match next {
                Ok(Some(Ok(chunk))) => chunk,
                Ok(Some(Err(error))) => {
                    let error = GeminiError::transport(format!(
                        "Gemini transport error reading stream: {error}"
                    ));
                    if translator.has_content() {
                        let event = translator.error_chunk(
                            &error.message,
                            anthropic_error_type(error.status),
                            ctx.traffic.as_deref(),
                        );
                        initial.extend(event);
                        return Ok(stream_body(initial));
                    }
                    return Err(AttemptError::retryable(error));
                }
                Ok(None) => {
                    let frames = parser
                        .finish()
                        .map_err(|error| stream_attempt_error(&error, translator.has_content()))?;
                    let result = self.process_frames(frames, &mut translator, &mut initial, ctx);
                    match result {
                        Ok(committed) => {
                            if translator.is_finished() {
                                return Ok(stream_body(initial));
                            }
                            if committed && translator.has_content() {
                                let event = translator.error_chunk(
                                    "Gemini stream ended without a finish reason",
                                    "overloaded_error",
                                    ctx.traffic.as_deref(),
                                );
                                initial.extend(event);
                                return Ok(stream_body(initial));
                            }
                            return Err(AttemptError::retryable(GeminiError::transport(
                                "Gemini stream ended without a finish reason",
                            )));
                        }
                        Err(failure) => {
                            if translator.has_content() {
                                let event = translator.error_chunk(
                                    &failure.error.message,
                                    anthropic_error_type(failure.error.status),
                                    ctx.traffic.as_deref(),
                                );
                                initial.extend(event);
                                return Ok(stream_body(initial));
                            }
                            return Err(failure);
                        }
                    }
                }
                Err(_) => {
                    let error = GeminiError::transport(
                        "Timed out waiting for the next Gemini stream chunk",
                    );
                    if translator.has_content() {
                        let event = translator.error_chunk(
                            &error.message,
                            "overloaded_error",
                            ctx.traffic.as_deref(),
                        );
                        initial.extend(event);
                        return Ok(stream_body(initial));
                    }
                    return Err(AttemptError::retryable(error));
                }
            };
            let frames = match parser.push(&chunk) {
                Ok(frames) => frames,
                Err(error) => {
                    if translator.has_content() {
                        let event = translator.error_chunk(
                            &error.message,
                            anthropic_error_type(502),
                            ctx.traffic.as_deref(),
                        );
                        initial.extend(event);
                        return Ok(stream_body(initial));
                    }
                    return Err(stream_attempt_error(&error, false));
                }
            };
            let result = self.process_frames(frames, &mut translator, &mut initial, ctx);
            match result {
                Ok(committed) => {
                    if committed {
                        if translator.is_finished() {
                            return Ok(stream_body(initial));
                        }
                        return Ok(
                            self.stream_body_remaining(initial, stream, parser, translator, ctx)
                        );
                    }
                }
                Err(failure) => {
                    if translator.has_content() {
                        let event = translator.error_chunk(
                            &failure.error.message,
                            anthropic_error_type(failure.error.status),
                            ctx.traffic.as_deref(),
                        );
                        initial.extend(event);
                        return Ok(stream_body(initial));
                    }
                    return Err(failure);
                }
            }
        }
    }

    fn process_frames(
        &self,
        frames: Vec<String>,
        translator: &mut GeminiTranslator,
        initial: &mut Vec<u8>,
        ctx: &RequestContext,
    ) -> Result<bool, AttemptError> {
        for frame in frames {
            let frame = frame.trim();
            if frame.is_empty() || frame == "[DONE]" {
                continue;
            }
            let payload: Value = serde_json::from_str(frame).map_err(|_| {
                let error = GeminiStreamError {
                    kind: GeminiStreamErrorKind::Transient,
                    status: 502,
                    message: "Gemini stream contained invalid JSON".to_string(),
                };
                stream_attempt_error(&error, translator.has_content())
            })?;
            if let Some(monitor) = ctx.monitor.as_ref() {
                monitor.first_upstream_event(&ctx.req_id);
            }
            match translator.accept(&payload, ctx.traffic.as_deref()) {
                Ok(bytes) => {
                    initial.extend(bytes);
                    if let Some(monitor) = ctx.monitor.as_ref()
                        && translator.has_content()
                    {
                        monitor.generation_started(&ctx.req_id);
                    }
                }
                Err(error) => {
                    return Err(stream_attempt_error(&error, translator.has_content()));
                }
            }
        }
        Ok(translator.has_content())
    }

    fn stream_body_remaining(
        &self,
        initial: Vec<u8>,
        mut stream: UpstreamStream,
        mut parser: FrameParser,
        mut translator: GeminiTranslator,
        ctx: &RequestContext,
    ) -> Response {
        let (sender, receiver) = tokio::sync::mpsc::channel::<Result<Bytes, std::io::Error>>(8);
        let traffic = ctx.traffic.clone();
        tokio::spawn(async move {
            if !initial.is_empty() && sender.send(Ok(Bytes::from(initial))).await.is_err() {
                return;
            }
            loop {
                if translator.is_finished() {
                    return;
                }
                let next = tokio::time::timeout(BODY_IDLE_TIMEOUT, stream.next()).await;
                let bytes = match next {
                    Ok(Some(Ok(bytes))) => bytes,
                    Ok(Some(Err(error))) => {
                        let event = translator.error_chunk(
                            &format!("Gemini transport error reading stream: {error}"),
                            "overloaded_error",
                            traffic.as_deref(),
                        );
                        let _ = sender.send(Ok(Bytes::from(event))).await;
                        return;
                    }
                    Ok(None) => {
                        let frames = match parser.finish() {
                            Ok(frames) => frames,
                            Err(error) => {
                                let event = translator.error_chunk(
                                    &error.message,
                                    anthropic_error_type(502),
                                    traffic.as_deref(),
                                );
                                let _ = sender.send(Ok(Bytes::from(event))).await;
                                return;
                            }
                        };
                        for frame in frames {
                            let frame = frame.trim();
                            if frame.is_empty() || frame == "[DONE]" {
                                continue;
                            }
                            let payload = match serde_json::from_str::<Value>(frame) {
                                Ok(payload) => payload,
                                Err(_) => {
                                    let event = translator.error_chunk(
                                        "Gemini stream contained invalid JSON",
                                        "api_error",
                                        traffic.as_deref(),
                                    );
                                    let _ = sender.send(Ok(Bytes::from(event))).await;
                                    return;
                                }
                            };
                            match translator.accept(&payload, traffic.as_deref()) {
                                Ok(out) if !out.is_empty() => {
                                    if sender.send(Ok(Bytes::from(out))).await.is_err() {
                                        return;
                                    }
                                }
                                Ok(_) => {}
                                Err(error) => {
                                    let event = translator.error_chunk(
                                        &error.message,
                                        anthropic_error_type(error.status),
                                        traffic.as_deref(),
                                    );
                                    let _ = sender.send(Ok(Bytes::from(event))).await;
                                    return;
                                }
                            }
                        }
                        if !translator.is_finished() {
                            let event = translator.error_chunk(
                                "Gemini stream ended without a finish reason",
                                "overloaded_error",
                                traffic.as_deref(),
                            );
                            let _ = sender.send(Ok(Bytes::from(event))).await;
                        }
                        return;
                    }
                    Err(_) => {
                        let event = translator.error_chunk(
                            "Timed out waiting for the next Gemini stream chunk",
                            "overloaded_error",
                            traffic.as_deref(),
                        );
                        let _ = sender.send(Ok(Bytes::from(event))).await;
                        return;
                    }
                };
                let frames = match parser.push(&bytes) {
                    Ok(frames) => frames,
                    Err(error) => {
                        let event = translator.error_chunk(
                            &error.message,
                            anthropic_error_type(502),
                            traffic.as_deref(),
                        );
                        let _ = sender.send(Ok(Bytes::from(event))).await;
                        return;
                    }
                };
                for frame in frames {
                    let frame = frame.trim();
                    if frame.is_empty() || frame == "[DONE]" {
                        continue;
                    }
                    let payload = match serde_json::from_str::<Value>(frame) {
                        Ok(payload) => payload,
                        Err(_) => {
                            let event = translator.error_chunk(
                                "Gemini stream contained invalid JSON",
                                "api_error",
                                traffic.as_deref(),
                            );
                            let _ = sender.send(Ok(Bytes::from(event))).await;
                            return;
                        }
                    };
                    match translator.accept(&payload, traffic.as_deref()) {
                        Ok(out) if !out.is_empty() => {
                            if sender.send(Ok(Bytes::from(out))).await.is_err() {
                                return;
                            }
                        }
                        Ok(_) => {}
                        Err(error) => {
                            let event = translator.error_chunk(
                                &error.message,
                                anthropic_error_type(error.status),
                                traffic.as_deref(),
                            );
                            let _ = sender.send(Ok(Bytes::from(event))).await;
                            return;
                        }
                    }
                }
            }
        });
        let body = futures_util::stream::unfold(receiver, |mut receiver| async move {
            receiver.recv().await.map(|item| (item, receiver))
        });
        let mut response = Response::new(Body::from_stream(body));
        response.headers_mut().insert(
            http::header::CONTENT_TYPE,
            HeaderValue::from_static("text/event-stream"),
        );
        response.headers_mut().insert(
            http::header::CACHE_CONTROL,
            HeaderValue::from_static("no-cache"),
        );
        response
    }

    async fn buffered_response(
        &self,
        mut stream: UpstreamStream,
        mut translator: GeminiTranslator,
        message_id: &str,
        display_model: &str,
        ctx: &RequestContext,
    ) -> Result<Response, AttemptError> {
        let mut parser = FrameParser::default();
        let mut output = Vec::new();
        loop {
            let next = tokio::time::timeout(BODY_IDLE_TIMEOUT, stream.next()).await;
            let frames = match next {
                Ok(Some(Ok(chunk))) => parser
                    .push(&chunk)
                    .map_err(|error| stream_attempt_error(&error, translator.has_content()))?,
                Ok(Some(Err(error))) => {
                    let error = GeminiError::transport(format!(
                        "Gemini transport error reading stream: {error}"
                    ));
                    if translator.has_content() {
                        return Err(AttemptError::final_error(error));
                    }
                    return Err(AttemptError::retryable(error));
                }
                Ok(None) => {
                    let mut frames = parser
                        .finish()
                        .map_err(|error| stream_attempt_error(&error, translator.has_content()))?;
                    for frame in frames.drain(..) {
                        process_buffered_frame(&frame, &mut translator, &mut output, ctx)?;
                    }
                    break;
                }
                Err(_) => {
                    let error = GeminiError::transport(
                        "Timed out waiting for the next Gemini stream chunk",
                    );
                    if translator.has_content() {
                        return Err(AttemptError::final_error(error));
                    }
                    return Err(AttemptError::retryable(error));
                }
            };
            for frame in frames {
                process_buffered_frame(&frame, &mut translator, &mut output, ctx)?;
            }
            if translator.is_finished() {
                break;
            }
        }
        if !translator.is_finished() {
            return Err(stream_attempt_error(
                &GeminiStreamError {
                    kind: GeminiStreamErrorKind::Transient,
                    status: 502,
                    message: "Gemini stream ended without a finish reason".to_string(),
                },
                translator.has_content(),
            ));
        }
        if output.len() > MAX_BUFFERED_RESPONSE_BYTES {
            return Err(AttemptError::final_error(GeminiError {
                status: 502,
                kind: "api_error",
                message: "Gemini response exceeded the size limit".to_string(),
                retry_after: None,
                quota_reset: None,
                transient: false,
                tos_violation: false,
            }));
        }
        let value = accumulate_anthropic_sse(&output, message_id, display_model)
            .map_err(|error| stream_attempt_error(&error, true))?;
        Ok((
            StatusCode::OK,
            [(http::header::CONTENT_TYPE, "application/json")],
            axum::Json(value),
        )
            .into_response())
    }
}

fn no_project() -> GeminiError {
    GeminiError {
        status: 403,
        kind: "permission_error",
        message: "Gemini login has no project; open agy once, then retry.".to_string(),
        retry_after: None,
        quota_reset: None,
        transient: false,
        tos_violation: false,
    }
}

fn token_tag(token: &str) -> String {
    digest::digest(&digest::SHA256, token.as_bytes())
        .as_ref()
        .iter()
        .take(8)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

async fn read_bounded(
    response: reqwest::Response,
    limit: usize,
    label: &str,
) -> Result<Vec<u8>, GeminiError> {
    let mut stream = response.bytes_stream();
    let mut body = Vec::new();
    loop {
        match stream.next().await {
            Some(Ok(chunk)) => {
                if body.len().saturating_add(chunk.len()) > limit {
                    return Err(GeminiError::internal(format!(
                        "{label} exceeded the size limit"
                    )));
                }
                body.extend_from_slice(&chunk);
            }
            Some(Err(error)) => {
                return Err(GeminiError::transport(format!(
                    "Gemini transport error: {error}"
                )));
            }
            None => return Ok(body),
        }
    }
}

fn process_buffered_frame(
    frame: &str,
    translator: &mut GeminiTranslator,
    output: &mut Vec<u8>,
    ctx: &RequestContext,
) -> Result<(), AttemptError> {
    let frame = frame.trim();
    if frame.is_empty() || frame == "[DONE]" {
        return Ok(());
    }
    let payload: Value = serde_json::from_str(frame).map_err(|_| {
        let error = GeminiStreamError {
            kind: GeminiStreamErrorKind::Transient,
            status: 502,
            message: "Gemini stream contained invalid JSON".to_string(),
        };
        stream_attempt_error(&error, translator.has_content())
    })?;
    let bytes = translator
        .accept(&payload, ctx.traffic.as_deref())
        .map_err(|error| stream_attempt_error(&error, translator.has_content()))?;
    if output.len().saturating_add(bytes.len()) > MAX_BUFFERED_RESPONSE_BYTES {
        return Err(AttemptError::final_error(GeminiError {
            status: 502,
            kind: "api_error",
            message: "Gemini response exceeded the size limit".to_string(),
            retry_after: None,
            quota_reset: None,
            transient: false,
            tos_violation: false,
        }));
    }
    output.extend_from_slice(&bytes);
    Ok(())
}

fn stream_attempt_error(error: &GeminiStreamError, committed: bool) -> AttemptError {
    if error.kind == GeminiStreamErrorKind::EmptyCompletion {
        return AttemptError {
            error: GeminiError::from_stream(error),
            kind: AttemptKind::Empty,
        };
    }
    if error.kind == GeminiStreamErrorKind::Transient && !committed {
        let mut mapped = GeminiError::from_stream(error);
        mapped.transient = true;
        return AttemptError {
            error: mapped,
            kind: AttemptKind::Retryable,
        };
    }
    AttemptError::final_error(GeminiError::from_stream(error))
}

fn stream_body(initial: Vec<u8>) -> Response {
    let chunk = Bytes::from(initial);
    let stream = futures_util::stream::once(async move { Ok::<Bytes, std::io::Error>(chunk) });
    let mut response = Response::new(Body::from_stream(stream));
    response.headers_mut().insert(
        http::header::CONTENT_TYPE,
        HeaderValue::from_static("text/event-stream"),
    );
    response.headers_mut().insert(
        http::header::CACHE_CONTROL,
        HeaderValue::from_static("no-cache"),
    );
    response
}
