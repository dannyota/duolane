use super::*;
use crate::agy::live_usage::{LiveAgyFailure, LiveAgyUsage, run_usage};
use crate::tui::agy_usage::AgyPaneView;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

const TIMED_REFRESH_SLOT_LIMIT: usize = 40;
const REFRESH_INTERVAL: Duration = Duration::from_secs(300);
const REFRESH_FLOOR: Duration = Duration::from_secs(30);
const FRESH_WINDOW: Duration = Duration::from_secs(900);

pub(super) enum AgyCardView {
    Fresh {
        usage: LiveAgyUsage,
        observed: SystemTime,
        refreshing: bool,
    },
    Refreshing,
    Stale {
        age: Duration,
    },
    Failed(&'static str),
    Unknown,
}

struct Worker {
    cancel: Arc<AtomicBool>,
    handle: std::thread::JoinHandle<Result<LiveAgyUsage, LiveAgyFailure>>,
}

pub(super) struct Usage {
    program: Option<PathBuf>,
    bridge: Option<crate::agy::Bridge>,
    worker: Option<Worker>,
    last: Option<Instant>,
    next: Option<Instant>,
    value: Option<Result<LiveAgyUsage, LiveAgyFailure>>,
    limit_reached: bool,
    state_dir: Option<PathBuf>,
    pub display: crate::tui::usage_limits::display::UsageDisplay,
    pub zone: jiff::tz::TimeZone,
}

impl Default for Usage {
    fn default() -> Self {
        Self {
            program: None,
            bridge: None,
            worker: None,
            last: None,
            next: None,
            value: None,
            limit_reached: false,
            state_dir: None,
            display: Default::default(),
            zone: jiff::tz::TimeZone::UTC,
        }
    }
}

fn is_stale(value: &LiveAgyUsage, now: SystemTime) -> (bool, Duration) {
    let age = now.duration_since(value.observed_at).unwrap_or_default();
    let reset = value.groups.iter().any(|group| {
        [group.five_hour, group.weekly]
            .into_iter()
            .flatten()
            .any(|window| {
                window
                    .reset_at
                    .is_some_and(|at| at != UNIX_EPOCH && at <= now)
            })
    });
    (age >= FRESH_WINDOW || reset, age)
}

impl Usage {
    pub fn set_bridge(&mut self, bridge: Option<crate::agy::Bridge>) {
        self.program = bridge.as_ref().map(|bridge| bridge.program().to_path_buf());
        self.bridge = bridge;
    }

    pub fn load_display(&mut self) {
        self.display = match &self.state_dir {
            Some(dir) => crate::tui::usage_limits::display::UsageDisplay::load_from(dir),
            None => crate::tui::usage_limits::display::UsageDisplay::load(),
        };
    }

    pub fn open_at(&mut self, now: Instant) {
        self.load_display();
        self.zone = jiff::tz::TimeZone::system();
        self.refresh_at(now);
    }

    #[cfg(test)]
    pub fn refresh(&mut self) {
        self.refresh_at(Instant::now());
    }

    pub fn refresh_at(&mut self, now: Instant) {
        self.poll();
        if self.next.is_none() {
            self.next = Some(now + REFRESH_INTERVAL);
        }
        if self.worker.is_some()
            || self
                .last
                .is_some_and(|last| now.saturating_duration_since(last) < REFRESH_FLOOR)
        {
            return;
        }
        let Some(program) = self.program.clone() else {
            return;
        };
        let Some(permit) = self
            .bridge
            .as_ref()
            .and_then(|bridge| bridge.usage_permit())
        else {
            self.next = Some(now + REFRESH_INTERVAL);
            self.limit_reached = true;
            self.value = None;
            return;
        };
        self.limit_reached = false;
        self.last = Some(now);
        self.next = Some(now + REFRESH_INTERVAL);
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        let worker = std::thread::spawn(move || {
            let _permit = permit;
            run_usage(&program, &flag)
        });
        self.worker = Some(Worker {
            cancel,
            handle: worker,
        });
    }

    pub fn poll(&mut self) {
        if self
            .worker
            .as_ref()
            .is_some_and(|worker| worker.handle.is_finished())
            && let Some(worker) = self.worker.take()
        {
            self.value = Some(worker.handle.join().unwrap_or(Err(LiveAgyFailure::Failed)));
        }
    }

    pub fn tick_at(&mut self, now: Instant, reserved_slots: usize) {
        self.poll();
        if self.next.is_some_and(|next| now >= next) {
            let reserved = self
                .bridge
                .as_ref()
                .map_or(reserved_slots, |bridge| bridge.processes_in_use());
            if reserved >= TIMED_REFRESH_SLOT_LIMIT {
                self.next = Some(now + REFRESH_INTERVAL);
                return;
            }
            self.refresh_at(now);
        }
    }

