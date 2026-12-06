use super::*;
use crate::agy::live_usage::{LiveAgyFailure, LiveAgyUsage, run_usage};
use crate::tui::agy_usage::AgyPaneView;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Instant, SystemTime};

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
            display: Default::default(),
            zone: jiff::tz::TimeZone::UTC,
        }
    }
}

impl Usage {
    pub fn set_bridge(&mut self, bridge: Option<crate::agy::Bridge>) {
        self.program = bridge.as_ref().map(|bridge| bridge.program().to_path_buf());
        self.bridge = bridge;
    }

    pub fn open(&mut self) {
        self.display = crate::tui::usage_limits::display::UsageDisplay::load();
        self.zone = jiff::tz::TimeZone::system();
        self.refresh();
    }

    pub fn refresh(&mut self) {
        self.poll();
        if self.next.is_none() {
            self.next = Some(Instant::now() + Duration::from_secs(300));
        }
        if self.worker.is_some()
            || self
                .last
                .is_some_and(|last| last.elapsed() < Duration::from_secs(30))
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
            self.next = Some(Instant::now() + Duration::from_secs(300));
            self.limit_reached = true;
            self.value = None;
            return;
        };
        self.limit_reached = false;
        self.last = Some(Instant::now());
        self.next = Some(Instant::now() + Duration::from_secs(300));
        self.value = None;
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

    pub fn tick(&mut self) {
        self.poll();
        if self.next.is_some_and(|next| Instant::now() >= next) {
            self.refresh();
        }
    }

    pub fn close(&mut self) {
        if let Some(worker) = self.worker.take() {
            if !worker.handle.is_finished() {
                worker.cancel.store(true, Ordering::Release);
                self.last = None;
            }
            let _ = worker.handle.join();
        }
        self.next = None;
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
                let age = now.duration_since(value.observed_at).unwrap_or_default();
                let reset = value.groups.iter().any(|group| {
                    [group.five_hour, group.weekly]
                        .into_iter()
                        .flatten()
                        .any(|window| window.reset_at.is_some_and(|at| at <= now))
                });
                if age >= Duration::from_secs(900) || reset {
                    AgyPaneView::Stale(age)
                } else {
                    AgyPaneView::Fresh(value.clone(), value.observed_at)
                }
            }
            None => AgyPaneView::Unknown,
        }
    }
}

impl Drop for Usage {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn completed_before_close_keeps_cooldown_and_discards_result() {
        let mut usage = Usage::default();
        usage.set_bridge(Some(crate::agy::Bridge::new(
            PathBuf::from("/bin/false"),
            false,
            true,
        )));
        usage.last = Some(Instant::now());
        let worker = std::thread::spawn(|| Err(LiveAgyFailure::Failed));
        while !worker.is_finished() {
            std::thread::yield_now();
        }
        usage.worker = Some(Worker {
            cancel: Arc::new(AtomicBool::new(false)),
            handle: worker,
        });
        usage.close();
        usage.refresh();
        assert!(usage.worker.is_none());
        assert!(matches!(
            usage.view(SystemTime::now()),
            AgyPaneView::Unknown
        ));
    }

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
    fn reopening_during_cooldown_keeps_periodic_refresh() {
        let mut usage = Usage::default();
        usage.set_bridge(Some(crate::agy::Bridge::new(
            PathBuf::from("/bin/false"),
            false,
            true,
        )));
        usage.last = Some(Instant::now());
        usage.close();
        usage.refresh();
        assert!(usage.worker.is_none());
        assert!(usage.next.is_some());
        usage.last = Some(Instant::now() - Duration::from_secs(301));
        usage.next = Some(Instant::now() - Duration::from_secs(1));
        usage.tick();
        assert!(usage.worker.is_some());
        usage.close();
    }
}
