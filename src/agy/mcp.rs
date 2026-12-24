use super::local::Workspace;
use std::io::{self, BufRead, Read, Write};
use std::sync::Arc;

use anyhow::{Result, anyhow};
use serde_json::{Value, json};
use tokio::sync::{Semaphore, mpsc};

use super::{
    hub::Request,
    local,
    printable::{quoted_path, single_line},
};

struct Tool {
    name: &'static str,
    op: &'static str,
    description: &'static str,
    schema: fn() -> Value,
}

const TOOLS: &[Tool] = &[
    Tool {
        name: "agy_list_sessions",
        op: "list",
        description: "List workspace sessions",
        schema: list_schema,
    },
    Tool {
        name: "agy_create_session",
        op: "create",
        description: "Create a workspace session and return model_options and effort_options",
        schema: empty_schema,
    },
    Tool {
        name: "agy_get_session",
        op: "get_session",
        description: "Open a saved session of this project and return its current model, effort, model_options, and effort_options",
        schema: session_schema,
    },
    Tool {
        name: "agy_create_review_session",
        op: "create_review",
        description: "Create a workspace session for review turns and return model_options and effort_options; the bridge runs it with the read-only review profile",
        schema: empty_schema,
    },
    Tool {
        name: "agy_get_review_session",
        op: "resume_review",
        description: "Open a saved session of this project for review turns and return its current model, effort, model_options, and effort_options; the bridge runs it with the read-only review profile",
        schema: session_schema,
    },
    Tool {
        name: "agy_send_message",
        op: "send",
        description: "Start a turn in a saved session",
        schema: send_schema,
    },
    Tool {
        name: "agy_send_review",
        op: "send_review",
        description: "Start a review turn in a session from agy_create_review_session or agy_get_review_session; the read-only policy lets it read named files only and is not a sandbox. A review_policy_violation result or a review setup error is an incomplete review that must not be retried automatically",
        schema: review_send_schema,
    },
    Tool {
        name: "agy_get_status",
        op: "status",
        description: "Read task events and status",
        schema: status_schema,
    },
    Tool {
        name: "agy_get_quota",
        op: "quota",
        description: "Check account quota",
        schema: empty_schema,
    },
    Tool {
        name: "agy_cancel",
        op: "cancel",
        description: "Cancel a task",
        schema: cancel_schema,
    },
];

fn list_schema() -> Value {
    json!({"type":"object","properties":{"cursor":{"type":"string"}},"additionalProperties":false})
}
fn empty_schema() -> Value {
    json!({"type":"object","properties":{},"additionalProperties":false})
}
fn session_schema() -> Value {
    json!({"type":"object","properties":{"session_id":{"type":"string"}},"required":["session_id"],"additionalProperties":false})
}
fn send_schema() -> Value {
    json!({"type":"object","properties":{"session_id":{"type":"string"},"message":{"type":"string"},"model":{"type":"string","description":"Select an Antigravity model for this turn. Use an exact ID from model_options returned by agy_create_session or agy_get_session. Pass the ID again on future turns to keep using that model. Omit it to use the model Antigravity selects when it opens the session."},"effort":{"type":"string","description":"Reasoning effort for this turn. effort_options describes the current model; after a model switch the bridge negotiates against the new model. An advertised level stays exact; otherwise ranked levels low, medium, high, xhigh, max downgrade to the highest offered level no greater than requested, never upgrade. Omit it to keep the session's current level. Status reports the applied effort and requested_effort only on downgrade."},"timeout_secs":{"type":"integer","minimum":0,"description":"Omit for the bridge default; 0 means no limit and requires an unlimited ceiling. Other values must not exceed the bridge ceiling."}},"required":["session_id","message"],"additionalProperties":false})
}
fn review_send_schema() -> Value {
    let mut schema = send_schema();
    schema["properties"]["review_policy"] = json!({"type":"string","enum":["read_only"],"description":"The only accepted value is read_only. Omitting it still runs the read-only review policy."});
    schema
}
fn status_schema() -> Value {
    json!({"type":"object","properties":{"task_id":{"type":"string"},"cursor":{"type":"integer","minimum":0},"wait_secs":{"type":"integer","minimum":0,"maximum":60},"include_events":{"type":"boolean"},"include_prompt":{"type":"boolean"}},"required":["task_id"],"additionalProperties":false})
}
fn cancel_schema() -> Value {
    json!({"type":"object","properties":{"task_id":{"type":"string"}},"required":["task_id"],"additionalProperties":false})
}

