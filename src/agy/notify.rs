use std::ffi::OsString;
use std::future::Future;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use serde_json::Value;
use tokio::io::{AsyncRead, AsyncReadExt};

use super::{
    hub::Request,
    local,
    local::Workspace,
    printable::{quoted_path, single_line},
    wait::{WaitOutcome, wait_until_finished},
};

const INPUT_LIMIT: u64 = 1024 * 1024;
const READ_BOUND: Duration = Duration::from_secs(10);
const SEND_TOOLS: [&str; 2] = [
    "mcp__plugin_duolane_agy__agy_send_message",
    "mcp__plugin_duolane_agy__agy_send_review",
];
const REVIEWER: &str = "duolane:agy-reviewer";

enum Hook {
    Silent,
    Unreadable,
    Task {
        task_id: String,
        agent_type: Option<String>,
    },
}

fn is_task_id(text: &str) -> bool {
    text.len() == 36
        && text.bytes().enumerate().all(|(index, byte)| {
            if matches!(index, 8 | 13 | 18 | 23) {
                byte == b'-'
            } else {
                byte.is_ascii_digit() || matches!(byte, b'a'..=b'f')
            }
        })
}

fn is_safe_token(text: &str) -> bool {
    (1..=64).contains(&text.len())
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.' | b':'))
}

fn task_id_of(response: Option<&Value>) -> Option<String> {
    let [block] = response?.as_array()?.as_slice() else {
        return None;
    };
    let block = block.as_object()?;
    if block.get("type")?.as_str()? != "text" {
        return None;
    }
    let Value::Object(body) = serde_json::from_str(block.get("text")?.as_str()?).ok()? else {
        return None;
    };
    let task_id = body.get("task_id")?.as_str()?;
    is_task_id(task_id).then(|| task_id.to_owned())
}

fn parse_hook(bytes: &[u8]) -> Hook {
    let Ok(text) = std::str::from_utf8(bytes) else {
        return Hook::Unreadable;
    };
    let Ok(Value::Object(input)) = serde_json::from_str(text) else {
        return Hook::Unreadable;
    };
    let tool_is_send = input
        .get("tool_name")
        .and_then(Value::as_str)
        .is_some_and(|name| SEND_TOOLS.contains(&name));
    if input.get("hook_event_name").and_then(Value::as_str) != Some("PostToolUse") || !tool_is_send
    {
        return Hook::Silent;
    }
    let agent_type = input.get("agent_type").and_then(Value::as_str);
    if agent_type == Some(REVIEWER) {
        return Hook::Silent;
    }
    match task_id_of(input.get("tool_response")) {
        Some(task_id) => Hook::Task {
            task_id,
            agent_type: agent_type
                .filter(|agent| is_safe_token(agent))
                .map(str::to_owned),
        },
        None => Hook::Unreadable,
    }
}

async fn read_input(input: &mut (impl AsyncRead + Unpin), bound: Duration) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    let read =
        tokio::time::timeout(bound, input.take(INPUT_LIMIT + 1).read_to_end(&mut bytes)).await;
    match read {
        Ok(Ok(_)) if bytes.len() as u64 <= INPUT_LIMIT => Some(bytes),
        _ => None,
    }
}

fn optional_text<'a>(
    reply: &'a serde_json::Map<String, Value>,
    key: &str,
) -> Option<Option<&'a str>> {
    match reply.get(key) {
        None | Some(Value::Null) => Some(None),
        Some(Value::String(text)) => Some(Some(text)),
        Some(_) => None,
    }
}

fn report(task_id: &str, reply: &Value, agent_type: Option<&str>) -> Option<String> {
    let reply = reply.as_object()?;
    let status = reply.get("status")?.as_str()?;
    let session_id = optional_text(reply, "session_id")?;
    let stop_reason = optional_text(reply, "stop_reason")?;
    let result = optional_text(reply, "result")?;
    let truncated = match reply.get("result_truncated") {
        None => false,
        Some(Value::Bool(flag)) => *flag,
        Some(_) => return None,
    };
    let labelled = |label: &str, value: Option<&str>| {
        value
            .filter(|value| is_safe_token(value))
            .map(|value| format!("{label} {value}"))
    };
    let result = match result {
        Some(text) if !text.is_empty() => format!("result {} bytes", text.len()),
        _ => "no result".to_owned(),
    };
    let parts: Vec<String> = [
        Some(format!("status {status}")),
        labelled("session_id", session_id),
        labelled("stop_reason", stop_reason),
        Some(result),
        Some(format!("result_truncated {truncated}")),
        labelled("agent_type", agent_type),
    ]
    .into_iter()
    .flatten()
    .collect();
    Some(format!(
        "Antigravity task {task_id} ended: {}. Read the result with agy_get_status and task_id {task_id}.",
        parts.join(", ")
    ))
}

