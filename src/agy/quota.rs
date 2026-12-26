use super::Bridge;
use super::live_usage::{LiveAgyFailure, QuotaSnapshot, run_usage};
use std::sync::{
    Arc, Condvar, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant, SystemTime};

type Outcome = Result<QuotaSnapshot, LiveAgyFailure>;

#[derive(Clone, Copy)]
pub(crate) enum Reuse {
    Running,
    Snapshot,
    StartedWithin(Duration),
}

struct Finished {
    outcome: Outcome,
    snapshot_until: Instant,
}

struct Flight {
    asked: Instant,
    started: tokio::time::Instant,
    finished: Mutex<Option<Finished>>,
    ready: Condvar,
    async_ready: tokio::sync::watch::Sender<Option<Outcome>>,
}

impl Flight {
    fn answers(&self, reuse: Reuse, now: Instant) -> bool {
        let finished = self.finished.lock().unwrap_or_else(|e| e.into_inner());
        let Some(finished) = finished.as_ref() else {
            return true;
        };
        match reuse {
            Reuse::Running => false,
            Reuse::Snapshot => finished.outcome.is_ok() && now < finished.snapshot_until,
            Reuse::StartedWithin(floor) => now.saturating_duration_since(self.asked) < floor,
        }
    }
}

#[derive(Default)]
pub(crate) struct Coordinator {
    last: Mutex<Option<Arc<Flight>>>,
}

pub(crate) struct QuotaWaiter {
    flight: Arc<Flight>,
}

impl QuotaWaiter {
    pub(crate) fn asked(&self) -> Instant {
        self.flight.asked
    }

    pub(crate) fn outcome(&self) -> Option<Outcome> {
        let finished = self
            .flight
            .finished
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        finished.as_ref().map(|finished| finished.outcome.clone())
    }

    pub(crate) async fn wait_async(self) -> Outcome {
        let mut receiver = self.flight.async_ready.subscribe();
        loop {
            if let Some(result) = receiver.borrow_and_update().clone() {
                return result;
            }
            if receiver.changed().await.is_err() {
                return Err(LiveAgyFailure::Failed);
            }
        }
    }

    pub(crate) fn wait(self, cancel: &AtomicBool) -> Outcome {
        let mut finished = self
            .flight
            .finished
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        loop {
            if let Some(finished) = &*finished {
                return finished.outcome.clone();
            }
            if cancel.load(Ordering::Acquire) {
                return Err(LiveAgyFailure::Failed);
            }
            finished = self
                .flight
                .ready
                .wait_timeout(finished, Duration::from_millis(50))
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
    }
}

impl Coordinator {
    pub(crate) fn wait_for_shutdown(&self) {
        let flight = self.last.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if let Some(flight) = flight {
            let _ = QuotaWaiter { flight }.wait(&AtomicBool::new(false));
        }
    }

