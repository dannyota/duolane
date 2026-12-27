use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::response::{IntoResponse, Response};
use http::{HeaderMap, HeaderName, HeaderValue, StatusCode};
use serde_json::Value;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use crate::anthropic::error::json_error;
use crate::provider::MonitoredError;
use crate::text::truncate_at_char_boundary;

use super::auth::LOGIN_REQUIRED;
use super::stream::{GeminiStreamError, GeminiStreamErrorKind};

pub const LOGGED_STRING_LIMIT: usize = 4_000;
const NO_RESET_MESSAGE: &str = "Google refused this request without a quota reset time. It can refuse a client or a system prompt this way.";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GeminiError {
    pub status: u16,
    pub kind: &'static str,
    pub message: String,
    pub retry_after: Option<String>,
    pub quota_reset: Option<u64>,
    pub transient: bool,
    pub tos_violation: bool,
}

impl GeminiError {
    pub fn login_required() -> Self {
        Self {
            status: 401,
            kind: "authentication_error",
            message: LOGIN_REQUIRED.to_string(),
            retry_after: None,
            quota_reset: None,
            transient: false,
            tos_violation: false,
        }
    }

    pub fn login_unavailable(message: &str) -> Self {
        Self {
            status: 401,
            kind: "authentication_error",
            message: message.to_string(),
            retry_after: None,
            quota_reset: None,
            transient: false,
            tos_violation: false,
        }
    }

    pub fn account_changed() -> Self {
        Self {
            status: 409,
            kind: "api_error",
            message: "The Gemini login changed to another account during this request; retry it"
                .to_string(),
            retry_after: None,
            quota_reset: None,
            transient: false,
            tos_violation: false,
        }
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Self {
            status: 500,
            kind: "api_error",
            message: message.into(),
            retry_after: None,
            quota_reset: None,
            transient: false,
            tos_violation: false,
        }
    }

    pub fn transport(message: impl Into<String>) -> Self {
        Self {
            status: 529,
            kind: "overloaded_error",
            message: truncate_message(&message.into()),
            retry_after: None,
            quota_reset: None,
            transient: true,
            tos_violation: false,
        }
    }

