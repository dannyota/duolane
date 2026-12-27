use std::collections::HashSet;

use base64::Engine;
use ring::digest;
use serde_json::{Map, Value, json};

use crate::anthropic::schema::MessagesRequest;
use crate::providers::codex::count_tokens::approx_token_count;
use crate::providers::reasoning_signature::ReasoningAccount;
use crate::providers::translate_shared::{
    flatten_system_text, unsupported_block_marker, wrap_reasoning,
};

use super::catalog::EffortSelection;
use super::schema::convert_schema;

const SKIP_THOUGHT_SIGNATURE_VALIDATOR: &str = "skip_thought_signature_validator";
const MAX_OUTPUT_TOKENS: u32 = 65_536;
const MAX_TOOL_CALL_ID_BYTES: usize = 64;

#[derive(Debug)]
enum Block {
    Text(String),
    Inline {
        mime: String,
        data: String,
    },
    ToolUse {
        id: String,
        name: String,
        input: Value,
    },
    ToolResult {
        tool_use_id: String,
        content: Value,
        is_error: bool,
    },
    Thinking {
        text: String,
        signature: Option<String>,
    },
    Marker(String),
}

#[derive(Debug, Clone)]
struct PendingCall {
    original_id: String,
    assigned_id: String,
    name: String,
}

#[derive(Debug, Default)]
struct ToolOutput {
    text: String,
    parts: Vec<Value>,
}