    pub(crate) fn start(
        &self,
        bridge: Bridge,
        now: Instant,
        reuse: Reuse,
        limit: usize,
    ) -> Result<QuotaWaiter, LiveAgyFailure> {
        let mut last = self.last.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(flight) = last.as_ref().filter(|flight| flight.answers(reuse, now)) {
            return Ok(QuotaWaiter {
                flight: flight.clone(),
            });
        }
        let permit = bridge
            .usage_permit_below(limit)
            .ok_or(LiveAgyFailure::ProcessLimitReached)?;
        let flight = Arc::new(Flight {
            asked: now,
            started: tokio::time::Instant::now(),
            finished: Mutex::new(None),
            ready: Condvar::new(),
            async_ready: tokio::sync::watch::channel(None).0,
        });
        *last = Some(flight.clone());
        let result_flight = flight.clone();
        std::thread::spawn(move || {
            let cancel = AtomicBool::new(false);
            let outcome = run_usage(
                bridge.program(),
                &cancel,
                &bridge.shutdown_flag(),
                &bridge.children(),
            );
            drop(permit);
            let mut snapshot_until = Instant::now();
            if let Ok(snapshot) = &outcome {
                let now = SystemTime::now();
                let age = now.duration_since(snapshot.observed_at).unwrap_or_default();
                let until_reset = snapshot
                    .groups
                    .iter()
                    .flat_map(|g| &g.buckets)
                    .filter_map(|b| b.reset_at)
                    .filter(|at| *at > snapshot.observed_at)
                    .map(|at| at.duration_since(now).unwrap_or_default())
                    .min()
                    .unwrap_or(Duration::from_secs(15));
                let remaining = Duration::from_secs(15).saturating_sub(age).min(until_reset);
                snapshot_until += remaining;
            }
            *result_flight
                .finished
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = Some(Finished {
                outcome: outcome.clone(),
                snapshot_until,
            });
            result_flight.async_ready.send_replace(Some(outcome));
            result_flight.ready.notify_all();
        });
        Ok(QuotaWaiter { flight })
    }
}

impl super::hub::Hub {
    pub(super) fn quota_models(&self) -> Vec<String> {
        let state = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
        state
            .tasks
            .values()
            .filter_map(|task| {
                task.state
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .model
                    .clone()
                    .filter(|model| super::task::valid_reported(model))
            })
            .chain(state.snapshots.iter().filter_map(|(_, session)| {
                session["model"]
                    .as_str()
                    .filter(|model| super::task::valid_reported(model))
                    .map(str::to_owned)
            }))
            .chain(state.snapshots.iter().flat_map(|(_, session)| {
                session["model_options"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|model| model.as_str())
                    .filter(|model| super::task::valid_reported(model))
                    .map(str::to_owned)
            }))
            .collect()
    }
}

pub(super) fn response(
    snapshot: &QuotaSnapshot,
    models: &[String],
) -> anyhow::Result<serde_json::Value> {
    use serde_json::json;
    use time::format_description::well_known::Rfc3339;
    let timestamp = |value: SystemTime| -> anyhow::Result<String> {
        time::OffsetDateTime::from(value)
            .to_offset(time::UtcOffset::UTC)
            .format(&Rfc3339)
            .map_err(|_| anyhow::anyhow!("invalid output"))
    };
    let groups = snapshot.groups.iter().map(|group| -> anyhow::Result<_> {
        let families: &[&str] = match group.name.as_str() {
            "Gemini Models" => &["gemini-"],
            "Claude and GPT models" => &["claude-", "gpt-"],
            _ => &[],
        };
        let matching: std::collections::BTreeSet<_> = models.iter().filter(|model| {
            families.iter().any(|prefix| model.get(..prefix.len()).is_some_and(|head| head.eq_ignore_ascii_case(prefix)))
        }).cloned().collect();
        let matching: Vec<_> = matching.into_iter().take(128).collect();
        let buckets: Vec<_> = group.buckets.iter().map(|bucket| -> anyhow::Result<_> {
            Ok(json!({"window":bucket.window, "remaining_fraction":bucket.remaining_fraction,
                "reset_time":bucket.reset_at.map(timestamp).transpose()?}))
        }).collect::<anyhow::Result<_>>()?;
        Ok(json!({"group":group.name, "models":matching, "model_families":families, "buckets":buckets}))
    }).collect::<anyhow::Result<Vec<_>>>()?;
    Ok(json!({"checked_at":timestamp(snapshot.observed_at)?, "groups":groups}))
}

#[cfg(test)]
#[path = "quota_tests.rs"]
mod tests;

pub(super) enum Confirmation {
    Matched(serde_json::Value),
    NoMatch,
    Unconfirmed,
}

pub(super) fn confirm(
    snapshot: &QuotaSnapshot,
    model: Option<&str>,
    candidate: &super::turn::quota_candidate::Candidate,
    receipt: time::OffsetDateTime,
) -> Confirmation {
    use super::turn::quota_candidate::Window;
    use time::format_description::well_known::Rfc3339;
    let group_name = if candidate.third_party {
        "Claude and GPT models"
    } else if let Some(model) = model {
        let model = model.to_ascii_lowercase();
        if model.starts_with("claude-") || model.starts_with("gpt-") {
            "Claude and GPT models"
        } else if model.starts_with("gemini-") {
            "Gemini Models"
        } else {
            return Confirmation::Unconfirmed;
        }
    } else {
        return Confirmation::Unconfirmed;
    };
    let Some(group) = snapshot
        .groups
        .iter()
        .find(|group| group.name == group_name)
    else {
        return Confirmation::Unconfirmed;
    };
    let window = match candidate.window {
        Some(Window::FiveHour) => Some("5h"),
        Some(Window::Weekly) => Some("weekly"),
        None => None,
    };
    let buckets: Vec<_> = group
        .buckets
        .iter()
        .filter(|bucket| window.is_none_or(|window| window == bucket.window))
        .collect();
    if buckets.is_empty() || buckets.iter().any(|bucket| bucket.reset_at.is_none()) {
        return Confirmation::Unconfirmed;
    }
    let Ok(delta) = time::Duration::try_from(candidate.countdown) else {
        return Confirmation::Unconfirmed;
    };
    let Some(target) = receipt.checked_add(delta) else {
        return Confirmation::Unconfirmed;
    };
    let mut best = None;
    let mut tie = false;
    for bucket in buckets {
        let Some(reset) = bucket.reset_at.map(time::OffsetDateTime::from) else {
            return Confirmation::Unconfirmed;
        };
        let distance = (reset - target).abs();
        if reset <= receipt || distance > time::Duration::seconds(120) {
            continue;
        }
        match best {
            None => {
                best = Some((distance, bucket, reset));
                tie = false;
            }
            Some((previous, _, _)) if distance < previous => {
                best = Some((distance, bucket, reset));
                tie = false;
            }
            Some((previous, _, _)) if distance == previous => tie = true,
            _ => {}
        }
    }
    let Some((_, bucket, reset)) = best.filter(|_| !tie) else {
        return Confirmation::NoMatch;
    };
    let Ok(reset_time) = reset.to_offset(time::UtcOffset::UTC).format(&Rfc3339) else {
        return Confirmation::Unconfirmed;
    };
    Confirmation::Matched(
        serde_json::json!({"group": group_name, "window": bucket.window, "reset_time": reset_time, "remaining_fraction": bucket.remaining_fraction}),
    )
}

#[cfg(test)]
mod confirmation_tests {
    use super::*;
    use crate::agy::live_usage::{QuotaBucket, QuotaGroup};
    use crate::agy::turn::quota_candidate::{Candidate, Window};
    use time::format_description::well_known::Rfc3339;

