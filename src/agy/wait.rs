use std::io::{self, Write};
use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Result, anyhow, bail};
use serde_json::Value;

use super::{hub::Request, local, local::Workspace, printable::write_json};

const WAIT_PACE: Duration = Duration::from_millis(250);

pub(super) enum WaitOutcome {
    Finished { reply: Value, completed: bool },
    TimedOut,
}

fn wait_secs_for(remaining: Duration) -> u64 {
    let secs = remaining.as_secs();
    let rounded_up = if remaining.subsec_nanos() > 0 {
        secs.saturating_add(1)
    } else {
        secs
    };
    rounded_up.clamp(1, 60)
}

pub(super) async fn wait_until_finished<F, Fut>(
    task_id: String,
    timeout_secs: Option<u64>,
    mut send_request: F,
) -> Result<WaitOutcome>
where
    F: FnMut(Request) -> Fut,
    Fut: std::future::Future<Output = Result<Value>>,
{
    let deadline = timeout_secs.map(|secs| tokio::time::Instant::now() + Duration::from_secs(secs));
    let mut task_id = task_id;
    let mut pinned: Option<String> = None;
    let mut cursor: Option<u64> = None;
    let mut confirmed = false;
    loop {
        let wait_secs = if !confirmed {
            0
        } else if let Some(end) = deadline {
            let now = tokio::time::Instant::now();
            if now >= end {
                return Ok(WaitOutcome::TimedOut);
            }
            wait_secs_for(end.saturating_duration_since(now))
        } else {
            60
        };
        let sent_at = tokio::time::Instant::now();
        let fut = send_request(Request::Status {
            task_id: task_id.clone(),
            cursor,
            wait_secs: Some(wait_secs),
            include_events: None,
            include_prompt: None,
        });
        let value = match deadline {
            Some(end) => {
                if tokio::time::Instant::now() >= end {
                    return if confirmed {
                        Ok(WaitOutcome::TimedOut)
                    } else {
                        bail!("timed out before task status was confirmed")
                    };
                }
                match tokio::time::timeout_at(end, fut).await {
                    Ok(res) => res?,
                    Err(_) => {
                        return if confirmed {
                            Ok(WaitOutcome::TimedOut)
                        } else {
                            bail!("timed out before task status was confirmed")
                        };
                    }
                }
            }
            None => fut.await?,
        };
        let mut reply = match value {
            Value::Object(map) => map,
            _ => bail!("invalid status reply"),
        };
        let resolved = reply
            .get("task_id")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("invalid status reply"))?;
        let parsed =
            uuid::Uuid::parse_str(resolved).map_err(|_| anyhow!("invalid status reply"))?;
        if parsed.to_string() != resolved
            || !resolved.starts_with(&task_id)
            || pinned.as_deref().is_some_and(|id| id != resolved)
        {
            bail!("invalid status reply");
        }
        if pinned.is_none() {
            task_id = resolved.to_owned();
            pinned = Some(task_id.clone());
        }
        let next_cursor = reply
            .get("next_cursor")
            .and_then(Value::as_u64)
            .ok_or_else(|| anyhow!("invalid status reply"))?;
        let status = reply
            .get("status")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("invalid status reply"))?
            .to_owned();
        match status.as_str() {
            "running" => {
                confirmed = true;
                cursor = Some(next_cursor);
                let pace_until = sent_at + WAIT_PACE;
                let now = tokio::time::Instant::now();
                if let Some(end) = deadline {
                    if now >= end {
                        return Ok(WaitOutcome::TimedOut);
                    }
                    if pace_until > now {
                        let sleep_until = pace_until.min(end);
                        tokio::time::sleep_until(sleep_until).await;
                        if sleep_until == end {
                            return Ok(WaitOutcome::TimedOut);
                        }
                    }
                } else if pace_until > now {
                    tokio::time::sleep_until(pace_until).await;
                }
            }
            "completed" => {
                reply.remove("events");
                reply.remove("next_cursor");
                reply.remove("truncated");
                return Ok(WaitOutcome::Finished {
                    reply: Value::Object(reply),
                    completed: true,
                });
            }
            "cancelled" | "timed_out" | "failed" | "cancellation_unconfirmed" => {
                reply.remove("events");
                reply.remove("next_cursor");
                reply.remove("truncated");
                return Ok(WaitOutcome::Finished {
                    reply: Value::Object(reply),
                    completed: false,
                });
            }
            _ => bail!("invalid status reply"),
        }
    }
}

async fn execute_wait<F, Fut>(
    task_id: String,
    timeout_secs: Option<u64>,
    send_request: F,
    stdout: impl Write,
    mut stderr: impl Write,
) -> u8
where
    F: FnMut(Request) -> Fut,
    Fut: std::future::Future<Output = Result<Value>>,
{
    match wait_until_finished(task_id, timeout_secs, send_request).await {
        Ok(WaitOutcome::Finished { reply, completed }) => match write_json(stdout, &reply) {
            Ok(()) => {
                if completed {
                    0
                } else {
                    1
                }
            }
            Err(error) => {
                let _ = writeln!(stderr, "{error}");
                let _ = stderr.flush();
                2
            }
        },
        Ok(WaitOutcome::TimedOut) => {
            let _ = writeln!(stderr, "timed out waiting for task");
            let _ = stderr.flush();
            124
        }
        Err(error) => {
            let _ = writeln!(stderr, "{error}");
            let _ = stderr.flush();
            2
        }
    }
}

pub(super) fn run_wait(
    workspace: Option<PathBuf>,
    task_id: String,
    timeout_secs: Option<u64>,
) -> u8 {
    let path = match workspace.map_or_else(std::env::current_dir, Ok) {
        Ok(path) => path,
        Err(error) => {
            let _ = writeln!(io::stderr(), "{error}");
            return 2;
        }
    };
    let workspace = match Workspace::resolve(&path) {
        Ok(workspace) => workspace,
        Err(error) => {
            let _ = writeln!(io::stderr(), "{error}");
            return 2;
        }
    };
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            let _ = writeln!(io::stderr(), "{error}");
            return 2;
        }
    };
    runtime.block_on(execute_wait(
        task_id,
        timeout_secs,
        |request| local::request(&workspace, request),
        io::stdout(),
        io::stderr(),
    ))
}

#[cfg(test)]
#[path = "wait_tests.rs"]
mod tests;