pub fn translate_request(
    body: &MessagesRequest,
    effort: &EffortSelection,
    reasoning: &ReasoningAccount,
) -> Result<Value, String> {
    let system = flatten_system_text(body.extra.get("system")).filter(|text| !text.is_empty());
    let mut contents: Vec<Value> = Vec::new();
    let mut pending_calls: Vec<PendingCall> = Vec::new();
    let mut used_call_ids: HashSet<String> = HashSet::new();
    let mut call_index = 0usize;

    for message in &body.messages {
        match message.role.as_str() {
            "system" => {
                let blocks = parse_blocks(&message.content);
                let mut texts = Vec::new();
                for block in blocks {
                    match block {
                        Block::Text(text) if !text.is_empty() => texts.push(text),
                        Block::Marker(marker) => texts.push(marker),
                        Block::Text(_) => {}
                        other => texts.push(block_marker(&other)),
                    }
                }
                if !texts.is_empty() {
                    push_content(
                        &mut contents,
                        "user",
                        vec![
                            json!({"text": format!("<system_message>\n{}\n</system_message>", texts.join("\n\n"))}),
                        ],
                    );
                }
            }
            "user" => {
                let blocks = parse_blocks(&message.content);
                let mut responses: Vec<Option<Value>> = vec![None; pending_calls.len()];
                let mut other_parts = Vec::new();
                for block in blocks {
                    match block {
                        Block::ToolResult {
                            tool_use_id,
                            content,
                            is_error,
                        } => {
                            let matched =
                                pending_calls.iter().enumerate().find_map(|(index, call)| {
                                    ((call.original_id == tool_use_id
                                        || call.assigned_id == tool_use_id)
                                        && responses[index].is_none())
                                    .then_some(index)
                                });
                            let Some(index) = matched else {
                                other_parts.push(json!({
                                    "text": unsupported_block_marker("tool_result")
                                }));
                                continue;
                            };
                            let call = &pending_calls[index];
                            let output = render_tool_result(&content);
                            let response = if is_error {
                                json!({"error": output.text})
                            } else {
                                json!({"output": output.text})
                            };
                            let mut function_response = Map::new();
                            function_response.insert("id".into(), json!(call.assigned_id));
                            function_response.insert("name".into(), json!(call.name));
                            function_response.insert("response".into(), response);
                            if !output.parts.is_empty() {
                                function_response
                                    .insert("parts".into(), Value::Array(output.parts));
                            }
                            responses[index] =
                                Some(json!({"functionResponse": Value::Object(function_response)}));
                        }
                        Block::Text(text) => {
                            if !text.is_empty() {
                                other_parts.push(json!({"text": text}));
                            }
                        }
                        Block::Inline { mime, data } => {
                            other_parts.push(inline_part(&mime, &data));
                        }
                        Block::Marker(marker) => other_parts.push(json!({"text": marker})),
                        other => other_parts.push(json!({"text": block_marker(&other)})),
                    }
                }
                let mut parts: Vec<Value> = responses.into_iter().flatten().collect();
                parts.extend(other_parts);
                push_content(&mut contents, "user", parts);
                pending_calls.clear();
            }
            "assistant" => {
                let blocks = parse_blocks(&message.content);
                let mut parts = Vec::new();
                let mut calls = Vec::new();
                let mut first_tool_index: Option<usize> = None;
                let mut first_tool_signed = false;
                let mut pending_signature: Option<String> = None;
                for (index, block) in blocks.iter().enumerate() {
                    match block {
                        Block::Thinking { text, signature } => {
                            let replay = reasoning.replay_gemini(signature.as_deref());
                            if let Some(raw) = replay
                                && matches!(blocks.get(index + 1), Some(Block::ToolUse { .. }))
                            {
                                pending_signature = Some(raw);
                                continue;
                            }
                            if !text.is_empty() {
                                parts.push(json!({"text": wrap_reasoning(text)}));
                            }
                        }
                        Block::Text(text) => {
                            if !text.is_empty() {
                                parts.push(json!({"text": text}));
                            }
                        }
                        Block::Inline { mime, data } => {
                            parts.push(inline_part(mime, data));
                        }
                        Block::ToolUse { id, name, input } => {
                            let assigned_id =
                                assign_call_id(id, name, input, call_index, &mut used_call_ids);
                            call_index += 1;
                            let mut function_call = Map::new();
                            function_call.insert("id".into(), json!(assigned_id));
                            function_call.insert("name".into(), json!(name));
                            function_call.insert("args".into(), input.clone());
                            let mut part = Map::new();
                            part.insert("functionCall".into(), Value::Object(function_call));
                            if let Some(signature) = pending_signature.take() {
                                part.insert("thoughtSignature".into(), Value::String(signature));
                                if first_tool_index.is_none() {
                                    first_tool_signed = true;
                                }
                            }
                            if first_tool_index.is_none() {
                                first_tool_index = Some(parts.len());
                            }
                            parts.push(Value::Object(part));
                            calls.push(PendingCall {
                                original_id: id.clone(),
                                assigned_id,
                                name: name.clone(),
                            });
                        }
                        Block::Marker(marker) => parts.push(json!({"text": marker})),
                        other => parts.push(json!({"text": block_marker(other)})),
                    }
                }
                if let Some(index) = first_tool_index
                    && !first_tool_signed
                    && let Some(part) = parts.get_mut(index).and_then(Value::as_object_mut)
                {
                    part.insert(
                        "thoughtSignature".into(),
                        json!(SKIP_THOUGHT_SIGNATURE_VALIDATOR),
                    );
                }
                pending_calls = calls;
                push_content(&mut contents, "model", parts);
            }
            other => {
                return Err(format!("unsupported message role \"{other}\""));
            }
        }
    }

    if contents
        .last()
        .and_then(|content| content.get("role"))
        .and_then(Value::as_str)
        == Some("model")
    {
        return Err("Gemini models do not accept a prefilled assistant turn".to_string());
    }
    if contents.is_empty() {
        return Err("messages must contain at least one user turn".to_string());
    }

    let tools = convert_tools(body)?;
    let tool_choice = convert_tool_choice(body)?;
    let mut request = Map::new();
    request.insert("contents".into(), Value::Array(contents));
    if let Some(system) = system {
        request.insert(
            "systemInstruction".into(),
            json!({"parts": [{"text": system}]}),
        );
    }
    if let Some(tools) = tools {
        request.insert("tools".into(), tools);
    }
    if let Some(tool_config) = tool_choice {
        request.insert("toolConfig".into(), tool_config);
    }
    let mut generation = Map::new();
    if let Some(max_tokens) = body.max_tokens {
        generation.insert(
            "maxOutputTokens".into(),
            json!(max_tokens.min(MAX_OUTPUT_TOKENS)),
        );
    }
    if let Some(stops) = body.extra.get("stop_sequences").and_then(Value::as_array) {
        let stops: Vec<Value> = stops
            .iter()
            .filter(|value| value.is_string())
            .cloned()
            .collect();
        if !stops.is_empty() {
            generation.insert("stopSequences".into(), Value::Array(stops));
        }
    }
    generation.insert(
        "thinkingConfig".into(),
        json!({
            "thinkingLevel": effort.level.as_str(),
            "includeThoughts": effort.include_thoughts
        }),
    );
    request.insert("generationConfig".into(), Value::Object(generation));
    Ok(Value::Object(request))
}