    #[test]
    fn confirms_observed_resets_and_rejects_unconfirmed_or_ambiguous_data() {
        let receipt = time::OffsetDateTime::parse("2026-12-17T15:19:38Z", &Rfc3339).unwrap();
        let candidate = Candidate {
            countdown: Duration::from_secs(9761),
            window: None,
            third_party: false,
        };
        let bucket = |seconds: i64, window: &str| QuotaBucket {
            window: window.into(),
            remaining_fraction: Some(0.0),
            reset_at: Some(SystemTime::from(receipt + time::Duration::seconds(seconds))),
        };
        let snapshot = |buckets| QuotaSnapshot {
            observed_at: SystemTime::from(receipt),
            groups: vec![QuotaGroup {
                name: "Gemini Models".into(),
                buckets,
            }],
        };
        let Confirmation::Matched(first) = confirm(
            &snapshot(vec![bucket(9761, "5h")]),
            Some("gemini-4-neon"),
            &candidate,
            receipt,
        ) else {
            panic!("first notice did not match");
        };
        assert_eq!(first["reset_time"], "2026-12-17T18:02:19Z");
        assert_eq!(first["window"], "5h");
        assert!(matches!(
            confirm(
                &snapshot(vec![bucket(9881, "5h")]),
                Some("gemini-4-neon"),
                &candidate,
                receipt
            ),
            Confirmation::Matched(_)
        ));
        assert!(matches!(
            confirm(
                &snapshot(vec![bucket(9882, "5h")]),
                Some("gemini-4-neon"),
                &candidate,
                receipt
            ),
            Confirmation::NoMatch
        ));
        assert!(matches!(
            confirm(
                &snapshot(vec![bucket(9760, "5h"), bucket(9762, "weekly")]),
                Some("gemini-4-neon"),
                &candidate,
                receipt
            ),
            Confirmation::NoMatch
        ));
        assert!(matches!(
            confirm(
                &snapshot(vec![bucket(518400, "weekly")]),
                Some("gemini-4-neon"),
                &candidate,
                receipt
            ),
            Confirmation::NoMatch
        ));
        assert!(matches!(
            confirm(
                &snapshot(vec![QuotaBucket {
                    reset_at: None,
                    ..bucket(9761, "5h")
                }]),
                Some("gemini-4-neon"),
                &candidate,
                receipt
            ),
            Confirmation::Unconfirmed
        ));
        assert!(matches!(
            confirm(
                &snapshot(vec![bucket(9761, "5h")]),
                Some("unknown"),
                &candidate,
                receipt
            ),
            Confirmation::Unconfirmed
        ));
        let unrelated =
            super::super::turn::quota_candidate::parse("⚠ quota reached. Resets in 45m.").unwrap();
        assert!(matches!(
            confirm(
                &snapshot(vec![bucket(9761, "5h")]),
                Some("gemini-4-neon"),
                &unrelated,
                receipt
            ),
            Confirmation::NoMatch
        ));
        assert!(matches!(
            confirm(
                &snapshot(vec![]),
                Some("gemini-4-neon"),
                &candidate,
                receipt
            ),
            Confirmation::Unconfirmed
        ));
        let second = Candidate {
            countdown: Duration::from_secs(8274),
            window: Some(Window::FiveHour),
            third_party: true,
        };
        let second_receipt = time::OffsetDateTime::parse("2026-12-17T15:20:39Z", &Rfc3339).unwrap();
        let other = QuotaSnapshot {
            observed_at: SystemTime::from(second_receipt),
            groups: vec![QuotaGroup {
                name: "Claude and GPT models".into(),
                buckets: vec![QuotaBucket {
                    window: "5h".into(),
                    remaining_fraction: Some(0.0),
                    reset_at: Some(SystemTime::from(
                        second_receipt + time::Duration::seconds(8274),
                    )),
                }],
            }],
        };
        let Confirmation::Matched(second_match) =
            confirm(&other, Some("CLAUDE-opus"), &second, second_receipt)
        else {
            panic!("second notice did not match");
        };
        assert!(matches!(
            confirm(
                &other,
                Some("gemini-pro-orchestrator"),
                &second,
                second_receipt
            ),
            Confirmation::Matched(_)
        ));
        assert!(matches!(
            confirm(&other, None, &second, second_receipt),
            Confirmation::Matched(_)
        ));
        assert_eq!(second_match["reset_time"], "2026-12-17T17:38:33Z");
        assert_eq!(second_match["window"], "5h");
    }
}

impl super::hub::Hub {
    pub(super) async fn confirm_quota(
        &self,
        bridge: Option<Bridge>,
        task: &std::sync::Arc<super::task::Task>,
        model: Option<String>,
        candidate: super::turn::quota_candidate::Candidate,
        receipt: (time::OffsetDateTime, tokio::time::Instant),
        deadline: Option<tokio::time::Instant>,
    ) -> (&'static str, Option<String>, Option<serde_json::Value>) {
        let stopped = |task: &super::task::Task| {
            let cancelled = [
                *task.cancel.borrow(),
                bridge.as_ref().and_then(Bridge::shutdown_at),
            ]
            .into_iter()
            .flatten()
            .min();
            if cancelled.is_some_and(|at| deadline.is_none_or(|end| at <= end)) {
                Some("cancelled")
            } else if deadline.is_some_and(|end| tokio::time::Instant::now() >= end) {
                Some("timed_out")
            } else if cancelled.is_some() {
                Some("cancelled")
            } else {
                None
            }
        };
        if let Some(status) = stopped(task) {
            return (status, None, None);
        }
        let Some(bridge) = bridge.as_ref() else {
            return ("failed", Some("quota_unconfirmed".into()), None);
        };
        let mut receiver = task.cancel_receiver();
        let result = tokio::select! {
            biased;
            _ = receiver.wait_for(Option::is_some) => None,
            _ = async { match deadline { Some(end) => tokio::time::sleep_until(end).await, None => std::future::pending().await } } => None,
            result = async {
                loop {
                    let waiter = bridge.quota_start(
                        Instant::now(),
                        Reuse::Running,
                        super::children::PROCESS_LIMIT,
                    )?;
                    let stale = waiter.flight.started <= receipt.1;
                    let result = waiter.wait_async().await;
                    if !stale { break result; }
                }
            } => Some(result),
        };
        if let Some(status) = stopped(task) {
            return (status, None, None);
        }
        match result.and_then(Result::ok) {
            Some(snapshot) => match confirm(&snapshot, model.as_deref(), &candidate, receipt.0) {
                Confirmation::Matched(quota) => {
                    ("failed", Some("quota_exhausted".into()), Some(quota))
                }
                Confirmation::NoMatch => ("completed", Some("end_turn".into()), None),
                Confirmation::Unconfirmed => ("failed", Some("quota_unconfirmed".into()), None),
            },
            None => ("failed", Some("quota_unconfirmed".into()), None),
        }
    }
}

#[cfg(test)]
mod integration_tests {
    use super::*;
    use crate::agy::hub::Request;
    use crate::agy::local::Workspace;
    use std::os::unix::fs::PermissionsExt;
    use tokio::io::AsyncWriteExt;
    use tokio::net::UnixListener;