    pub fn from_upstream(status: u16, body: &[u8], now: SystemTime) -> Self {
        let value = serde_json::from_slice::<Value>(body).ok();
        let error = value
            .as_ref()
            .and_then(|value| value.get("error"))
            .or(value.as_ref());
        let raw_message = error
            .and_then(|error| error.get("message"))
            .and_then(Value::as_str)
            .unwrap_or("Gemini upstream error");
        let message = truncate_message(raw_message);
        let lower = message.to_ascii_lowercase();
        if status == 400
            && (lower.contains("too many input tokens")
                || lower.contains("exceeds the maximum number of tokens")
                || lower.contains("input token count")
                || lower.contains("input is too long")
                || lower.contains("context window"))
        {
            let message = if lower.starts_with("prompt is too long") {
                message
            } else {
                truncate_message(&format!("prompt is too long: {message}"))
            };
            return Self {
                status: 400,
                kind: "invalid_request_error",
                message,
                retry_after: None,
                quota_reset: None,
                transient: false,
                tos_violation: false,
            };
        }
        if status == 429 {
            let reset = error
                .and_then(|error| parse_reset_time(error, now))
                .map(|time| {
                    time.duration_since(UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_secs()
                });
            let message = if reset.is_some() {
                message
            } else {
                NO_RESET_MESSAGE.to_string()
            };
            return Self {
                status: 429,
                kind: "rate_limit_error",
                message,
                retry_after: None,
                quota_reset: reset,
                transient: false,
                tos_violation: false,
            };
        }
        if status == 401 {
            return Self {
                status: 401,
                kind: "authentication_error",
                message,
                retry_after: None,
                quota_reset: None,
                transient: false,
                tos_violation: false,
            };
        }
        if status == 403 {
            let tos = is_tos_violation(error);
            return Self {
                status: 403,
                kind: "permission_error",
                message,
                retry_after: None,
                quota_reset: None,
                transient: false,
                tos_violation: tos,
            };
        }
        if status == 404 {
            return Self {
                status: 404,
                kind: "not_found_error",
                message,
                retry_after: None,
                quota_reset: None,
                transient: false,
                tos_violation: false,
            };
        }
        if status == 400 {
            return Self {
                status: 400,
                kind: "invalid_request_error",
                message,
                retry_after: None,
                quota_reset: None,
                transient: false,
                tos_violation: false,
            };
        }
        if matches!(status, 500 | 502 | 503 | 504) {
            return Self {
                status: 529,
                kind: "overloaded_error",
                message,
                retry_after: None,
                quota_reset: None,
                transient: true,
                tos_violation: false,
            };
        }
        Self {
            status: 502,
            kind: "api_error",
            message,
            retry_after: None,
            quota_reset: None,
            transient: false,
            tos_violation: false,
        }
    }

    pub fn from_stream(error: &GeminiStreamError) -> Self {
        match error.kind {
            GeminiStreamErrorKind::EmptyCompletion => Self {
                status: 503,
                kind: "api_error",
                message: truncate_message(&error.message),
                retry_after: None,
                quota_reset: None,
                transient: false,
                tos_violation: false,
            },
            GeminiStreamErrorKind::Transient => {
                let (status, kind) = if error
                    .message
                    .starts_with("Gemini stopped with finish reason")
                {
                    (502, "api_error")
                } else {
                    (529, "overloaded_error")
                };
                Self {
                    status,
                    kind,
                    message: truncate_message(&error.message),
                    retry_after: None,
                    quota_reset: None,
                    transient: true,
                    tos_violation: false,
                }
            }
            GeminiStreamErrorKind::Permanent => {
                let (status, kind) = match error.status {
                    400 => (400, "invalid_request_error"),
                    429 => (429, "rate_limit_error"),
                    403 => (403, "permission_error"),
                    _ => (502, "api_error"),
                };
                Self {
                    status,
                    kind,
                    message: truncate_message(&error.message),
                    retry_after: None,
                    quota_reset: None,
                    transient: false,
                    tos_violation: false,
                }
            }
        }
    }

    pub fn response(&self) -> Response {
        let status = StatusCode::from_u16(self.status).unwrap_or(StatusCode::BAD_GATEWAY);
        let mut headers = HeaderMap::new();
        headers.insert(
            HeaderName::from_static("x-should-retry"),
            HeaderValue::from_static("false"),
        );
        if self.status == 429 && self.quota_reset.is_some() {
            headers.insert(
                HeaderName::from_static("anthropic-ratelimit-unified-status"),
                HeaderValue::from_static("rejected"),
            );
            if let Some(reset) = self.quota_reset
                && let Ok(value) = HeaderValue::from_str(&reset.to_string())
            {
                headers.insert(
                    HeaderName::from_static("anthropic-ratelimit-unified-reset"),
                    value,
                );
            }
        }
        let mut response = (headers, json_error(status, self.kind, &self.message)).into_response();
        if response.status() == StatusCode::UNAUTHORIZED {
            response
                .extensions_mut()
                .insert(MonitoredError(crate::codex_accounts::LOGIN_UNAVAILABLE));
        }
        if let Some(retry_after) = self.retry_after.as_deref()
            && let Ok(value) = HeaderValue::from_str(retry_after)
        {
            response.headers_mut().insert("retry-after", value);
        }
        response
    }
}

fn truncate_message(message: &str) -> String {
    truncate_at_char_boundary(message, LOGGED_STRING_LIMIT).to_string()
}

pub fn is_tos_violation(error: Option<&Value>) -> bool {
    let Some(error) = error else {
        return false;
    };
    let message = error
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_ascii_lowercase();
    if message.contains("tos_violation")
        || message.contains("terms of service")
        || message.contains("suspended")
        || message.contains("account has been disabled")
        || message.contains("account is disabled")
        || message.contains("disabled account")
        || message.contains("violation of")
    {
        return true;
    }
    let mut found = false;
    walk(error, 0, &mut |key, value| {
        if key.eq_ignore_ascii_case("reason")
            && let Some(reason) = value.as_str()
            && matches!(
                reason.to_ascii_uppercase().as_str(),
                "TOS_VIOLATION" | "VALIDATION_REQUIRED"
            )
        {
            found = true;
        }
    });
    found
}

fn parse_reset_time(error: &Value, now: SystemTime) -> Option<SystemTime> {
    let mut reset = None;
    walk(error, 0, &mut |key, value| {
        if reset.is_some() {
            return;
        }
        if key == "quotaResetTimeStamp" || key == "quota_reset_time_stamp" {
            reset = parse_timestamp(value);
        } else if (key == "retryDelay" || key == "retry_delay")
            && let Some(delay) = value.as_str().and_then(parse_duration)
        {
            reset = now.checked_add(delay);
        }
    });
    reset
}

fn walk(value: &Value, depth: usize, visit: &mut impl FnMut(&str, &Value)) {
    if depth > 12 {
        return;
    }
    match value {
        Value::Object(map) => {
            for (key, value) in map {
                visit(key, value);
                walk(value, depth + 1, visit);
            }
        }
        Value::Array(items) => {
            for item in items {
                walk(item, depth + 1, visit);
            }
        }
        _ => {}
    }
}

fn parse_timestamp(value: &Value) -> Option<SystemTime> {
    if let Some(text) = value.as_str() {
        let parsed = OffsetDateTime::parse(text, &Rfc3339).ok()?;
        let delta = parsed - OffsetDateTime::UNIX_EPOCH;
        if delta.is_negative() {
            SystemTime::UNIX_EPOCH.checked_sub(delta.unsigned_abs())
        } else {
            SystemTime::UNIX_EPOCH.checked_add(delta.unsigned_abs())
        }
    } else {
        let raw = value.as_u64()?;
        let millis = if raw >= 100_000_000_000 {
            raw
        } else {
            raw.checked_mul(1000)?
        };
        SystemTime::UNIX_EPOCH.checked_add(Duration::from_millis(millis))
    }
}

pub fn anthropic_error_type(status: u16) -> &'static str {
    match status {
        400 => "invalid_request_error",
        401 => "authentication_error",
        403 => "permission_error",
        404 => "not_found_error",
        429 => "rate_limit_error",
        529 => "overloaded_error",
        _ => "api_error",
    }
}