fn tool_request(name: &str, arguments: Value) -> Result<Request> {
    let op = TOOLS
        .iter()
        .find(|tool| tool.name == name)
        .ok_or_else(|| anyhow!("unknown tool"))?
        .op;
    let mut args = arguments
        .as_object()
        .cloned()
        .ok_or_else(|| anyhow!("invalid arguments"))?;
    if args.contains_key("op")
        || (name == "agy_get_status"
            && args
                .get("wait_secs")
                .is_some_and(|v| v.as_u64().is_none_or(|n| n > 60)))
    {
        return Err(anyhow!("invalid arguments"));
    }
    if op == "send_review" {
        args.entry("review_policy")
            .or_insert_with(|| json!("read_only"));
    }
    args.insert("op".to_owned(), json!(op));
    serde_json::from_value(Value::Object(args)).map_err(|_| anyhow!("invalid arguments"))
}

fn tools() -> Value {
    Value::Array(TOOLS.iter().map(|tool| json!({"name":tool.name,"description":tool.description,"inputSchema":(tool.schema)()})).collect())
}

fn task_hook(env: impl Fn(&str) -> Option<std::ffi::OsString>) -> bool {
    env("DUOLANE_AGY_TASK_HOOK").is_some_and(|value| value == "1")
}

fn instructions(workspace: &Workspace, task_hook: bool) -> String {
    let path = single_line(&workspace.path.to_string_lossy());
    let quoted_path = quoted_path(&workspace.path);
    let ending = if task_hook {
        format!(
            "This server runs from the duolane Claude Code plugin, whose hook tells the main conversation when a task started with agy_send_message or agy_send_review ends, with its task ID and status but not its result, so you need not start duolane agy wait for those tasks; read the result with agy_get_status when the report arrives. A report for a task whose result you already read, or that you cancelled, needs no action. If Claude Code settings disable hooks (disableAllHooks or allowManagedHooksOnly) and you have a shell, run `duolane agy wait --workspace {quoted_path} TASK_ID` in the background after each send instead; a report that says no further report will follow names the same command. The report reaches only the main conversation and only while this session stays open, so a subagent, or a session that ends before the task, waits with agy_get_status and wait_secs instead."
        )
    } else {
        format!(
            "If you have a shell, you can run `duolane agy wait --workspace {quoted_path} TASK_ID` in the background after agy_send_message or agy_send_review and read the printed JSON when it exits."
        )
    };
    format!(
        "Antigravity sessions for the project at {path}. Every session and task these tools return belongs to this project only. Use agy_get_quota to check account quota. Use agy_list_sessions or agy_create_session to pick a session (agy_create_review_session or agy_get_review_session for a review session), agy_send_message or agy_send_review to start a turn (it returns a task ID at once), agy_get_status to read progress and the result, and agy_cancel to stop a task. agy_send_message and agy_send_review can take a model ID from model_options and an effort level from effort_options returned by agy_create_session or agy_get_session; effort_options depend on the model currently selected; after switching models the bridge negotiates effort against the new model. Ranked levels low, medium, high, xhigh, max automatically downgrade to the highest offered level no greater than requested, never upgrade. Status effort is the confirmed level and requested_effort appears on downgrade. A failed task with quota_exhausted is not a review result and must not be retried automatically. quota_unconfirmed means the quota notice could not be confirmed. agy_send_review takes review_policy: \"read_only\". A review_policy_violation stop reason, or the setup errors review policy unavailable and review blocked by ..., means an incomplete review that must not be retried automatically. Use include_events: false for a terminal result and include_prompt: true for manual takeover. If a status field is rejected, read again with the full UUID and without the new fields, passing each reply's next_cursor as cursor on the next wait. Pass wait_secs to agy_get_status to wait for progress instead of polling, read result when the task finishes, repeat model on each turn that needs it, and tell Antigravity when a task must not change files, because the bridge may let it act without asking. {ending}"
    )
}

