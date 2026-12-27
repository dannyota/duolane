use std::collections::HashSet;

use serde_json::{Value, json};

use crate::anthropic::sse::encode_sse_event;
use crate::providers::codex::translate::reducer::{AnthropicUsage, OutputTokensDetails};
use crate::providers::reasoning_signature::ReasoningAccount;
use crate::providers::translate_shared::unsupported_block_marker;
use crate::traffic::TrafficCapture;

use super::translate::call_id_from_response_id;

pub const MAX_STREAM_FRAME_BYTES: usize = 8 * 1024 * 1024;
const MAX_THOUGHT_SIGNATURE_BYTES: usize = 8 * 1024 * 1024;
const MAX_TOOL_CALLS: usize = 128;
const MAX_TOOL_ARGUMENT_BYTES: usize = 5_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GeminiStreamErrorKind {
    Transient,
    Permanent,
    EmptyCompletion,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GeminiStreamError {
    pub kind: GeminiStreamErrorKind,
    pub status: u16,
    pub message: String,
}

impl GeminiStreamError {
    fn transient(message: impl Into<String>) -> Self {
        Self {
            kind: GeminiStreamErrorKind::Transient,
            status: 502,
            message: message.into(),
        }
    }

    fn permanent(status: u16, message: impl Into<String>) -> Self {
        Self {
            kind: GeminiStreamErrorKind::Permanent,
            status,
            message: message.into(),
        }
    }

    fn empty() -> Self {
        Self {
            kind: GeminiStreamErrorKind::EmptyCompletion,
            status: 503,
            message: "Gemini completed without producing output".to_string(),
        }
    }
}

#[derive(Debug, Default, Clone)]
struct UsageState {
    prompt: u64,
    cached: u64,
    candidates: u64,
    thoughts: Option<u64>,
}

impl UsageState {
    fn update(&mut self, metadata: &Value) {
        let number = |key: &str| metadata.get(key).and_then(Value::as_u64);
        self.prompt = number("promptTokenCount").unwrap_or(0);
        self.cached = number("cachedContentTokenCount").unwrap_or(0);
        self.candidates = number("candidatesTokenCount").unwrap_or(0);
        self.thoughts = number("thoughtsTokenCount");
    }

    fn anthropic(&self) -> AnthropicUsage {
        let thoughts = self.thoughts.unwrap_or(0);
        AnthropicUsage {
            input_tokens: self.prompt.saturating_sub(self.cached),
            output_tokens: self.candidates.saturating_add(thoughts),
            cache_creation_input_tokens: 0,
            cache_read_input_tokens: self.cached,
            server_tool_use: None,
            output_tokens_details: self.thoughts.map(|n| OutputTokensDetails {
                reasoning_tokens: n,
                thinking_tokens: n,
            }),
            codex_rate_limits: None,
        }
    }
}

enum OpenBlock {
    Thinking(usize),
    Text(usize),
}

pub struct GeminiTranslator {
    message_id: String,
    model: String,
    estimated_input_tokens: u64,
    reasoning: ReasoningAccount,
    message_started: bool,
    saw_content: bool,
    next_index: usize,
    open: Option<OpenBlock>,
    saw_tool_use: bool,
    finished: bool,
    usage: UsageState,
    response_id: Option<String>,
    used_tool_ids: HashSet<String>,
    tool_count: usize,
}

impl GeminiTranslator {
    pub fn new(
        message_id: impl Into<String>,
        model: impl Into<String>,
        estimated_input_tokens: u64,
        reasoning: ReasoningAccount,
    ) -> Self {
        Self {
            message_id: message_id.into(),
            model: model.into(),
            estimated_input_tokens,
            reasoning,
            message_started: false,
            saw_content: false,
            next_index: 0,
            open: None,
            saw_tool_use: false,
            finished: false,
            usage: UsageState::default(),
            response_id: None,
            used_tool_ids: HashSet::new(),
            tool_count: 0,
        }
    }

    pub fn is_finished(&self) -> bool {
        self.finished
    }

    pub fn has_content(&self) -> bool {
        self.saw_content
    }

    pub fn accept(
        &mut self,
        payload: &Value,
        traffic: Option<&TrafficCapture>,
    ) -> Result<Vec<u8>, GeminiStreamError> {
        if self.finished {
            return Ok(Vec::new());
        }
        if let Some(error) = payload.get("error") {
            return Err(upstream_error(error));
        }
        let mut out = Vec::new();
        let (wrapper_id, response) = if let Some(response) = payload.get("response") {
            (
                payload
                    .get("traceId")
                    .and_then(Value::as_str)
                    .filter(|id| !id.is_empty()),
                response,
            )
        } else if payload.get("candidates").is_some()
            || payload.get("usageMetadata").is_some()
            || payload.get("promptFeedback").is_some()
        {
            (payload.get("traceId").and_then(Value::as_str), payload)
        } else {
            return Err(GeminiStreamError::transient(
                "Gemini stream contained an invalid event",
            ));
        };
        let response = response.as_object().ok_or_else(|| {
            GeminiStreamError::transient("Gemini stream contained an invalid event")
        })?;
        if self.response_id.is_none() {
            self.response_id = wrapper_id
                .or_else(|| response.get("responseId").and_then(Value::as_str))
                .filter(|id| !id.is_empty())
                .map(str::to_string);
        }
        if let Some(usage) = response
            .get("usageMetadata")
            .filter(|value| value.is_object())
        {
            self.usage.update(usage);
        }
        if let Some(feedback) = response.get("promptFeedback").and_then(Value::as_object)
            && !feedback.is_empty()
        {
            let reason = feedback
                .get("blockReason")
                .and_then(Value::as_str)
                .unwrap_or("blocked");
            return Err(GeminiStreamError::permanent(
                400,
                format!("Gemini blocked the prompt: {reason}"),
            ));
        }
        let candidate = response
            .get("candidates")
            .and_then(Value::as_array)
            .and_then(|candidates| candidates.first())
            .and_then(Value::as_object);
        if let Some(parts) = candidate
            .and_then(|candidate| candidate.get("content"))
            .and_then(|content| content.get("parts"))
            .and_then(Value::as_array)
        {
            for part in parts {
                self.accept_part(part, traffic, &mut out)?;
            }
        }
        let finish_reason = candidate
            .and_then(|candidate| candidate.get("finishReason"))
            .and_then(Value::as_str);
        if let Some(reason) = finish_reason {
            match reason {
                "STOP" => {
                    if !self.saw_content {
                        return Err(GeminiStreamError::empty());
                    }
                    let stop_reason = if self.saw_tool_use {
                        "tool_use"
                    } else {
                        "end_turn"
                    };
                    self.emit_finish(stop_reason, traffic, &mut out);
                }
                "MAX_TOKENS" => {
                    self.emit_finish("max_tokens", traffic, &mut out);
                }
                other => {
                    let message = format!("Gemini stopped with finish reason {other}");
                    if matches!(other, "MALFORMED_FUNCTION_CALL" | "MALFORMED_RESPONSE") {
                        return Err(GeminiStreamError::transient(message));
                    }
                    return Err(GeminiStreamError::permanent(502, message));
                }
            }
        }
        Ok(out)
    }

    fn accept_part(
        &mut self,
        part: &Value,
        traffic: Option<&TrafficCapture>,
        out: &mut Vec<u8>,
    ) -> Result<(), GeminiStreamError> {
        let Some(part) = part.as_object() else {
            self.emit_marker_part(traffic, out);
            return Ok(());
        };
        if let Some(function_call) = part.get("functionCall").and_then(Value::as_object) {
            let signature = part.get("thoughtSignature").and_then(Value::as_str);
            self.accept_function_call(function_call, signature, traffic, out)?;
            return Ok(());
        }
        if let Some(text) = part.get("text").and_then(Value::as_str) {
            if part.get("thought").and_then(Value::as_bool) == Some(true) {
                if !text.is_empty() {
                    self.emit_thinking_delta(text, traffic, out);
                }
            } else if !text.is_empty() {
                self.emit_text_delta(text, traffic, out);
            }
            return Ok(());
        }
        self.emit_marker_part(traffic, out);
        Ok(())
    }

    fn accept_function_call(
        &mut self,
        call: &serde_json::Map<String, Value>,
        signature: Option<&str>,
        traffic: Option<&TrafficCapture>,
        out: &mut Vec<u8>,
    ) -> Result<(), GeminiStreamError> {
        if self.tool_count >= MAX_TOOL_CALLS {
            return Err(GeminiStreamError::permanent(
                502,
                "Gemini response contains too many tool calls",
            ));
        }
        let args = call.get("args").cloned().unwrap_or_else(|| json!({}));
        let partial_json = serde_json::to_string(&args).unwrap_or_else(|_| "{}".to_string());
        if partial_json.len() > MAX_TOOL_ARGUMENT_BYTES {
            return Err(GeminiStreamError::permanent(
                502,
                "Gemini tool call arguments exceed the size limit",
            ));
        }
        let signature = signature.filter(|value| !value.is_empty());
        if let Some(raw) = signature {
            if raw.len() > MAX_THOUGHT_SIGNATURE_BYTES {
                return Err(GeminiStreamError::permanent(
                    502,
                    "Gemini thought signature exceeds size limit",
                ));
            }
            let wrapped = self.reasoning.sign_gemini(raw).ok_or_else(|| {
                GeminiStreamError::permanent(502, "Gemini thought signature exceeds size limit")
            })?;
            match self.open.take() {
                Some(OpenBlock::Thinking(index)) => {
                    self.emit_signature(index, &wrapped, traffic, out);
                    self.emit_stop(index, traffic, out);
                }
                Some(OpenBlock::Text(index)) => {
                    self.emit_stop(index, traffic, out);
                    let thinking = self.open_thinking(traffic, out);
                    self.emit_signature(thinking, &wrapped, traffic, out);
                    self.emit_stop(thinking, traffic, out);
                }
                None => {
                    let thinking = self.open_thinking(traffic, out);
                    self.emit_signature(thinking, &wrapped, traffic, out);
                    self.emit_stop(thinking, traffic, out);
                }
            }
        } else {
            self.close_open(traffic, out);
        }
        let id = call.get("id").and_then(Value::as_str).filter(|id| {
            !id.is_empty()
                && id.len() <= 64
                && id
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
                && !self.used_tool_ids.contains(*id)
        });
        let id = match id {
            Some(id) => {
                self.used_tool_ids.insert(id.to_string());
                id.to_string()
            }
            None => {
                let response_id = self
                    .response_id
                    .clone()
                    .unwrap_or_else(|| self.message_id.clone());
                let mut candidate = call_id_from_response_id(&response_id, self.tool_count);
                let mut salt = 0usize;
                while !self.used_tool_ids.insert(candidate.clone()) {
                    salt += 1;
                    candidate = call_id_from_response_id(&response_id, self.tool_count + salt);
                }
                candidate
            }
        };
        self.tool_count += 1;
        let name = call.get("name").and_then(Value::as_str).unwrap_or("");
        self.ensure_message_start(traffic, out);
        self.saw_content = true;
        self.saw_tool_use = true;
        let index = self.next_index;
        self.next_index += 1;
        self.emit(
            traffic,
            out,
            "content_block_start",
            &json!({
                "type": "content_block_start",
                "index": index,
                "content_block": {
                    "type": "tool_use",
                    "id": id,
                    "name": name,
                    "input": {}
                }
            }),
        );
        self.emit(
            traffic,
            out,
            "content_block_delta",
            &json!({
                "type": "content_block_delta",
                "index": index,
                "delta": {
                    "type": "input_json_delta",
                    "partial_json": partial_json
                }
            }),
        );
        self.emit_stop(index, traffic, out);
        Ok(())
    }

    fn open_thinking(&mut self, traffic: Option<&TrafficCapture>, out: &mut Vec<u8>) -> usize {
        self.ensure_message_start(traffic, out);
        let index = self.next_index;
        self.next_index += 1;
        self.open = Some(OpenBlock::Thinking(index));
        self.emit(
            traffic,
            out,
            "content_block_start",
            &json!({
                "type": "content_block_start",
                "index": index,
                "content_block": {"type": "thinking", "thinking": "", "signature": ""}
            }),
        );
        index
    }

    fn emit_thinking_delta(
        &mut self,
        text: &str,
        traffic: Option<&TrafficCapture>,
        out: &mut Vec<u8>,
    ) {
        let index = match self.open {
            Some(OpenBlock::Thinking(index)) => index,
            _ => {
                self.close_open(traffic, out);
                self.open_thinking(traffic, out)
            }
        };
        self.saw_content = true;
        self.emit(
            traffic,
            out,
            "content_block_delta",
            &json!({
                "type": "content_block_delta",
                "index": index,
                "delta": {"type": "thinking_delta", "thinking": text}
            }),
        );
    }

    fn emit_text_delta(&mut self, text: &str, traffic: Option<&TrafficCapture>, out: &mut Vec<u8>) {
        let index = match self.open {
            Some(OpenBlock::Text(index)) => index,
            _ => {
                self.close_open(traffic, out);
                self.ensure_message_start(traffic, out);
                let index = self.next_index;
                self.next_index += 1;
                self.open = Some(OpenBlock::Text(index));
                self.emit(
                    traffic,
                    out,
                    "content_block_start",
                    &json!({
                        "type": "content_block_start",
                        "index": index,
                        "content_block": {"type": "text", "text": ""}
                    }),
                );
                index
            }
        };
        self.saw_content = true;
        self.emit(
            traffic,
            out,
            "content_block_delta",
            &json!({
                "type": "content_block_delta",
                "index": index,
                "delta": {"type": "text_delta", "text": text}
            }),
        );
    }

    fn emit_marker_part(&mut self, traffic: Option<&TrafficCapture>, out: &mut Vec<u8>) {
        let marker = unsupported_block_marker("part");
        self.emit_text_delta(&marker, traffic, out);
    }

    fn emit_signature(
        &self,
        index: usize,
        signature: &str,
        traffic: Option<&TrafficCapture>,
        out: &mut Vec<u8>,
    ) {
        self.emit(
            traffic,
            out,
            "content_block_delta",
            &json!({
                "type": "content_block_delta",
                "index": index,
                "delta": {"type": "signature_delta", "signature": signature}
            }),
        );
    }

    fn emit_stop(&self, index: usize, traffic: Option<&TrafficCapture>, out: &mut Vec<u8>) {
        self.emit(
            traffic,
            out,
            "content_block_stop",
            &json!({"type": "content_block_stop", "index": index}),
        );
    }

    fn close_open(&mut self, traffic: Option<&TrafficCapture>, out: &mut Vec<u8>) {
        match self.open.take() {
            Some(OpenBlock::Thinking(index)) | Some(OpenBlock::Text(index)) => {
                self.emit_stop(index, traffic, out);
            }
            None => {}
        }
    }

    fn emit_finish(
        &mut self,
        stop_reason: &str,
        traffic: Option<&TrafficCapture>,
        out: &mut Vec<u8>,
    ) {
        self.close_open(traffic, out);
        self.ensure_message_start(traffic, out);
        self.emit(
            traffic,
            out,
            "message_delta",
            &json!({
                "type": "message_delta",
                "delta": {
                    "stop_reason": stop_reason,
                    "stop_sequence": null
                },
                "usage": self.usage.anthropic(),
            }),
        );
        self.emit(
            traffic,
            out,
            "message_stop",
            &json!({"type": "message_stop"}),
        );
        self.finished = true;
    }

    fn ensure_message_start(&mut self, traffic: Option<&TrafficCapture>, out: &mut Vec<u8>) {
        if self.message_started {
            return;
        }
        self.message_started = true;
        self.emit(
            traffic,
            out,
            "message_start",
            &json!({
                "type": "message_start",
                "message": {
                    "id": self.message_id,
                    "type": "message",
                    "role": "assistant",
                    "model": self.model,
                    "content": [],
                    "stop_reason": null,
                    "stop_sequence": null,
                    "usage": {
                        "input_tokens": self.estimated_input_tokens,
                        "output_tokens": 0
                    }
                }
            }),
        );
    }

    fn emit(&self, traffic: Option<&TrafficCapture>, out: &mut Vec<u8>, event: &str, data: &Value) {
        if let Some(traffic) = traffic {
            traffic.write_json_event(
                "050-downstream-event",
                &json!({"event": event, "data": data}),
            );
        }
        out.extend_from_slice(&encode_sse_event(Some(event), &data.to_string()));
    }

    pub fn error_chunk(
        &mut self,
        message: &str,
        error_type: &str,
        traffic: Option<&TrafficCapture>,
    ) -> Vec<u8> {
        let mut out = Vec::new();
        if self.finished {
            return out;
        }
        self.close_open(traffic, &mut out);
        self.ensure_message_start(traffic, &mut out);
        self.emit(
            traffic,
            &mut out,
            "error",
            &json!({
                "type": "error",
                "error": {
                    "type": error_type,
                    "message": message
                }
            }),
        );
        self.finished = true;
        out
    }

    pub fn end_of_stream(
        &mut self,
        _traffic: Option<&TrafficCapture>,
    ) -> Result<Vec<u8>, GeminiStreamError> {
        if self.finished {
            return Ok(Vec::new());
        }
        Err(GeminiStreamError::transient(
            "Gemini stream ended without a finish reason",
        ))
    }
}

fn upstream_error(error: &Value) -> GeminiStreamError {
    let status = error
        .get("code")
        .and_then(Value::as_u64)
        .and_then(|code| u16::try_from(code).ok())
        .filter(|status| (400..=599).contains(status))
        .unwrap_or(502);
    let message = error
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or("Gemini stream error")
        .to_string();
    if status >= 500 {
        GeminiStreamError {
            kind: GeminiStreamErrorKind::Transient,
            status,
            message,
        }
    } else {
        GeminiStreamError::permanent(status, message)
    }
}

#[derive(Default)]
pub struct FrameParser {
    line: Vec<u8>,
    data: Vec<u8>,
    skip_lf: bool,
}

impl FrameParser {
    pub fn push(&mut self, bytes: &[u8]) -> Result<Vec<String>, GeminiStreamError> {
        let mut frames = Vec::new();
        for &byte in bytes {
            if self.skip_lf {
                self.skip_lf = false;
                if byte == b'\n' {
                    continue;
                }
            }
            if byte == b'\n' {
                self.end_line(&mut frames)?;
            } else if byte == b'\r' {
                self.skip_lf = true;
                self.end_line(&mut frames)?;
            } else {
                self.line.push(byte);
                if self.line.len() > MAX_STREAM_FRAME_BYTES {
                    return Err(GeminiStreamError::permanent(
                        502,
                        "Gemini stream frame exceeds size limit",
                    ));
                }
            }
        }
        Ok(frames)
    }

    pub fn finish(&mut self) -> Result<Vec<String>, GeminiStreamError> {
        let mut frames = Vec::new();
        if !self.line.is_empty() {
            self.end_line(&mut frames)?;
        }
        if !self.data.is_empty() {
            frames.push(String::from_utf8_lossy(&self.data).trim().to_string());
            self.data.clear();
        }
        Ok(frames)
    }

    fn end_line(&mut self, frames: &mut Vec<String>) -> Result<(), GeminiStreamError> {
        let line = std::mem::take(&mut self.line);
        if line.is_empty() {
            if !self.data.is_empty() {
                frames.push(String::from_utf8_lossy(&self.data).trim().to_string());
                self.data.clear();
            }
            return Ok(());
        }
        if line.starts_with(b":") {
            return Ok(());
        }
        if let Some(rest) = line.strip_prefix(b"data:") {
            let rest = rest.strip_prefix(b" ").unwrap_or(rest);
            if !self.data.is_empty() {
                self.data.push(b'\n');
            }
            self.data.extend_from_slice(rest);
            if self.data.len() > MAX_STREAM_FRAME_BYTES {
                return Err(GeminiStreamError::permanent(
                    502,
                    "Gemini stream frame exceeds size limit",
                ));
            }
        }
        Ok(())
    }
}

pub fn accumulate_anthropic_sse(
    bytes: &[u8],
    message_id: &str,
    model: &str,
) -> Result<Value, GeminiStreamError> {
    let events = crate::anthropic::sse::parse_sse_events(bytes);
    let mut content: Vec<Option<Value>> = Vec::new();
    let mut args: Vec<String> = Vec::new();
    let mut stop_reason: Option<String> = None;
    let mut usage: Option<Value> = None;
    let mut started = false;
    let mut finished = false;
    let mut id = message_id.to_string();
    let mut response_model = model.to_string();
    for event in events {
        let Ok(data) = serde_json::from_str::<Value>(&event.data) else {
            continue;
        };
        let kind = data.get("type").and_then(Value::as_str).unwrap_or("");
        match kind {
            "message_start" => {
                started = true;
                if let Some(message) = data.get("message") {
                    if let Some(value) = message.get("id").and_then(Value::as_str) {
                        id = value.to_string();
                    }
                    if let Some(value) = message.get("model").and_then(Value::as_str) {
                        response_model = value.to_string();
                    }
                }
            }
            "content_block_start" => {
                let index = data.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
                if content.len() <= index {
                    content.resize(index + 1, None);
                    args.resize(index + 1, String::new());
                }
                let block = data
                    .get("content_block")
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                content[index] = Some(block);
                args[index].clear();
            }
            "content_block_delta" => {
                let index = data.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
                let delta = data.get("delta").cloned().unwrap_or_else(|| json!({}));
                if content.len() <= index {
                    content.resize(index + 1, None);
                    args.resize(index + 1, String::new());
                }
                let Some(block) = content[index].as_mut().and_then(Value::as_object_mut) else {
                    continue;
                };
                match delta.get("type").and_then(Value::as_str) {
                    Some("thinking_delta") => {
                        let text = delta.get("thinking").and_then(Value::as_str).unwrap_or("");
                        let existing = block
                            .get("thinking")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string();
                        block.insert("thinking".into(), json!(format!("{existing}{text}")));
                    }
                    Some("signature_delta") => {
                        let signature =
                            delta.get("signature").and_then(Value::as_str).unwrap_or("");
                        block.insert("signature".into(), json!(signature));
                    }
                    Some("text_delta") => {
                        let text = delta.get("text").and_then(Value::as_str).unwrap_or("");
                        let existing = block
                            .get("text")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string();
                        block.insert("text".into(), json!(format!("{existing}{text}")));
                    }
                    Some("input_json_delta") => {
                        if let Some(chunk) = delta.get("partial_json").and_then(Value::as_str) {
                            args[index].push_str(chunk);
                        }
                    }
                    _ => {}
                }
            }
            "content_block_stop" => {
                let index = data.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
                if let Some(Some(block)) = content.get_mut(index)
                    && block.get("type").and_then(Value::as_str) == Some("tool_use")
                    && let Some(map) = block.as_object_mut()
                {
                    let parsed = serde_json::from_str::<Value>(&args[index])
                        .unwrap_or_else(|_| Value::String(args[index].clone()));
                    map.insert("input".into(), parsed);
                }
            }
            "message_delta" => {
                if let Some(reason) = data.pointer("/delta/stop_reason").and_then(Value::as_str) {
                    stop_reason = Some(reason.to_string());
                }
                if let Some(value) = data.get("usage") {
                    usage = Some(value.clone());
                }
            }
            "message_stop" => {
                finished = true;
            }
            "error" => {
                let message = data
                    .pointer("/error/message")
                    .and_then(Value::as_str)
                    .unwrap_or("Gemini stream error");
                let error_type = data
                    .pointer("/error/type")
                    .and_then(Value::as_str)
                    .unwrap_or("api_error");
                let status = match error_type {
                    "invalid_request_error" => 400,
                    "authentication_error" => 401,
                    "permission_error" => 403,
                    "rate_limit_error" => 429,
                    "overloaded_error" => 529,
                    _ => 502,
                };
                return Err(GeminiStreamError::permanent(status, message));
            }
            _ => {}
        }
    }
    if !started || !finished {
        return Err(GeminiStreamError::transient(
            "Gemini stream ended without a finish reason",
        ));
    }
    let content: Vec<Value> = content.into_iter().flatten().collect();
    Ok(json!({
        "id": id,
        "type": "message",
        "role": "assistant",
        "model": response_model,
        "content": content,
        "stop_reason": stop_reason,
        "stop_sequence": null,
        "usage": usage.unwrap_or_else(|| json!({
            "input_tokens": 0,
            "output_tokens": 0,
            "cache_creation_input_tokens": 0,
            "cache_read_input_tokens": 0
        })),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn reasoning() -> ReasoningAccount {
        ReasoningAccount::for_gemini_project("toy-project")
    }

    fn wrapper(response: Value) -> Value {
        json!({"response": response, "traceId": "trace-1"})
    }

    #[test]
    fn stream_translates_thinking_text_and_whole_tool_call_with_signature() {
        let mut translator = GeminiTranslator::new("msg_1", "gemini-4-neon", 12, reasoning());
        let mut out = Vec::new();
        out.extend(
            translator
                .accept(
                    &wrapper(json!({
                        "candidates": [{"content": {"parts": [{"text": "plan", "thought": true}]}}]
                    })),
                    None,
                )
                .unwrap(),
        );
        out.extend(
            translator
                .accept(
                    &wrapper(json!({
                        "candidates": [{"content": {"parts": [
                            {"text": "answer"},
                            {"functionCall": {"name": "Read", "args": {"path": "a"}}, "thoughtSignature": "opaque"}
                        ]}}]
                    })),
                    None,
                )
                .unwrap(),
        );
        out.extend(
            translator
                .accept(
                    &wrapper(json!({
                        "candidates": [{"finishReason": "STOP"}],
                        "usageMetadata": {
                            "promptTokenCount": 10,
                            "cachedContentTokenCount": 4,
                            "candidatesTokenCount": 5,
                            "thoughtsTokenCount": 2
                        }
                    })),
                    None,
                )
                .unwrap(),
        );
        let text = String::from_utf8_lossy(&out).into_owned();
        assert!(text.contains("thinking_delta"));
        assert!(text.contains("text_delta"));
        assert!(text.contains("tool_use"));
        assert!(text.contains("input_json_delta"));
        assert!(text.contains("signature_delta"));
        assert!(text.contains("duolane:gemini:v1:"));
        assert!(text.contains("\"stop_reason\":\"tool_use\""));
        assert!(text.contains("\"input_tokens\":6"));
        assert!(text.contains("\"output_tokens\":7"));
        assert!(text.contains("\"thinking_tokens\":2"));
        let accumulated = accumulate_anthropic_sse(&out, "msg_1", "gemini-4-neon").unwrap();
        assert_eq!(accumulated["content"][0]["type"], "thinking");
        assert_eq!(accumulated["content"][1]["type"], "text");
        assert_eq!(accumulated["content"][2]["type"], "thinking");
        assert_eq!(accumulated["content"][2]["thinking"], "");
        assert_eq!(accumulated["content"][3]["type"], "tool_use");
        assert_eq!(accumulated["content"][3]["input"], json!({"path": "a"}));
        assert_eq!(accumulated["stop_reason"], "tool_use");
    }

    #[test]
    fn empty_stop_is_an_empty_completion_error() {
        let mut translator = GeminiTranslator::new("msg_1", "gemini-4-neon", 0, reasoning());
        let error = translator
            .accept(
                &wrapper(json!({"candidates": [{"finishReason": "STOP"}]})),
                None,
            )
            .unwrap_err();
        assert_eq!(error.kind, GeminiStreamErrorKind::EmptyCompletion);
        assert_eq!(error.message, "Gemini completed without producing output");
    }

    #[test]
    fn blocked_prompt_and_unexpected_finish_reasons_name_the_reason() {
        let mut translator = GeminiTranslator::new("msg_1", "gemini-4-neon", 0, reasoning());
        let error = translator
            .accept(
                &wrapper(json!({"promptFeedback": {"blockReason": "SAFETY"}})),
                None,
            )
            .unwrap_err();
        assert_eq!(error.status, 400);
        assert!(error.message.contains("SAFETY"));

        let mut translator = GeminiTranslator::new("msg_1", "gemini-4-neon", 0, reasoning());
        let error = translator
            .accept(
                &wrapper(json!({"candidates": [{"finishReason": "RECITATION"}]})),
                None,
            )
            .unwrap_err();
        assert_eq!(error.kind, GeminiStreamErrorKind::Permanent);
        assert!(error.message.contains("RECITATION"));
    }

    #[test]
    fn end_of_stream_without_finish_reason_is_an_error() {
        let mut translator = GeminiTranslator::new("msg_1", "gemini-4-neon", 0, reasoning());
        translator
            .accept(
                &wrapper(json!({"candidates": [{"content": {"parts": [{"text": "partial"}]}}]})),
                None,
            )
            .unwrap();
        let error = translator.end_of_stream(None).unwrap_err();
        assert!(error.message.contains("without a finish reason"));
    }

    #[test]
    fn tool_call_ids_keep_valid_google_ids_and_generate_stable_fallbacks() {
        let mut translator = GeminiTranslator::new("msg_1", "gemini-4-neon", 0, reasoning());
        let first = translator
            .accept(
                &wrapper(json!({
                    "candidates": [{"content": {"parts": [
                        {"functionCall": {"id": "call_valid", "name": "Read", "args": {}}},
                        {"functionCall": {"name": "Bash", "args": {}}}
                    ]}}]
                })),
                None,
            )
            .unwrap();
        let text = String::from_utf8(first).unwrap();
        assert!(text.contains("call_valid"));
        assert!(text.contains("toolu_"));
        assert_eq!(text.matches("toolu_").count(), 1);
        let mut second = GeminiTranslator::new("msg_1", "gemini-4-neon", 0, reasoning());
        let out = second
            .accept(
                &wrapper(json!({
                    "candidates": [{"content": {"parts": [
                        {"functionCall": {"name": "Bash", "args": {}}}
                    ]}}]
                })),
                None,
            )
            .unwrap();
        let text = String::from_utf8(out).unwrap();
        let generated = text
            .split("toolu_")
            .nth(1)
            .unwrap()
            .split('"')
            .next()
            .unwrap();
        assert_eq!(generated.len(), 24);
    }

    #[test]
    fn tool_call_count_and_argument_limits_fail_before_the_call_is_emitted() {
        let mut translator = GeminiTranslator::new("msg_1", "gemini-4-neon", 0, reasoning());
        for index in 0..MAX_TOOL_CALLS {
            let offers = translator
                .accept(
                    &wrapper(json!({
                        "candidates": [{"content": {"parts": [
                            {"functionCall": {"name": format!("tool_{index}"), "args": {}}}
                        ]}}]
                    })),
                    None,
                )
                .unwrap();
            assert!(!offers.is_empty());
        }
        let error = translator
            .accept(
                &wrapper(json!({
                    "candidates": [{"content": {"parts": [
                        {"functionCall": {"name": "tool_overflow", "args": {}}}
                    ]}}]
                })),
                None,
            )
            .unwrap_err();
        assert!(error.message.contains("too many tool calls"));

        let mut translator = GeminiTranslator::new("msg_1", "gemini-4-neon", 0, reasoning());
        let error = translator
            .accept(
                &wrapper(json!({
                    "candidates": [{"content": {"parts": [
                        {"functionCall": {"name": "tool", "args": {"data": "x".repeat(MAX_TOOL_ARGUMENT_BYTES)}}}
                    ]}}]
                })),
                None,
            )
            .unwrap_err();
        assert!(error.message.contains("arguments exceed"));
    }

    #[test]
    fn frame_parser_handles_split_lines_and_bounds_frames() {
        let mut parser = FrameParser::default();
        let mut frames = parser
            .push(b"data: {\"response\":{\"candidates\":[]}}\r\n\r\ndata: second\n")
            .unwrap();
        assert_eq!(frames.len(), 1);
        assert!(frames[0].contains("response"));
        frames.extend(parser.push(b"\n").unwrap());
        assert_eq!(frames[1], "second");
        let mut oversized = FrameParser::default();
        let huge = vec![b'a'; MAX_STREAM_FRAME_BYTES + 1];
        assert!(oversized.push(&huge).is_err());
    }
}
