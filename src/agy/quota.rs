use super::Bridge;
use super::live_usage::{LiveAgyFailure, QuotaSnapshot, run_usage};
use std::sync::{
    Arc, Condvar, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant, SystemTime};

struct Flight {
    result: Mutex<Option<Result<QuotaSnapshot, LiveAgyFailure>>>,
    ready: Condvar,
}

#[derive(Default)]
struct State {
    flight: Option<Arc<Flight>>,
    cache: Option<(QuotaSnapshot, Instant)>,
}

#[derive(Default)]
pub(crate) struct Coordinator {
    state: Arc<Mutex<State>>,
}

pub(crate) struct QuotaWaiter {
    flight: Arc<Flight>,
}

impl QuotaWaiter {
    pub(crate) fn wait(self, cancel: &AtomicBool) -> Result<QuotaSnapshot, LiveAgyFailure> {
        let mut result = self.flight.result.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if let Some(value) = &*result {
                return value.clone();
            }
            if cancel.load(Ordering::Acquire) {
                return Err(LiveAgyFailure::Failed);
            }
            result = self
                .flight
                .ready
                .wait_timeout(result, Duration::from_millis(50))
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
    }
}

impl Coordinator {
    pub(crate) fn wait_for_shutdown(&self) {
        let flight = self
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .flight
            .clone();
        if let Some(flight) = flight {
            let _ = QuotaWaiter { flight }.wait(&AtomicBool::new(false));
        }
    }

    pub(crate) fn start(
        &self,
        bridge: Bridge,
        cached: bool,
        limit: usize,
    ) -> Result<QuotaWaiter, LiveAgyFailure> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(flight) = &state.flight {
            return Ok(QuotaWaiter {
                flight: flight.clone(),
            });
        }
        if cached
            && let Some((value, expires)) = &state.cache
            && Instant::now() < *expires
        {
            return Ok(QuotaWaiter {
                flight: Arc::new(Flight {
                    result: Mutex::new(Some(Ok(value.clone()))),
                    ready: Condvar::new(),
                }),
            });
        }
        let permit = bridge
            .usage_permit_below(limit)
            .ok_or(LiveAgyFailure::ProcessLimitReached)?;
        let flight = Arc::new(Flight {
            result: Mutex::new(None),
            ready: Condvar::new(),
        });
        state.flight = Some(flight.clone());
        state.cache = None;
        let state = self.state.clone();
        let result_flight = flight.clone();
        std::thread::spawn(move || {
            let cancel = AtomicBool::new(false);
            let result = run_usage(
                bridge.program(),
                &cancel,
                &bridge.shutdown_flag(),
                &bridge.children(),
            );
            drop(permit);
            let mut state = state.lock().unwrap_or_else(|e| e.into_inner());
            if let Ok(snapshot) = &result {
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
                state.cache = Some((snapshot.clone(), Instant::now() + remaining));
            }
            *result_flight
                .result
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = Some(result);
            state.flight = None;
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