    pub fn shutdown(&mut self) {
        if let Some(worker) = self.worker.take() {
            if !worker.handle.is_finished() {
                worker.cancel.store(true, Ordering::Release);
            }
            let _ = worker.handle.join();
        }
        self.next = None;
    }

    pub fn card_view(&self, now: SystemTime) -> AgyCardView {
        if let Some(Ok(value)) = &self.value {
            let (stale, age) = is_stale(value, now);
            if !stale && !value.groups.is_empty() {
                return AgyCardView::Fresh {
                    usage: value.clone(),
                    observed: value.observed_at,
                    refreshing: self.worker.is_some(),
                };
            }
            if self.worker.is_some() {
                return AgyCardView::Refreshing;
            }
            if stale {
                return AgyCardView::Stale { age };
            }
        }
        if self.worker.is_some() {
            return AgyCardView::Refreshing;
        }
        if self.limit_reached {
            return AgyCardView::Failed("process limit reached");
        }
        match &self.value {
            Some(Err(error)) => AgyCardView::Failed(error.reason()),
            _ => AgyCardView::Unknown,
        }
    }

    pub fn view(&self, now: SystemTime) -> AgyPaneView {
        if self.worker.is_some() {
            return AgyPaneView::Refreshing;
        }
        if self.limit_reached {
            return AgyPaneView::Failed("process limit reached");
        }
        match &self.value {
            Some(Err(error)) => AgyPaneView::Failed(error.reason()),
            Some(Ok(value)) => {
                let (stale, age) = is_stale(value, now);
                if stale {
                    AgyPaneView::Stale(age)
                } else {
                    AgyPaneView::Fresh(value.clone(), value.observed_at)
                }
            }
            None => AgyPaneView::Unknown,
        }
    }

    #[cfg(test)]
    pub(in crate::tui::agy_bridge) fn set_state_dir(&mut self, dir: Option<PathBuf>) {
        self.state_dir = dir;
    }

    #[cfg(test)]
    pub(in crate::tui::agy_bridge) fn set_test_value(
        &mut self,
        value: Option<Result<LiveAgyUsage, LiveAgyFailure>>,
    ) {
        self.limit_reached = false;
        self.value = value;
    }

    #[cfg(test)]
    pub(in crate::tui::agy_bridge) fn is_refreshing(&self) -> bool {
        self.worker.is_some()
    }

    #[cfg(test)]
    pub(in crate::tui::agy_bridge) fn next_due(&self) -> Option<Instant> {
        self.next
    }
}

impl Drop for Usage {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refresh_respects_process_limit_and_releases_slot_after_reap() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("agy");
        let marker = dir.path().join("started");
        let marker_text = marker.to_string_lossy().replace('\'', "'\\''");
        std::fs::write(&program, format!("#!/bin/sh\nprintf x > '{marker_text}'\nprintf '%s' '{{\"status\":\"SUCCESS\",\"num_turns\":0,\"command\":{{\"data\":{{\"groups\":[{{\"name\":\"test\"}}]}}}}}}'\n")).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
        let bridge = crate::agy::Bridge::new(program, false, true);
        let mut permits: Vec<_> = (0..50).map(|_| bridge.usage_permit().unwrap()).collect();
        let mut usage = Usage::default();
        usage.set_bridge(Some(bridge.clone()));
        usage.refresh();
        assert!(usage.worker.is_none());
        assert!(!marker.exists());
        assert_eq!(bridge.screen(None).processes_in_use, 50);
        assert!(matches!(
            usage.view(SystemTime::now()),
            AgyPaneView::Failed("process limit reached")
        ));
        permits.pop();
        usage.refresh();
        let worker = usage.worker.take().unwrap();
        assert!(worker.handle.join().unwrap().is_ok());
        assert!(marker.exists());
        assert_eq!(bridge.screen(None).processes_in_use, 49);
        drop(permits);
        assert_eq!(bridge.screen(None).processes_in_use, 0);
    }

    #[test]
    fn cooldown_blocks_within_30s_and_timed_refresh_runs_after_5m() {
        let mut usage = Usage::default();
        usage.set_bridge(Some(crate::agy::Bridge::new(
            PathBuf::from("/bin/false"),
            false,
            true,
        )));
        let t0 = Instant::now();
        usage.last = Some(t0);
        usage.refresh_at(t0 + Duration::from_secs(10));
        assert!(usage.worker.is_none());
        assert_eq!(usage.next, Some(t0 + Duration::from_secs(310)));
        usage.tick_at(t0 + Duration::from_secs(310), 0);
        assert!(usage.worker.is_some());
        usage.shutdown();
    }
}