fn error(id: Value, code: i32, message: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})
}

pub(super) async fn dispatch(
    frame: Value,
    workspace: &Workspace,
    task_hook: bool,
) -> Option<Value> {
    let Some(obj) = frame.as_object() else {
        return Some(error(Value::Null, -32600, "Invalid Request"));
    };
    let id = obj.get("id").cloned();
    let valid_id = id
        .as_ref()
        .is_none_or(|id| id.is_string() || id.is_number() || id.is_null());
    let Some(method) = obj.get("method").and_then(Value::as_str) else {
        return Some(error(Value::Null, -32600, "Invalid Request"));
    };
    if obj.get("jsonrpc") != Some(&json!("2.0"))
        || !valid_id
        || obj.get("params").is_some_and(|v| !v.is_object())
    {
        return Some(error(id.unwrap_or(Value::Null), -32600, "Invalid Request"));
    }
    let id = id?;
    let params = obj.get("params").cloned().unwrap_or_else(|| json!({}));
    let result = match method {
        "initialize" => {
            let Some(version) = params.get("protocolVersion").and_then(Value::as_str) else {
                return Some(error(id, -32602, "Invalid params"));
            };
            let selected = if matches!(version, "2024-11-05" | "2025-03-26" | "2025-06-18") {
                version
            } else {
                "2025-06-18"
            };
            let instructions = instructions(workspace, task_hook);
            json!({"protocolVersion":selected,"capabilities":{"tools":{}},"serverInfo":{"name":"duolane-agy","version":env!("CARGO_PKG_VERSION")},"instructions":instructions})
        }
        "ping" => json!({}),
        "tools/list" => json!({"tools":tools()}),
        "tools/call" => {
            let Some(name) = params.get("name").and_then(Value::as_str) else {
                return Some(error(id, -32602, "Invalid params"));
            };
            let args = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            let request = match tool_request(name, args) {
                Ok(request) => request,
                Err(_) => return Some(error(id, -32602, "Invalid params")),
            };
            match local::request(workspace, request).await {
                Ok(mut value) => {
                    if super::wire::bound_reply(&mut value, |value| json!({"jsonrpc":"2.0","id":id,"result":{"content":[{"type":"text","text":value.to_string()}]}})).is_err() { return Some(error(id, -32603, "Response exceeds limit")); }
                    json!({"content":[{"type":"text","text":value.to_string()}]})
                }
                Err(error) => {
                    json!({"content":[{"type":"text","text":error.to_string()}],"isError":true})
                }
            }
        }
        _ => return Some(error(id, -32601, "Method not found")),
    };
    Some(json!({"jsonrpc":"2.0","id":id,"result":result}))
}

fn wait_writer(
    done: &std::sync::mpsc::Receiver<io::Result<()>>,
    timeout: std::time::Duration,
) -> Result<()> {
    done.recv_timeout(timeout)
        .map_err(|_| anyhow!("MCP output did not finish"))??;
    Ok(())
}