    #[tokio::test]
    async fn reader_failure_returns_quota_unconfirmed() {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("missing-fake-agy");
        let workspace = Workspace::resolve(dir.path()).unwrap();
        let hub = super::super::hub::Hub::new(program.clone(), workspace, false).unwrap();
        let bridge = Bridge::new(program, false, false);
        let task = Arc::new(hub.new_task("s".into()));
        let candidate = super::super::turn::quota_candidate::Candidate {
            countdown: Duration::from_secs(45),
            window: None,
            third_party: false,
        };
        let outcome = hub
            .confirm_quota(
                Some(bridge.clone()),
                &task,
                Some("gemini-4-neon".into()),
                candidate,
                (time::OffsetDateTime::now_utc(), tokio::time::Instant::now()),
                None,
            )
            .await;
        assert_eq!(outcome.0, "failed");
        assert_eq!(outcome.1.as_deref(), Some("quota_unconfirmed"));
        assert!(outcome.2.is_none());
        bridge.begin_shutdown();
        bridge.closed().await;
    }

    #[tokio::test]
    async fn confirmation_releases_acp_slot_keeps_session_busy_and_honors_cancel() {
        for cancel in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let socket = dir.path().join("usage.sock");
            let listener = UnixListener::bind(&socket).unwrap();
            let program = dir.path().join("fake-agy");
            std::fs::write(&program, r##"#!/usr/bin/python3
import datetime, json, os, socket, sys
if len(sys.argv) > 1 and sys.argv[1] == 'usage':
    peer = socket.socket(socket.AF_UNIX)
    peer.connect(os.path.join(os.path.dirname(__file__), 'usage.sock'))
    peer.recv(1)
    reset = (datetime.datetime.now(datetime.timezone.utc) + datetime.timedelta(hours=2)).isoformat()
    print(json.dumps({'status':'SUCCESS','num_turns':0,'command':{'data':{'groups':[{'name':'Gemini Models','buckets':[{'window':'5h','reset_time':reset,'remaining_fraction':0.1}]}]}}}))
    sys.exit(0)
for line in sys.stdin:
    req = json.loads(line)
    method = req.get('method')
    if method == 'initialize': result = {'protocolVersion':1,'agentCapabilities':{'sessionCapabilities':{'list':{},'resume':{},'close':{}}}}
    elif method == 'session/list': result = {'sessions':[{'sessionId':'s','cwd':os.getcwd()}]}
    elif method == 'session/resume': result = {'models':{'currentModelId':'gemini-4-neon'}}
    elif method == 'session/prompt':
        for update in [{'sessionUpdate':'agent_message_chunk','content':{'type':'text','text':'Earlier work\n'}}, {'sessionUpdate':'tool_call','toolCallId':'c'}, {'sessionUpdate':'agent_message_chunk','content':{'type':'text','text':'⚠ Individual quota reached. Resets in 2h.'}}]:
            print(json.dumps({'jsonrpc':'2.0','method':'session/update','params':{'sessionId':'s','update':update}}), flush=True)
        result = {'stopReason':'end_turn'}
    elif method == 'session/close': result = {}
    else: continue
    print(json.dumps({'jsonrpc':'2.0','id':req['id'],'result':result}), flush=True)
"##).unwrap();
            std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
            let workspace = Workspace::resolve(dir.path()).unwrap();
            let bridge = Bridge::new(program, false, false);
            let send = || Request::Send {
                session_id: "s".into(),
                message: "hello".into(),
                model: None,
                effort: None,
                timeout_secs: None,
            };
            let started = bridge
                .request(&workspace.path, workspace.dev, workspace.ino, send())
                .await
                .unwrap();
            let id = started["task_id"].as_str().unwrap().to_owned();
            let (mut peer, _) =
                tokio::time::timeout(crate::test_watchdog::TEST_WATCHDOG, listener.accept())
                    .await
                    .unwrap()
                    .unwrap();
            assert_eq!(bridge.screen(None).processes_in_use, 1);
            assert!(
                bridge
                    .request(&workspace.path, workspace.dev, workspace.ino, send())
                    .await
                    .unwrap_err()
                    .to_string()
                    .contains("session busy")
            );
            if cancel {
                bridge
                    .request(
                        &workspace.path,
                        workspace.dev,
                        workspace.ino,
                        Request::Cancel {
                            task_id: id.clone(),
                        },
                    )
                    .await
                    .unwrap();
            } else {
                peer.write_all(b"x").await.unwrap();
            }
            let status = tokio::time::timeout(crate::test_watchdog::TEST_WATCHDOG, async {
                loop {
                    let value = bridge
                        .request(
                            &workspace.path,
                            workspace.dev,
                            workspace.ino,
                            Request::Status {
                                task_id: id.clone(),
                                cursor: None,
                                wait_secs: None,
                                include_events: None,
                                include_prompt: None,
                            },
                        )
                        .await
                        .unwrap();
                    if value["status"] != "running" {
                        break value;
                    }
                    tokio::task::yield_now().await;
                }
            })
            .await
            .unwrap();
            if cancel {
                assert_eq!(status["status"], "cancelled");
                assert!(status.get("quota").is_none());
                peer.write_all(b"x").await.unwrap();
            } else {
                assert_eq!(status["status"], "failed");
                assert_eq!(status["stop_reason"], "quota_exhausted");
                assert_eq!(status["quota"]["group"], "Gemini Models");
                assert_eq!(status["quota"]["window"], "5h");
                assert_eq!(
                    status["result"],
                    "Earlier work\n⚠ Individual quota reached. Resets in 2h."
                );
                assert_eq!(status["result_truncated"], false);
            }
            bridge.begin_shutdown();
            tokio::time::timeout(crate::test_watchdog::TEST_WATCHDOG, bridge.closed())
                .await
                .unwrap();
        }
    }
}

#[cfg(test)]
mod shutdown_race_tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use tokio::net::UnixListener;