pub fn envelope(wire_model: &str, project: &str, request: Value) -> Value {
    json!({
        "model": wire_model,
        "project": project,
        "request": request
    })
}

fn parse_blocks(content: &Value) -> Vec<Block> {
    match content {
        Value::String(text) => vec![Block::Text(text.clone())],
        Value::Array(items) => items.iter().map(parse_block).collect(),
        _ => Vec::new(),
    }
}

fn parse_block(value: &Value) -> Block {
    let Some(kind) = value.get("type").and_then(Value::as_str) else {
        return Block::Marker(unsupported_block_marker("unknown"));
    };
    match kind {
        "text" => Block::Text(
            value
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
        ),
        "image" => {
            image_block(value).unwrap_or_else(|| Block::Marker(unsupported_block_marker("image")))
        }
        "document" => document_block(value)
            .unwrap_or_else(|| Block::Marker(unsupported_block_marker("document"))),
        "tool_use" => Block::ToolUse {
            id: value
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            name: value
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            input: value
                .get("input")
                .filter(|input| !input.is_null())
                .cloned()
                .unwrap_or_else(|| json!({})),
        },
        "tool_result" => Block::ToolResult {
            tool_use_id: value
                .get("tool_use_id")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            content: value
                .get("content")
                .cloned()
                .unwrap_or_else(|| Value::String(String::new())),
            is_error: value
                .get("is_error")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        },
        "thinking" => Block::Thinking {
            text: value
                .get("thinking")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            signature: value
                .get("signature")
                .and_then(Value::as_str)
                .map(str::to_string),
        },
        other => Block::Marker(unsupported_block_marker(other)),
    }
}

fn source_of(value: &Value) -> Option<(&str, &str, &str)> {
    let source = value.get("source")?.as_object()?;
    let kind = source.get("type")?.as_str()?;
    let media_type = source
        .get("media_type")
        .and_then(Value::as_str)
        .unwrap_or("");
    let data = source
        .get("data")
        .or_else(|| source.get("text"))
        .and_then(Value::as_str)?;
    Some((kind, media_type, data))
}

fn image_block(value: &Value) -> Option<Block> {
    let (kind, media_type, data) = source_of(value)?;
    if kind != "base64" || data.is_empty() {
        return None;
    }
    if !matches!(media_type, "image/png" | "image/jpeg" | "image/webp") {
        return None;
    }
    Some(Block::Inline {
        mime: media_type.to_string(),
        data: data.to_string(),
    })
}

fn document_block(value: &Value) -> Option<Block> {
    let (kind, media_type, data) = source_of(value)?;
    match kind {
        "text" => Some(Block::Text(data.to_string())),
        "base64" if media_type == "application/pdf" && !data.is_empty() => Some(Block::Inline {
            mime: media_type.to_string(),
            data: data.to_string(),
        }),
        "base64" if media_type == "text/plain" && !data.is_empty() => {
            let decoded = base64::engine::general_purpose::STANDARD
                .decode(data)
                .ok()?;
            let text = String::from_utf8(decoded).ok()?;
            Some(Block::Text(text))
        }
        _ => None,
    }
}

fn inline_part(mime: &str, data: &str) -> Value {
    json!({"inlineData": {"mimeType": mime, "data": data}})
}