fn wait_command(workspace: &io::Result<PathBuf>, task_id: &str) -> String {
    match workspace {
        Ok(path) => format!(
            "duolane agy wait --workspace {} {task_id}",
            quoted_path(path)
        ),
        Err(_) => format!("duolane agy wait {task_id}"),
    }
}

fn unreadable_line(workspace: &io::Result<PathBuf>) -> String {
    let command = wait_command(workspace, "TASK_ID");
    format!(
        "duolane agy notify could not read a task ID from this hook input; no further report will follow. To wait for the task the send started, run {command} in the background with the task ID from the send result, or read it with agy_get_status."
    )
}

async fn watch<C, S, Fut>(
    task_id: String,
    agent_type: Option<String>,
    workspace: io::Result<PathBuf>,
    timeout_secs: Option<u64>,
    connect: C,
) -> String
where
    C: FnOnce(&Path) -> Result<S>,
    S: FnMut(Request) -> Fut,
    Fut: Future<Output = Result<Value>>,
{
    let command = wait_command(&workspace, &task_id);
    let failed = |message: &str| {
        format!(
            "Antigravity task {task_id} could not be watched: {}; no further report will follow. To keep waiting, run {command} in the background, or read it with agy_get_status and task_id {task_id}.",
            single_line(message)
        )
    };
    let path = match &workspace {
        Ok(path) => path,
        Err(error) => return failed(&error.to_string()),
    };
    let send = match connect(path) {
        Ok(send) => send,
        Err(error) => return failed(&error.to_string()),
    };
    match wait_until_finished(task_id.clone(), timeout_secs, send).await {
        Ok(WaitOutcome::Finished { reply, .. }) => report(&task_id, &reply, agent_type.as_deref())
            .unwrap_or_else(|| failed("invalid status reply")),
        Ok(WaitOutcome::TimedOut) => format!(
            "Antigravity task {task_id} is still running after {} seconds; no further report will follow. To keep waiting, run {command} in the background, or read it with agy_get_status and task_id {task_id}.",
            timeout_secs.unwrap_or_default()
        ),
        Err(error) => failed(&error.to_string()),
    }
}

pub(super) async fn execute_notify<R, C, S, Fut>(
    mut input: R,
    read_bound: Duration,
    workspace: io::Result<PathBuf>,
    timeout_secs: Option<u64>,
    connect: C,
    mut stderr: impl Write,
) -> u8
where
    R: AsyncRead + Unpin,
    C: FnOnce(&Path) -> Result<S>,
    S: FnMut(Request) -> Fut,
    Fut: Future<Output = Result<Value>>,
{
    let hook = read_input(&mut input, read_bound)
        .await
        .map_or(Hook::Unreadable, |bytes| parse_hook(&bytes));
    let line = match hook {
        Hook::Silent => return 0,
        Hook::Unreadable => unreadable_line(&workspace),
        Hook::Task {
            task_id,
            agent_type,
        } => watch(task_id, agent_type, workspace, timeout_secs, connect).await,
    };
    let _ = writeln!(stderr, "{line}");
    let _ = stderr.flush();
    2
}

pub(super) fn select_workspace(
    workspace: Option<PathBuf>,
    environment: impl Fn(&str) -> Option<OsString>,
    current_dir: impl FnOnce() -> io::Result<PathBuf>,
) -> io::Result<PathBuf> {
    if let Some(path) = workspace {
        return Ok(path);
    }
    if let Some(path) = environment("CLAUDE_PROJECT_DIR").filter(|value| !value.is_empty()) {
        return Ok(path.into());
    }
    current_dir()
}

fn stdin_reader() -> Box<dyn AsyncRead + Unpin> {
    use std::os::fd::AsFd;
    match io::stdin().as_fd().try_clone_to_owned() {
        Ok(fd) => Box::new(tokio::fs::File::from_std(std::fs::File::from(fd))),
        Err(_) => Box::new(tokio::io::empty()),
    }
}

pub(super) fn run_notify(workspace: Option<PathBuf>, timeout_secs: Option<u64>) -> u8 {
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            let _ = writeln!(
                io::stderr(),
                "duolane agy notify could not start: {}",
                single_line(&error.to_string())
            );
            return 2;
        }
    };
    let workspace = select_workspace(
        workspace,
        |name| std::env::var_os(name),
        std::env::current_dir,
    );
    let code = runtime.block_on(execute_notify(
        stdin_reader(),
        READ_BOUND,
        workspace,
        timeout_secs,
        |path: &Path| {
            let workspace = Arc::new(Workspace::resolve(path)?);
            Ok(move |request: Request| {
                let workspace = workspace.clone();
                async move { local::request(&workspace, request).await }
            })
        },
        io::stderr(),
    ));
    runtime.shutdown_background();
    code
}

#[cfg(test)]
#[path = "notify_tests.rs"]
mod tests;