    #[tokio::test]
    async fn shutdown_takes_priority_when_reader_fails_before_task_cancel() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("usage.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let program = dir.path().join("fake-agy");
        std::fs::write(
            &program,
            r##"#!/usr/bin/python3
import os, socket
peer = socket.socket(socket.AF_UNIX)
peer.connect(os.path.join(os.path.dirname(__file__), 'usage.sock'))
peer.recv(1)
"##,
        )
        .unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
        let workspace = super::super::local::Workspace::resolve(dir.path()).unwrap();
        let bridge = Bridge::new(program.clone(), false, false);
        let hub = super::super::hub::Hub::new(program, workspace, false).unwrap();
        let task = Arc::new(hub.new_task("s".into()));
        let candidate = super::super::turn::quota_candidate::Candidate {
            countdown: Duration::from_secs(45),
            window: None,
            third_party: false,
        };
        let task_hub = hub.clone();
        let task_bridge = bridge.clone();
        let task_task = task.clone();
        let task_candidate = candidate.clone();
        let confirmation = tokio::spawn(async move {
            task_hub
                .confirm_quota(
                    Some(task_bridge),
                    &task_task,
                    Some("gemini-test".into()),
                    task_candidate,
                    (time::OffsetDateTime::now_utc(), tokio::time::Instant::now()),
                    None,
                )
                .await
        });
        let (_peer, _) =
            tokio::time::timeout(crate::test_watchdog::TEST_WATCHDOG, listener.accept())
                .await
                .unwrap()
                .unwrap();
        let earlier_deadline = tokio::time::Instant::now() - Duration::from_secs(1);
        bridge.begin_shutdown();
        let outcome = tokio::time::timeout(crate::test_watchdog::TEST_WATCHDOG, confirmation)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(outcome.0, "cancelled");
        let timed_out = hub
            .confirm_quota(
                Some(bridge.clone()),
                &task,
                Some("gemini-test".into()),
                candidate,
                (time::OffsetDateTime::now_utc(), tokio::time::Instant::now()),
                Some(earlier_deadline),
            )
            .await;
        assert_eq!(timed_out.0, "timed_out");
        bridge.closed().await;
    }
}