fn block_marker(block: &Block) -> String {
    match block {
        Block::ToolUse { .. } => unsupported_block_marker("tool_use"),
        Block::ToolResult { .. } => unsupported_block_marker("tool_result"),
        Block::Thinking { .. } => unsupported_block_marker("thinking"),
        Block::Inline { .. } => unsupported_block_marker("image"),
        Block::Marker(marker) => marker.clone(),
        Block::Text(text) => text.clone(),
    }
}

fn render_tool_result(content: &Value) -> ToolOutput {
    let mut output = ToolOutput::default();
    let blocks = match content {
        Value::String(text) => vec![Block::Text(text.clone())],
        Value::Array(items) => items.iter().map(parse_block).collect(),
        _ => Vec::new(),
    };
    let mut texts = Vec::new();
    for block in blocks {
        match block {
            Block::Text(text) => texts.push(text),
            Block::Inline { mime, data } => output.parts.push(inline_part(&mime, &data)),
            Block::Marker(marker) => texts.push(marker),
            other => texts.push(block_marker(&other)),
        }
    }
    output.text = texts.join("\n");
    output
}

fn push_content(contents: &mut Vec<Value>, role: &str, parts: Vec<Value>) {
    if parts.is_empty() {
        return;
    }
    if let Some(last) = contents.last_mut()
        && last.get("role").and_then(Value::as_str) == Some(role)
        && let Some(existing) = last.get_mut("parts").and_then(Value::as_array_mut)
    {
        existing.extend(parts);
        return;
    }
    contents.push(json!({"role": role, "parts": parts}));
}

fn valid_call_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_TOOL_CALL_ID_BYTES
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
}

fn assign_call_id(
    original: &str,
    name: &str,
    input: &Value,
    index: usize,
    used: &mut HashSet<String>,
) -> String {
    if valid_call_id(original) && used.insert(original.to_string()) {
        return original.to_string();
    }
    let base = serde_json::to_string(&json!([original, name, input, index,]))
        .unwrap_or_else(|_| original.to_string());
    let mut salt = 0usize;
    loop {
        let input = if salt == 0 {
            base.clone()
        } else {
            format!("{base}#{salt}")
        };
        let digest = digest::digest(&digest::SHA256, input.as_bytes());
        let hex: String = digest
            .as_ref()
            .iter()
            .take(12)
            .map(|byte| format!("{byte:02x}"))
            .collect();
        let candidate = format!("toolu_{hex}");
        if used.insert(candidate.clone()) {
            return candidate;
        }
        salt += 1;
    }
}

pub fn call_id_from_response_id(response_id: &str, index: usize) -> String {
    let input = format!("{response_id}:{index}");
    let digest = digest::digest(&digest::SHA256, input.as_bytes());
    let hex: String = digest
        .as_ref()
        .iter()
        .take(12)
        .map(|byte| format!("{byte:02x}"))
        .collect();
    format!("toolu_{hex}")
}

fn convert_tools(body: &MessagesRequest) -> Result<Option<Value>, String> {
    let Some(tools) = body.extra.get("tools").and_then(Value::as_array) else {
        return Ok(None);
    };
    let mut declarations = Vec::new();
    for tool in tools {
        let kind = tool.get("type").and_then(Value::as_str).unwrap_or("");
        if kind.starts_with("web_search") {
            return Err("web search is not available on Gemini models".to_string());
        }
        let Some(name) = tool
            .get("name")
            .and_then(Value::as_str)
            .filter(|name| !name.is_empty())
        else {
            continue;
        };
        if name == "DeferredToolPlaceholder" {
            continue;
        }
        let mut declaration = Map::new();
        declaration.insert("name".into(), json!(name));
        if let Some(description) = tool.get("description").and_then(Value::as_str) {
            declaration.insert("description".into(), json!(description));
        }
        let schema = tool
            .get("input_schema")
            .cloned()
            .unwrap_or_else(|| json!({}));
        declaration.insert("parametersJsonSchema".into(), convert_schema(&schema));
        declarations.push(Value::Object(declaration));
    }
    if declarations.is_empty() {
        return Ok(None);
    }
    Ok(Some(json!([{"functionDeclarations": declarations}])))
}

