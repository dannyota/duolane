use std::io::{self, Write};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::net::UnixListener;
use tokio::time::Instant;

use super::super::wire;
use super::{Request, Workspace, execute_wait, local};

#[derive(Clone, Default)]
struct SharedBuffer(Arc<Mutex<Vec<u8>>>);

impl SharedBuffer {
    fn snapshot(&self) -> Vec<u8> {
        self.0.lock().unwrap().clone()
    }
}

impl Write for SharedBuffer {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

struct FailingWriter;

impl Write for FailingWriter {
    fn write(&mut self, _buf: &[u8]) -> io::Result<usize> {
        Err(io::Error::new(io::ErrorKind::BrokenPipe, "closed"))
    }

    fn flush(&mut self) -> io::Result<()> {
        Err(io::Error::new(io::ErrorKind::BrokenPipe, "closed"))
    }
}

#[tokio::test]
async fn wait_carries_cursor_filters_output_and_handles_terminal_exits() {
    let dir = tempfile::Builder::new().prefix("agy-").tempdir().unwrap();
    let workspace = Workspace::resolve(dir.path()).unwrap();
    let socket = dir.path().join("bridge.sock");
    let listener = UnixListener::bind(&socket).unwrap();

    let server = tokio::spawn(async move {
        let mut received = Vec::new();
        let replies = vec![
            json!({"result":{"task_id":"11111111-1111-4111-8111-111111111111","session_id":"s1","status":"running","events":[{"text":"a"}],"next_cursor":7,"truncated":false}}),
            json!({"result":{"task_id":"11111111-1111-4111-8111-111111111111","session_id":"s1","status":"running","events":[],"next_cursor":3,"truncated":false}}),
            json!({"result":{"task_id":"11111111-1111-4111-8111-111111111111","session_id":"s1","status":"completed","events":[{"text":"b"}],"next_cursor":9,"truncated":true,"model":"model-two","effort":"medium","requested_effort":"xhigh","stop_reason":"end_turn","result":"done\u{85}ok","result_truncated":false}}),
        ];
        for reply in replies {
            let (mut stream, _) = listener.accept().await.unwrap();
            let frame = wire::Reader::new(&mut stream)
                .next()
                .await
                .unwrap()
                .unwrap();
            received.push(frame["request"].clone());
            wire::write(&mut stream, &reply).await.unwrap();
        }
        (listener, received)
    });

    let stdout = SharedBuffer::default();
    let stderr = SharedBuffer::default();
    let code = execute_wait(
        "11111111-1111-4111-8111-111111111111".into(),
        None,
        |req| local::request_at(&socket, &workspace, req),
        stdout.clone(),
        stderr.clone(),
    )
    .await;
    assert_eq!(code, 0);
    let (listener, received) = server.await.unwrap();
    assert!(stderr.snapshot().is_empty());
    assert_eq!(received[0]["cursor"], Value::Null);
    assert_eq!(received[0]["wait_secs"], 0);
    assert_eq!(received[1]["cursor"], 7);
    assert_eq!(received[1]["wait_secs"], 60);
    assert_eq!(received[2]["cursor"], 3);
    assert_eq!(received[2]["wait_secs"], 60);
    let raw = String::from_utf8(stdout.snapshot()).unwrap();
    assert!(raw.chars().all(|c| c == '\n' || !c.is_control()));
    let parsed: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(parsed["status"], "completed");
    assert_eq!(parsed["model"], "model-two");
    assert_eq!(parsed["effort"], "medium");
    assert_eq!(parsed["requested_effort"], "xhigh");
    assert_eq!(parsed["stop_reason"], "end_turn");
    assert_eq!(parsed["result"], "done\u{85}ok");
    assert_eq!(parsed["result_truncated"], false);
    assert!(parsed.get("events").is_none());
    assert!(parsed.get("next_cursor").is_none());
    assert!(parsed.get("truncated").is_none());

    let statuses = [
        "cancelled",
        "timed_out",
        "failed",
        "cancellation_unconfirmed",
    ];
    let server = tokio::spawn(async move {
        for status in statuses {
            let (mut stream, _) = listener.accept().await.unwrap();
            let _ = wire::Reader::new(&mut stream).next().await.unwrap();
            wire::write(
                &mut stream,
                &json!({"result":{"task_id":"22222222-2222-4222-8222-222222222222","status":status,"events":[{"text":"x"}],"next_cursor":2,"truncated":true,"stop_reason":status,"result":"partial","result_truncated":true}}),
            )
            .await
            .unwrap();
        }
        let (mut stream, _) = listener.accept().await.unwrap();
        let _ = wire::Reader::new(&mut stream).next().await.unwrap();
        wire::write(
            &mut stream,
            &json!({"result":{"task_id":"33333333-3333-4333-8333-333333333333","status":"completed","events":[],"next_cursor":1,"truncated":false,"result":"ok","result_truncated":false}}),
        )
        .await
        .unwrap();
    });

    for status in statuses {
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let code = execute_wait(
            "22222222-2222-4222-8222-222222222222".into(),
            None,
            |req| local::request_at(&socket, &workspace, req),
            &mut stdout,
            &mut stderr,
        )
        .await;
        assert_eq!(code, 1);
        assert!(stderr.is_empty());
        let parsed: Value = serde_json::from_slice(&stdout).unwrap();
        assert_eq!(parsed["status"], status);
        assert_eq!(parsed["result"], "partial");
        assert_eq!(parsed["result_truncated"], true);
        assert!(parsed.get("events").is_none());
        assert!(parsed.get("next_cursor").is_none());
        assert!(parsed.get("truncated").is_none());
    }

    let mut stderr = Vec::new();
    let code = execute_wait(
        "33333333-3333-4333-8333-333333333333".into(),
        None,
        |req| local::request_at(&socket, &workspace, req),
        FailingWriter,
        &mut stderr,
    )
    .await;
    assert_eq!(code, 2);
    assert!(!stderr.is_empty());
    server.await.unwrap();
}

#[tokio::test]
async fn wait_rejects_invalid_replies_and_bridge_errors() {
    let dir = tempfile::Builder::new().prefix("agy-").tempdir().unwrap();
    let workspace = Workspace::resolve(dir.path()).unwrap();
    let socket = dir.path().join("bridge.sock");
    let listener = UnixListener::bind(&socket).unwrap();

    let cases = vec![
        (
            json!({"error":"agy request failed"}),
            Some("agy request failed\n"),
        ),
        (
            json!({"error":"task not found in this workspace"}),
            Some("task not found in this workspace\n"),
        ),
        (json!({"result":{"status":"running"}}), None),
        (
            json!({"result":{"status":"running","next_cursor":"3"}}),
            None,
        ),
        (
            json!({"result":{"status":"running","next_cursor":-1}}),
            None,
        ),
        (
            json!({"result":{"status":"running","next_cursor":1.5}}),
            None,
        ),
        (json!({"result":{"status":"unknown","next_cursor":1}}), None),
        (json!({"result":[]}), None),
    ];
    let replies: Vec<Value> = cases.iter().map(|(reply, _)| reply.clone()).collect();
    let server = tokio::spawn(async move {
        for reply in replies {
            let (mut stream, _) = listener.accept().await.unwrap();
            let _ = wire::Reader::new(&mut stream).next().await.unwrap();
            wire::write(&mut stream, &reply).await.unwrap();
        }
    });

    for (_, expected_stderr) in cases {
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let code = execute_wait(
            "11111111-1111-4111-8111-111111111111".into(),
            None,
            |req| local::request_at(&socket, &workspace, req),
            &mut stdout,
            &mut stderr,
        )
        .await;
        assert_eq!(code, 2);
        assert!(stdout.is_empty());
        if let Some(expected) = expected_stderr {
            assert_eq!(String::from_utf8(stderr).unwrap(), expected);
        } else {
            assert!(!stderr.is_empty());
        }
    }
    server.await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn wait_paces_immediate_running_replies_and_stays_silent_while_running() {
    let stdout = SharedBuffer::default();
    let stderr = SharedBuffer::default();
    let check_out = stdout.clone();
    let check_err = stderr.clone();
    let mut index = 0u64;
    let mut times = Vec::new();

    let code = execute_wait(
        "11111111-1111-4111-8111-111111111111".into(),
        None,
        |_req| {
            assert!(check_out.snapshot().is_empty());
            assert!(check_err.snapshot().is_empty());
            times.push(Instant::now());
            let current = index;
            index += 1;
            async move {
                if current < 3 {
                    Ok(json!({"task_id":"11111111-1111-4111-8111-111111111111","status":"running","next_cursor":current + 1}))
                } else {
                    Ok(json!({"task_id":"11111111-1111-4111-8111-111111111111","status":"completed","next_cursor":current + 1,"result":"ok","result_truncated":false}))
                }
            }
        },
        stdout.clone(),
        stderr.clone(),
    )
    .await;
    assert_eq!(code, 0);
    assert_eq!(times.len(), 4);
    assert!(stderr.snapshot().is_empty());
    for pair in times.windows(2) {
        assert!(pair[1].duration_since(pair[0]) >= Duration::from_millis(250));
    }
}

#[tokio::test(start_paused = true)]
async fn wait_timeout_before_and_after_confirmation() {
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut saw_initial = false;
    let code = execute_wait(
        "11111111-1111-4111-8111-111111111111".into(),
        Some(2),
        |req| {
            assert!(matches!(
                req,
                Request::Status {
                    wait_secs: Some(0),
                    ..
                }
            ));
            saw_initial = true;
            std::future::pending()
        },
        &mut stdout,
        &mut stderr,
    )
    .await;
    assert!(saw_initial);
    assert_eq!(code, 2);
    assert!(stdout.is_empty());
    assert!(!stderr.is_empty());

    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut step = 0usize;
    let code = execute_wait(
        "11111111-1111-4111-8111-111111111111".into(),
        Some(2),
        |req| {
            let current = step;
            step += 1;
            async move {
                match current {
                    0 => {
                        assert!(matches!(
                            req,
                            Request::Status {
                                wait_secs: Some(0),
                                ..
                            }
                        ));
                        Ok(json!({"task_id":"11111111-1111-4111-8111-111111111111","status":"running","next_cursor":4}))
                    }
                    1 => {
                        assert!(matches!(
                            req,
                            Request::Status {
                                cursor: Some(4),
                                wait_secs: Some(2),
                                ..
                            }
                        ));
                        std::future::pending().await
                    }
                    _ => panic!("unexpected request"),
                }
            }
        },
        &mut stdout,
        &mut stderr,
    )
    .await;
    assert_eq!(step, 2);
    assert_eq!(code, 124);
    assert!(stdout.is_empty());
    assert!(!stderr.is_empty());
}

#[tokio::test(start_paused = true)]
async fn wait_lowers_wait_secs_near_deadline() {
    let steps = [
        (0u64, "running", 1u64),
        (60, "running", 2),
        (3, "running", 3),
        (0, "completed", 3),
    ];
    let mut index = 0usize;
    let mut waits = Vec::new();
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let code = execute_wait(
        "11111111-1111-4111-8111-111111111111".into(),
        Some(65),
        |req| {
            let Request::Status {
                wait_secs: Some(wait_secs),
                ..
            } = req
            else {
                panic!("unexpected request");
            };
            waits.push(wait_secs);
            let (delay_secs, status, cursor) = steps[index];
            index += 1;
            async move {
                if delay_secs > 0 {
                    tokio::time::sleep(Duration::from_secs(delay_secs)).await;
                }
                Ok(json!({
                    "task_id": "11111111-1111-4111-8111-111111111111",
                    "status": status,
                    "next_cursor": cursor,
                    "result": "ok",
                    "result_truncated": false
                }))
            }
        },
        &mut stdout,
        &mut stderr,
    )
    .await;
    assert_eq!(code, 0);
    assert!(stderr.is_empty());
    assert_eq!(waits, vec![0, 60, 5, 2]);
}

#[tokio::test(start_paused = true)]
async fn wait_pins_resolved_prefix_and_rejects_changed_id() {
    let mut calls = 0;
    let id = "abcdef12-0000-4000-8000-000000000001";
    let result = super::wait_until_finished("abcdef12".into(), None, |request| {
        let Request::Status { task_id, .. } = request else {
            panic!("unexpected request")
        };
        calls += 1;
        if calls == 1 {
            assert_eq!(task_id, "abcdef12");
        } else {
            assert_eq!(task_id, id);
        }
        let reply = if calls == 1 {
            id
        } else {
            "abcdef12-0000-4000-8000-000000000002"
        };
        async move { Ok(json!({"task_id":reply,"status":"running","next_cursor":0})) }
    })
    .await;
    assert_eq!(result.err().unwrap().to_string(), "invalid status reply");
}