fn parse_duration(raw: &str) -> Option<Duration> {
    let trimmed = raw.trim();
    let seconds = trimmed.strip_suffix('s')?;
    let seconds = seconds.parse::<f64>().ok()?;
    if !seconds.is_finite() || seconds < 0.0 {
        return None;
    }
    Some(Duration::from_secs_f64(seconds))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_error_table_statuses_and_messages() {
        let now = UNIX_EPOCH + Duration::from_secs(1_800_000_000);
        let too_long = GeminiError::from_upstream(
            400,
            br#"{"error":{"code":400,"message":"Request has too many input tokens"}}"#,
            now,
        );
        assert_eq!(too_long.status, 400);
        assert_eq!(too_long.kind, "invalid_request_error");
        assert!(too_long.message.starts_with("prompt is too long"));

        let other = GeminiError::from_upstream(
            400,
            br#"{"error":{"code":400,"message":"bad field"}}"#,
            now,
        );
        assert_eq!(other.status, 400);
        assert_eq!(other.message, "bad field");

        let forbidden =
            GeminiError::from_upstream(403, br#"{"error":{"code":403,"message":"denied"}}"#, now);
        assert_eq!(forbidden.status, 403);
        assert_eq!(forbidden.kind, "permission_error");
        assert!(!forbidden.tos_violation);

        let missing =
            GeminiError::from_upstream(404, br#"{"error":{"code":404,"message":"missing"}}"#, now);
        assert_eq!(missing.status, 404);
        assert_eq!(missing.kind, "not_found_error");

        let transient = GeminiError::from_upstream(
            503,
            br#"{"error":{"code":503,"message":"unavailable"}}"#,
            now,
        );
        assert_eq!(transient.status, 529);
        assert_eq!(transient.kind, "overloaded_error");
        assert!(transient.transient);
    }

    #[test]
    fn quota_429_reads_retry_info_and_timestamp_and_distinguishes_bare_429() {
        let now = UNIX_EPOCH + Duration::from_secs(1_800_000_000);
        let with_info = GeminiError::from_upstream(
            429,
            br#"{"error":{"code":429,"message":"quota","details":[{"@type":"type.googleapis.com/google.rpc.RetryInfo","retryDelay":"120s"}]}}"#,
            now,
        );
        assert_eq!(with_info.status, 429);
        assert_eq!(with_info.quota_reset, Some(1_800_000_120));
        assert_eq!(with_info.message, "quota");
        let response = with_info.response();
        assert_eq!(response.headers()["x-should-retry"], "false");
        assert_eq!(
            response.headers()["anthropic-ratelimit-unified-status"],
            "rejected"
        );
        assert_eq!(
            response.headers()["anthropic-ratelimit-unified-reset"],
            "1800000120"
        );

        let with_stamp = GeminiError::from_upstream(
            429,
            br#"{"error":{"code":429,"message":"quota","details":[{"@type":"type.googleapis.com/google.rpc.ErrorInfo","reason":"QUOTA_EXHAUSTED","metadata":{"quotaResetTimeStamp":"2027-01-15T08:00:00Z"}},{"@type":"type.googleapis.com/google.rpc.RetryInfo","retryDelay":"120s"}]}}"#,
            now,
        );
        assert_eq!(with_stamp.quota_reset, Some(1_800_000_000));

        let bare = GeminiError::from_upstream(
            429,
            br#"{"error":{"code":429,"message":"Resource has been exhausted"}}"#,
            now,
        );
        assert_eq!(bare.quota_reset, None);
        assert_eq!(bare.message, NO_RESET_MESSAGE);
    }

    #[test]
    fn terms_violation_is_detected_and_latched_shape_is_preserved() {
        for body in [
            br#"{"error":{"code":403,"message":"suspended","details":[{"reason":"TOS_VIOLATION"}]}}"#.as_slice(),
            br#"{"error":{"code":403,"message":"Your account has been disabled"}}"#.as_slice(),
        ] {
            let error = GeminiError::from_upstream(403, body, SystemTime::now());
            assert!(error.tos_violation);
        }
        let ordinary = GeminiError::from_upstream(
            403,
            br#"{"error":{"code":403,"message":"PERMISSION_DENIED"}}"#,
            SystemTime::now(),
        );
        assert!(!ordinary.tos_violation);
    }

    #[test]
    fn stream_errors_map_to_the_design_statuses() {
        let empty = GeminiError::from_stream(&GeminiStreamError {
            kind: GeminiStreamErrorKind::EmptyCompletion,
            status: 503,
            message: "Gemini completed without producing output".into(),
        });
        assert_eq!(empty.status, 503);
        assert_eq!(empty.kind, "api_error");

        let malformed = GeminiError::from_stream(&GeminiStreamError {
            kind: GeminiStreamErrorKind::Transient,
            status: 502,
            message: "Gemini stopped with finish reason MALFORMED_FUNCTION_CALL".into(),
        });
        assert_eq!(malformed.status, 502);
        assert_eq!(malformed.kind, "api_error");

        let ended = GeminiError::from_stream(&GeminiStreamError {
            kind: GeminiStreamErrorKind::Transient,
            status: 502,
            message: "Gemini stream ended without a finish reason".into(),
        });
        assert_eq!(ended.status, 529);
        assert_eq!(ended.kind, "overloaded_error");
    }
}