pub fn run(workspace: Workspace, env: impl Fn(&str) -> Option<std::ffi::OsString>) -> Result<()> {
    let task_hook = task_hook(env);
    let workspace = Arc::new(workspace);
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    let slots = Arc::new(Semaphore::new(16));
    let long_polls = Arc::new(Semaphore::new(8));
    let (tx, mut rx) = mpsc::channel::<Value>(16);
    let (done_tx, done_rx) = std::sync::mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let result = (|| -> io::Result<()> {
            let stdout = io::stdout();
            let mut output = stdout.lock();
            while let Some(value) = rx.blocking_recv() {
                let bytes = serde_json::to_vec(&value)?;
                if bytes.len() > 1024 * 1024 {
                    let id = value.get("id").cloned().unwrap_or(Value::Null);
                    let fallback = error(id, -32603, "Response exceeds limit");
                    let bytes = serde_json::to_vec(&fallback)?;
                    if bytes.len() <= 1024 * 1024 {
                        output.write_all(&bytes)?;
                    } else {
                        output.write_all(b"{\"jsonrpc\":\"2.0\",\"id\":null,\"error\":{\"code\":-32603,\"message\":\"Response exceeds limit\"}}")?;
                    }
                } else {
                    output.write_all(&bytes)?;
                }
                output.write_all(b"\n")?;
                output.flush()?;
            }
            Ok(())
        })();
        let _ = done_tx.send(result);
    });
    let stdin = io::stdin();
    let mut input = stdin.lock();
    loop {
        let mut frame = Vec::new();
        let count = (&mut input)
            .take(1024 * 1024 + 2)
            .read_until(b'\n', &mut frame)?;
        if count == 0 {
            break;
        }
        if frame.len() > 1024 * 1024 + 1 || frame.last() != Some(&b'\n') {
            runtime
                .block_on(async {
                    tokio::time::timeout(
                        std::time::Duration::from_secs(2),
                        tx.send(error(Value::Null, -32700, "Parse error")),
                    )
                    .await
                })
                .map_err(|_| anyhow!("MCP output stalled"))?
                .map_err(|_| anyhow!("MCP output closed"))?;
            break;
        }
        let mut frame: Value = match serde_json::from_slice(&frame) {
            Ok(frame) => frame,
            Err(_) => {
                runtime
                    .block_on(async {
                        tokio::time::timeout(
                            std::time::Duration::from_secs(2),
                            tx.send(error(Value::Null, -32700, "Parse error")),
                        )
                        .await
                    })
                    .map_err(|_| anyhow!("MCP output stalled"))?
                    .map_err(|_| anyhow!("MCP output closed"))?;
                continue;
            }
        };
        let is_cancel = frame.get("method").and_then(Value::as_str) == Some("tools/call")
            && frame.pointer("/params/name").and_then(Value::as_str) == Some("agy_cancel");
        let permit = if !is_cancel && slots.available_permits() <= 1 {
            None
        } else {
            slots.clone().try_acquire_owned().ok()
        };
        let Some(permit) = permit else {
            if let Some(id) = frame.get("id").cloned() {
                runtime
                    .block_on(async {
                        tokio::time::timeout(
                            std::time::Duration::from_secs(2),
                            tx.send(error(id, -32000, "too many concurrent requests")),
                        )
                        .await
                    })
                    .map_err(|_| anyhow!("MCP output stalled"))?
                    .map_err(|_| anyhow!("MCP output closed"))?;
            }
            continue;
        };
        let is_wait = frame.get("method").and_then(Value::as_str) == Some("tools/call")
            && frame.pointer("/params/name").and_then(Value::as_str) == Some("agy_get_status")
            && frame
                .pointer("/params/arguments/wait_secs")
                .and_then(Value::as_u64)
                .is_some_and(|n| (1..=60).contains(&n));
        let wait_permit = if is_wait {
            match long_polls.clone().try_acquire_owned() {
                Ok(permit) => Some(permit),
                Err(_) => {
                    frame["params"]["arguments"]["wait_secs"] = json!(0);
                    None
                }
            }
        } else {
            None
        };
        let tx = tx.clone();
        let workspace = workspace.clone();
        runtime.spawn(async move {
            let _permit = permit;
            let _wait_permit = wait_permit;
            if let Some(reply) = dispatch(frame, &workspace, task_hook).await {
                let _ = tx.send(reply).await;
            }
        });
    }
    let drained = runtime.block_on(async {
        tokio::time::timeout(std::time::Duration::from_secs(100), slots.acquire_many(16)).await
    });
    drop(tx);
    runtime.shutdown_timeout(std::time::Duration::from_secs(1));
    let _permit = drained.map_err(|_| anyhow!("MCP requests did not finish"))??;
    wait_writer(&done_rx, std::time::Duration::from_secs(2))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quota_tool_is_advertised_and_accepts_empty_arguments() {
        let workspace = Workspace::resolve(std::path::Path::new(".")).unwrap();
        assert!(instructions(&workspace, false).contains("agy_get_quota"));
        assert!(
            tools().as_array().unwrap().iter().any(
                |tool| tool["name"] == "agy_get_quota" && tool["inputSchema"] == empty_schema()
            )
        );
        assert!(tool_request("agy_get_quota", json!({})).is_ok());
        assert!(tool_request("agy_get_quota", json!({"extra":true})).is_err());
    }

    #[test]
    fn every_registered_tool_dispatches() {
        for tool in TOOLS {
            let schema = (tool.schema)();
            let mut args = serde_json::Map::new();
            for key in schema["required"].as_array().into_iter().flatten() {
                args.insert(key.as_str().unwrap().to_owned(), json!("example"));
            }
            let request = tool_request(tool.name, Value::Object(args)).unwrap();
            assert_eq!(serde_json::to_value(request).unwrap()["op"], tool.op);
        }
    }

    #[test]
    fn turn_timeout_schema_describes_configurable_limit() {
        for tool in TOOLS
            .iter()
            .filter(|t| t.op == "send" || t.op == "send_review")
        {
            let schema = (tool.schema)();
            let timeout = &schema["properties"]["timeout_secs"];
            assert_eq!(timeout["minimum"], 0);
            assert!(timeout.get("maximum").is_none());
            assert!(timeout["description"].as_str().unwrap().contains("ceiling"));
        }
    }

    #[test]
    fn review_tool_has_send_schema() {
        let list = tools();
        let items = list.as_array().unwrap();
        let send = items
            .iter()
            .find(|t| t["name"] == "agy_send_message")
            .unwrap();
        let review = items
            .iter()
            .find(|t| t["name"] == "agy_send_review")
            .unwrap();
        let mut expected = send["inputSchema"].clone();
        expected["properties"]["review_policy"] =
            review["inputSchema"]["properties"]["review_policy"].clone();
        assert_eq!(
            review["inputSchema"]["properties"]["review_policy"]["enum"],
            json!(["read_only"])
        );
        assert_eq!(expected, review["inputSchema"]);
        assert!(
            review["description"]
                .as_str()
                .unwrap()
                .contains("must not be retried automatically")
        );
        assert!(
            tool_request(
                "agy_send_review",
                json!({"session_id":"s","message":"review"})
            )
            .is_ok()
        );
    }

    #[test]
    fn writer_completion_reports_errors_and_times_out() {
        let (tx, rx) = std::sync::mpsc::channel();
        assert!(wait_writer(&rx, std::time::Duration::from_millis(5)).is_err());
        tx.send(Err(io::Error::new(io::ErrorKind::BrokenPipe, "closed")))
            .unwrap();
        assert!(wait_writer(&rx, std::time::Duration::from_secs(1)).is_err());
        let (tx, rx) = std::sync::mpsc::channel();
        tx.send(Ok(())).unwrap();
        assert!(wait_writer(&rx, std::time::Duration::from_secs(1)).is_ok());
    }

    #[test]
    fn advertised_tool_names_match_request_mapping() {
        let names: Vec<_> = tools()
            .as_array()
            .unwrap()
            .iter()
            .map(|tool| tool["name"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(
            names,
            [
                "agy_list_sessions",
                "agy_create_session",
                "agy_get_session",
                "agy_create_review_session",
                "agy_get_review_session",
                "agy_send_message",
                "agy_send_review",
                "agy_get_status",
                "agy_get_quota",
                "agy_cancel"
            ]
        );
        assert!(tool_request("send", json!({"session_id":"s", "message":"hello"})).is_err());
    }

    #[test]
    fn review_session_tools_map_to_review_ops_with_session_schemas() {
        let list = tools();
        let find = |name: &str| {
            list.as_array()
                .unwrap()
                .iter()
                .find(|tool| tool["name"] == name)
                .unwrap()
                .clone()
        };
        for (review, ordinary) in [
            ("agy_create_review_session", "agy_create_session"),
            ("agy_get_review_session", "agy_get_session"),
        ] {
            let (review, ordinary) = (find(review), find(ordinary));
            assert_eq!(review["inputSchema"], ordinary["inputSchema"]);
            let description = review["description"].as_str().unwrap();
            assert!(description.contains("review turns"));
            assert!(description.contains("read-only review profile"));
            assert!(description.contains("model_options"));
        }
        let request = tool_request("agy_create_review_session", json!({})).unwrap();
        assert_eq!(
            serde_json::to_value(request).unwrap(),
            json!({"op":"create_review"})
        );
        let request =
            tool_request("agy_get_review_session", json!({"session_id":"session-1"})).unwrap();
        assert_eq!(
            serde_json::to_value(request).unwrap(),
            json!({"op":"resume_review","session_id":"session-1"})
        );
        assert!(tool_request("agy_get_review_session", json!({})).is_err());
    }

    #[test]
    fn tool_arguments_map_to_hub_requests_and_reject_extra_fields() {
        let request = tool_request("agy_get_session", json!({"session_id":"session-1"})).unwrap();
        assert_eq!(
            serde_json::to_value(request).unwrap(),
            json!({"op":"get_session","session_id":"session-1"})
        );
        assert!(tool_request("agy_get_session", json!({})).is_err());
        assert!(
            tool_request(
                "agy_get_session",
                json!({"session_id":"session-1","extra":true})
            )
            .is_err()
        );
        let request = tool_request(
            "agy_send_message",
            json!({"session_id":"session-1","message":"Review the workspace"}),
        )
        .unwrap();
        assert_eq!(
            serde_json::to_value(request).unwrap(),
            json!({"op":"send","session_id":"session-1","message":"Review the workspace","model":null,"effort":null,"timeout_secs":null})
        );
        let request = tool_request(
            "agy_send_review",
            json!({"session_id":"session-1","message":"Review the workspace","model":"m","effort":"high"}),
        )
        .unwrap();
        assert_eq!(
            serde_json::to_value(request).unwrap(),
            json!({"op":"send_review","session_id":"session-1","message":"Review the workspace","model":"m","effort":"high","timeout_secs":null,"review_policy":"read_only"})
        );
        assert!(
            tool_request(
                "agy_send_review",
                json!({"session_id":"s","message":"m","review_policy":"read_only"})
            )
            .is_ok()
        );
        assert!(
            tool_request(
                "agy_send_review",
                json!({"session_id":"s","message":"m","review_policy":"full"})
            )
            .is_err()
        );
        assert!(
            tool_request(
                "agy_send_message",
                json!({"session_id":"s","message":"m","review_policy":"read_only"})
            )
            .is_err()
        );
        assert!(tool_request("agy_send_message", json!({"session_id":"session-1","message":"Review the workspace","cwd":"/elsewhere"})).is_err());
        assert!(
            tool_request("agy_get_status", json!({"task_id":"task-1","wait_secs":61})).is_err()
        );
        assert!(tool_request("agy_get_status", json!({"task_id":"task-1","wait_secs":1})).is_ok());
        let request =
            tool_request("agy_get_status", json!({"task_id":"task-1","cursor":3})).unwrap();
        assert_eq!(
            serde_json::to_value(request).unwrap(),
            json!({"op":"status","task_id":"task-1","cursor":3,"wait_secs":null})
        );
    }

    #[tokio::test]
    async fn model_selection_guidance_is_discoverable() {
        let workspace = Workspace::resolve(std::path::Path::new(".")).unwrap();
        let init = dispatch(json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}), &workspace, false).await.unwrap();
        let instructions = init["result"]["instructions"].as_str().unwrap();
        assert!(instructions.contains("Pass wait_secs to agy_get_status to wait for progress instead of polling, read result when the task finishes, repeat model on each turn that needs it, and tell Antigravity when a task must not change files, because the bridge may let it act without asking."));
        assert!(
            instructions.contains("agy_send_message")
                && instructions.contains("agy_send_review")
                && instructions.contains("model_options")
                && instructions.contains("effort_options")
                && instructions.contains("depend on the model")
                && instructions.contains("agy_create_review_session")
                && instructions.contains("agy_get_review_session")
                && instructions.contains("review_policy: \"read_only\"")
                && instructions.contains("review_policy_violation")
                && instructions.contains("review policy unavailable")
                && instructions.contains("review blocked by")
        );
        let list = dispatch(
            json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
            &workspace,
            false,
        )
        .await
        .unwrap();
        let tools = list["result"]["tools"].as_array().unwrap();
        let create = tools
            .iter()
            .find(|tool| tool["name"] == "agy_create_session")
            .unwrap();
        assert!(
            create["description"]
                .as_str()
                .unwrap()
                .contains("model_options")
                && create["description"]
                    .as_str()
                    .unwrap()
                    .contains("effort_options")
        );
        let get = tools
            .iter()
            .find(|tool| tool["name"] == "agy_get_session")
            .unwrap();
        assert_eq!(
            get["description"],
            "Open a saved session of this project and return its current model, effort, model_options, and effort_options"
        );
        assert_eq!(
            get["inputSchema"],
            json!({"type":"object","properties":{"session_id":{"type":"string"}},"required":["session_id"],"additionalProperties":false})
        );
        let send = tools
            .iter()
            .find(|tool| tool["name"] == "agy_send_message")
            .unwrap();
        let schema = &send["inputSchema"];
        assert!(
            !schema["required"]
                .as_array()
                .unwrap()
                .contains(&json!("model"))
        );
        assert!(
            !schema["required"]
                .as_array()
                .unwrap()
                .contains(&json!("effort"))
        );
        assert_eq!(schema["properties"]["effort"]["type"], "string");
        assert_eq!(
            schema["properties"]["effort"]["description"],
            "Reasoning effort for this turn. effort_options describes the current model; after a model switch the bridge negotiates against the new model. An advertised level stays exact; otherwise ranked levels low, medium, high, xhigh, max downgrade to the highest offered level no greater than requested, never upgrade. Omit it to keep the session's current level. Status reports the applied effort and requested_effort only on downgrade."
        );
        let guidance = schema["properties"]["model"]["description"]
            .as_str()
            .unwrap();
        for text in [instructions, guidance] {
            assert!(text.contains("agy_get_session"));
            assert!(text.contains("agy_create_session"));
            assert!(!text.contains("duolane agy resume"));
        }
        for phrase in [
            "model_options",
            "agy_create_session",
            "agy_get_session",
            "turn",
            "future turns",
            "Omit",
        ] {
            assert!(guidance.contains(phrase));
        }
    }

    #[tokio::test]
    async fn initialize_negotiates_and_unknown_methods_fail() {
        let workspace = Workspace::resolve(std::path::Path::new(".")).unwrap();
        let response = dispatch(json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"test","version":"1"}}}), &workspace, false).await.unwrap();
        assert_eq!(response["result"]["protocolVersion"], "2024-11-05");
        assert!(
            response["result"]["instructions"]
                .as_str()
                .unwrap()
                .contains(workspace.path.to_str().unwrap())
        );
        let response = dispatch(
            json!({"jsonrpc":"2.0","id":2,"method":"unknown"}),
            &workspace,
            false,
        )
        .await
        .unwrap();
        assert_eq!(response["error"]["code"], -32601);
        assert!(
            dispatch(
                json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
                &workspace,
                false
            )
            .await
            .is_none()
        );
    }

    async fn instructions_for(workspace: &Workspace, task_hook: bool) -> String {
        let response = dispatch(
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}),
            workspace,
            task_hook,
        )
        .await
        .unwrap();
        response["result"]["instructions"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    #[tokio::test]
    async fn initialize_instructions_quote_workspace_for_wait() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("owner's project");
        std::fs::create_dir(&project).unwrap();
        let workspace = Workspace::resolve(&project).unwrap();
        let instructions = instructions_for(&workspace, false).await;
        let escaped = workspace.path.to_str().unwrap().replace('\'', "'\\''");
        let expected = format!("duolane agy wait --workspace '{escaped}' TASK_ID");
        assert!(instructions.contains(&expected));
        assert!(instructions.contains("in the background"));
        assert!(instructions.contains("agy_send_message or agy_send_review"));
        assert!(!instructions.contains("whose hook tells the main conversation"));
    }

    #[tokio::test]
    async fn initialize_instructions_filter_and_quote_hostile_path() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("o'wn\ner\u{202e}x");
        std::fs::create_dir(&project).unwrap();
        let workspace = Workspace::resolve(&project).unwrap();
        let prefix = workspace
            .path
            .parent()
            .unwrap()
            .to_str()
            .unwrap()
            .replace('\'', "'\\''");
        let opening = format!(
            "project at {}/o'wnerx.",
            workspace.path.parent().unwrap().to_str().unwrap()
        );
        let wait = format!("--workspace '{prefix}/o'\\''wnerx' TASK_ID");
        for hook in [false, true] {
            let instructions = instructions_for(&workspace, hook).await;
            assert!(instructions.contains(&opening));
            assert!(instructions.contains(&wait));
            assert!(!instructions.contains('\u{202e}'));
            assert!(!instructions.contains("o'wn\n"));
        }
    }

    #[tokio::test]
    async fn task_hook_text_replaces_wait_sentence() {
        let workspace = Workspace::resolve(std::path::Path::new(".")).unwrap();
        let hooked = instructions_for(&workspace, true).await;
        assert!(hooked.ends_with("so a subagent, or a session that ends before the task, waits with agy_get_status and wait_secs instead."));
        assert!(hooked.contains("whose hook tells the main conversation when a task started with agy_send_message or agy_send_review ends"));
        assert!(hooked.contains("(disableAllHooks or allowManagedHooksOnly)"));
        assert!(
            !hooked.contains("If you have a shell, you can run `duolane agy wait --workspace PATH")
        );
        assert!(!hooked.contains("and read the printed JSON when it exits"));
        let plain = instructions_for(&workspace, false).await;
        assert!(plain.ends_with("and read the printed JSON when it exits."));
        assert!(!plain.contains("whose hook"));
    }

    #[test]
    fn only_one_enables_task_hook() {
        let lookup = |value: &'static str| {
            move |name: &str| {
                (name == "DUOLANE_AGY_TASK_HOOK").then(|| std::ffi::OsString::from(value))
            }
        };
        assert!(task_hook(lookup("1")));
        for value in ["true", "0", "", "11", " 1"] {
            assert!(!task_hook(lookup(value)), "{value:?}");
        }
        assert!(!task_hook(|_| None));
    }
}