fn convert_tool_choice(body: &MessagesRequest) -> Result<Option<Value>, String> {
    let Some(choice) = body.extra.get("tool_choice") else {
        return Ok(None);
    };
    let config = match choice {
        Value::String(value) => function_calling_config(match value.as_str() {
            "auto" => ("AUTO", None),
            "none" => ("NONE", None),
            "any" | "required" => ("ANY", None),
            _ => return Err(format!("invalid tool_choice \"{value}\"")),
        }),
        Value::Object(map) => {
            let kind = map.get("type").and_then(Value::as_str).unwrap_or("auto");
            if kind.starts_with("web_search") {
                return Err("web search is not available on Gemini models".to_string());
            }
            match kind {
                "auto" => function_calling_config(("AUTO", None)),
                "none" => function_calling_config(("NONE", None)),
                "any" | "required" => function_calling_config(("ANY", None)),
                "tool" => {
                    let Some(name) = map
                        .get("name")
                        .and_then(Value::as_str)
                        .filter(|name| !name.is_empty())
                    else {
                        return Err("tool_choice tool requires a name".to_string());
                    };
                    function_calling_config(("ANY", Some(name)))
                }
                other => return Err(format!("invalid tool_choice type \"{other}\"")),
            }
        }
        Value::Null => return Ok(None),
        _ => return Err("invalid tool_choice".to_string()),
    };
    Ok(Some(json!({"functionCallingConfig": config})))
}

fn function_calling_config((mode, allowed): (&str, Option<&str>)) -> Value {
    let mut config = Map::new();
    config.insert("mode".into(), json!(mode));
    if let Some(name) = allowed {
        config.insert("allowedFunctionNames".into(), json!([name]));
    }
    Value::Object(config)
}

pub fn estimate_tokens(request: &Value) -> u64 {
    let mut total = 0u64;
    if let Some(parts) = request
        .pointer("/systemInstruction/parts")
        .and_then(Value::as_array)
    {
        for part in parts {
            if let Some(text) = part.get("text").and_then(Value::as_str) {
                total += approx_token_count(text);
            }
        }
    }
    if let Some(contents) = request.get("contents").and_then(Value::as_array) {
        for content in contents {
            total += 4;
            if let Some(parts) = content.get("parts").and_then(Value::as_array) {
                for part in parts {
                    total += estimate_part(part);
                }
            }
        }
    }
    if let Some(tools) = request.get("tools") {
        total += approx_token_count(&serde_json::to_string(tools).unwrap_or_default());
        total += 4;
    }
    total.max(1)
}

fn estimate_part(part: &Value) -> u64 {
    if let Some(text) = part.get("text").and_then(Value::as_str) {
        return approx_token_count(text);
    }
    if part.get("inlineData").is_some() {
        return 2000;
    }
    if let Some(call) = part.get("functionCall") {
        let name = call.get("name").and_then(Value::as_str).unwrap_or("");
        let args = call.get("args").map(Value::to_string).unwrap_or_default();
        return approx_token_count(name) + approx_token_count(&args);
    }
    if let Some(response) = part.get("functionResponse") {
        let body = response
            .get("response")
            .map(Value::to_string)
            .unwrap_or_default();
        let mut total = approx_token_count(&body);
        if let Some(parts) = response.get("parts").and_then(Value::as_array) {
            total += parts.iter().map(estimate_part).sum::<u64>();
        }
        return total;
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(value: Value) -> MessagesRequest {
        serde_json::from_value(value).unwrap()
    }

    fn translate(value: Value) -> Value {
        let body = request(value);
        let reasoning = ReasoningAccount::for_gemini_project("toy-project");
        translate_request(
            &body,
            &EffortSelection {
                level: super::super::catalog::Level::High,
                include_thoughts: true,
            },
            &reasoning,
        )
        .unwrap()
    }

    #[test]
    fn system_text_and_messages_translate_without_sampling_or_cache_fields() {
        let value = translate(json!({
            "model": "gemini-4-neon",
            "max_tokens": 99999,
            "system": [
                {"type": "text", "text": "x-anthropic-billing-header: ignore"},
                {"type": "text", "text": "You are helpful."}
            ],
            "messages": [
                {"role": "user", "content": [
                    {"type": "text", "text": "hello"},
                    {"type": "text", "text": "world"}
                ]},
                {"role": "assistant", "content": "answer"},
                {"role": "system", "content": "now system"},
                {"role": "user", "content": "next"}
            ],
            "temperature": 0.2,
            "top_p": 0.9,
            "stop_sequences": ["STOP"],
            "cache_control": {"type": "ephemeral"}
        }));
        assert_eq!(
            value["systemInstruction"],
            json!({"parts": [{"text": "You are helpful."}]})
        );
        assert_eq!(value["contents"][0]["role"], "user");
        assert_eq!(
            value["contents"][0]["parts"],
            json!([{"text": "hello"}, {"text": "world"}])
        );
        assert_eq!(value["contents"][1]["role"], "model");
        assert_eq!(value["contents"][2]["role"], "user");
        assert_eq!(
            value["contents"][2]["parts"][0]["text"],
            "<system_message>\nnow system\n</system_message>"
        );
        assert_eq!(value["generationConfig"]["maxOutputTokens"], 65536);
        assert_eq!(value["generationConfig"]["stopSequences"], json!(["STOP"]));
        assert!(value.get("temperature").is_none());
        assert!(value.get("cache_control").is_none());
    }

    #[test]
    fn image_and_document_blocks_become_inline_data_or_markers() {
        let value = translate(json!({
            "model": "gemini-4-neon",
            "messages": [{"role": "user", "content": [
                {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "AAAA"}},
                {"type": "image", "source": {"type": "url", "url": "https://example.test/a.png"}},
                {"type": "document", "source": {"type": "text", "media_type": "text/plain", "data": "doc"}},
                {"type": "document", "source": {"type": "base64", "media_type": "application/pdf", "data": "BBBB"}},
                {"type": "document", "source": {"type": "base64", "media_type": "video/mp4", "data": "CCCC"}}
            ]}]
        }));
        let parts = value["contents"][0]["parts"].as_array().unwrap();
        assert_eq!(
            parts[0],
            json!({"inlineData": {"mimeType": "image/png", "data": "AAAA"}})
        );
        assert_eq!(
            parts[1],
            json!({"text": "[unsupported content block omitted: image]"})
        );
        assert_eq!(parts[2], json!({"text": "doc"}));
        assert_eq!(
            parts[3],
            json!({"inlineData": {"mimeType": "application/pdf", "data": "BBBB"}})
        );
        assert_eq!(
            parts[4],
            json!({"text": "[unsupported content block omitted: document]"})
        );
    }

    #[test]
    fn tool_calls_and_results_keep_order_ids_and_error_shape() {
        let value = translate(json!({
            "model": "gemini-4-neon",
            "messages": [
                {"role": "user", "content": "run"},
                {"role": "assistant", "content": [
                    {"type": "tool_use", "id": "call_1", "name": "Read", "input": {"path": "a"}},
                    {"type": "tool_use", "id": "bad id", "name": "Bash", "input": {"cmd": "true"}}
                ]},
                {"role": "user", "content": [
                    {"type": "text", "text": "after"},
                    {"type": "tool_result", "tool_use_id": "bad id", "content": "ok", "is_error": false},
                    {"type": "tool_result", "tool_use_id": "call_1", "content": "fail", "is_error": true},
                    {"type": "tool_result", "tool_use_id": "missing", "content": "x"}
                ]}
            ]
        }));
        let model = &value["contents"][1]["parts"];
        assert_eq!(model[0]["functionCall"]["id"], "call_1");
        assert_eq!(
            model[0]["thoughtSignature"],
            SKIP_THOUGHT_SIGNATURE_VALIDATOR
        );
        let generated = model[1]["functionCall"]["id"].as_str().unwrap();
        assert!(generated.starts_with("toolu_"));
        assert_eq!(generated.len(), 30);
        assert!(model[1].get("thoughtSignature").is_none());
        let user = value["contents"][2]["parts"].as_array().unwrap();
        assert_eq!(user[0]["functionResponse"]["id"], "call_1");
        assert_eq!(
            user[0]["functionResponse"]["response"],
            json!({"error": "fail"})
        );
        assert_eq!(user[1]["functionResponse"]["id"], generated);
        assert_eq!(user[1]["functionResponse"]["name"], "Bash");
        assert_eq!(
            user[1]["functionResponse"]["response"],
            json!({"output": "ok"})
        );
        assert_eq!(user[2], json!({"text": "after"}));
        assert_eq!(
            user[3],
            json!({"text": "[unsupported content block omitted: tool_result]"})
        );
    }

    #[test]
    fn tool_result_images_go_in_function_response_parts() {
        let value = translate(json!({
            "model": "gemini-4-neon",
            "messages": [
                {"role": "assistant", "content": [
                    {"type": "tool_use", "id": "call_1", "name": "View", "input": {}}
                ]},
                {"role": "user", "content": [
                    {"type": "tool_result", "tool_use_id": "call_1", "content": [
                        {"type": "text", "text": "look"},
                        {"type": "image", "source": {"type": "base64", "media_type": "image/jpeg", "data": "DDDD"}}
                    ]}
                ]}
            ]
        }));
        let response = &value["contents"][1]["parts"][0]["functionResponse"];
        assert_eq!(response["response"], json!({"output": "look"}));
        assert_eq!(
            response["parts"],
            json!([{"inlineData": {"mimeType": "image/jpeg", "data": "DDDD"}}])
        );
    }

    #[test]
    fn thought_signatures_replay_only_on_the_following_tool_call() {
        let reasoning = ReasoningAccount::for_gemini_project("toy-project");
        let signature = reasoning.sign_gemini("opaque-thought").unwrap();
        let value = translate(json!({
            "model": "gemini-4-neon",
            "messages": [
                {"role": "assistant", "content": [
                    {"type": "thinking", "thinking": "secret summary", "signature": signature},
                    {"type": "tool_use", "id": "call_1", "name": "Read", "input": {"path": "a"}}
                ]},
                {"role": "user", "content": [
                    {"type": "tool_result", "tool_use_id": "call_1", "content": "ok"}
                ]}
            ]
        }));
        let parts = value["contents"][0]["parts"].as_array().unwrap();
        assert_eq!(parts.len(), 1);
        assert_eq!(parts[0]["thoughtSignature"], "opaque-thought");
        assert!(value.to_string().find("secret summary").is_none());
        assert_eq!(
            value["contents"][1]["parts"][0]["functionResponse"]["id"],
            "call_1"
        );

        let mut no_call = request(json!({
            "model": "gemini-4-neon",
            "messages": [{"role": "user", "content": "hi"}]
        }));
        no_call.messages.push(crate::anthropic::schema::Message {
            role: "assistant".into(),
            content: json!([
                {"type": "thinking", "thinking": "summary", "signature": signature},
                {"type": "text", "text": "answer"}
            ]),
        });
        no_call.messages.push(crate::anthropic::schema::Message {
            role: "user".into(),
            content: json!("next"),
        });
        let value = translate_request(
            &no_call,
            &EffortSelection {
                level: super::super::catalog::Level::High,
                include_thoughts: true,
            },
            &reasoning,
        )
        .unwrap();
        assert_eq!(
            value["contents"][1]["parts"][0],
            json!({"text": "<previous_reasoning>\nsummary\n</previous_reasoning>"})
        );
    }

    #[test]
    fn history_prefix_bytes_are_stable_across_turns_and_origins() {
        let reasoning = ReasoningAccount::for_gemini_project("toy-project");
        let signature = reasoning.sign_gemini("opaque-thought").unwrap();
        let codex_signature = "duolane:codex:v1:def0b17f603285ef:cnNfMQ:gAAAAsecret";
        let base = json!({
            "model": "gemini-4-neon",
            "system": "system",
            "messages": [
                {"role": "user", "content": "first"},
                {"role": "assistant", "content": [
                    {"type": "thinking", "thinking": "plan", "signature": signature},
                    {"type": "tool_use", "id": "call_1", "name": "Read", "input": {"path": "a"}}
                ]},
                {"role": "user", "content": [
                    {"type": "tool_result", "tool_use_id": "call_1", "content": "ok"}
                ]},
                {"role": "assistant", "content": [
                    {"type": "thinking", "thinking": "from codex", "signature": codex_signature},
                    {"type": "text", "text": "done"}
                ]},
                {"role": "user", "content": "second"}
            ]
        });
        let effort = EffortSelection {
            level: super::super::catalog::Level::High,
            include_thoughts: true,
        };
        let first = translate_request(&request(base.clone()), &effort, &reasoning).unwrap();
        let mut extended = base.clone();
        extended["messages"].as_array_mut().unwrap().extend([
            json!({"role":"assistant","content":"later answer"}),
            json!({"role":"user","content":"third"}),
        ]);
        let second = translate_request(&request(extended), &effort, &reasoning).unwrap();
        let prefix = first["contents"].as_array().unwrap();
        let later = second["contents"].as_array().unwrap();
        assert_eq!(
            serde_json::to_vec(prefix).unwrap(),
            serde_json::to_vec(&later[..prefix.len()]).unwrap()
        );
        assert_eq!(first["systemInstruction"], second["systemInstruction"]);
        let fresh = translate_request(&request(base), &effort, &reasoning).unwrap();
        assert_eq!(first, fresh);
        assert_eq!(
            first["contents"][3]["parts"][0]["text"],
            "<previous_reasoning>\nfrom codex\n</previous_reasoning>"
        );
    }

    #[test]
    fn prefilled_assistant_turn_is_refused() {
        let body = request(json!({
            "model": "gemini-4-neon",
            "messages": [
                {"role": "user", "content": "hi"},
                {"role": "assistant", "content": "prefill"}
            ]
        }));
        let error = translate_request(
            &body,
            &EffortSelection {
                level: super::super::catalog::Level::High,
                include_thoughts: true,
            },
            &ReasoningAccount::default(),
        )
        .unwrap_err();
        assert!(error.contains("prefilled"), "{error}");
    }

    #[test]
    fn tools_drop_placeholder_convert_schemas_and_map_tool_choice() {
        let value = translate(json!({
            "model": "gemini-4-neon",
            "messages": [{"role": "user", "content": "hi"}],
            "tools": [
                {"name": "DeferredToolPlaceholder", "defer_loading": true, "input_schema": {"type": "object"}},
                {"name": "Read", "description": "Read a file", "input_schema": {
                    "type": "object",
                    "properties": {"path": {"type": "string", "pattern": "^/.*"}},
                    "required": ["path"]
                }}
            ],
            "tool_choice": {"type": "tool", "name": "Read", "disable_parallel_tool_use": true}
        }));
        let declarations = value["tools"][0]["functionDeclarations"]
            .as_array()
            .unwrap();
        assert_eq!(declarations.len(), 1);
        assert_eq!(declarations[0]["name"], "Read");
        assert_eq!(
            declarations[0]["parametersJsonSchema"]["properties"]["path"]["description"],
            "Constraint: pattern \"^/.*\""
        );
        assert_eq!(
            value["toolConfig"],
            json!({"functionCallingConfig": {"mode": "ANY", "allowedFunctionNames": ["Read"]}})
        );
    }

    #[test]
    fn hosted_web_search_is_refused() {
        let body = request(json!({
            "model": "gemini-4-neon",
            "messages": [{"role": "user", "content": "search"}],
            "tools": [{"type": "web_search_20250305", "name": "web_search"}]
        }));
        let error = translate_request(
            &body,
            &EffortSelection {
                level: super::super::catalog::Level::High,
                include_thoughts: true,
            },
            &ReasoningAccount::default(),
        )
        .unwrap_err();
        assert_eq!(error, "web search is not available on Gemini models");
    }
}
