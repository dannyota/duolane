use super::*;
use crate::agy::live_usage::{LiveAgyFailure, LiveAgyUsage};
use crate::agy::quota::Reuse;
use crate::tui::ASK_JOIN;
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
    bridge: Option<crate::agy::Bridge>,
    worker: Option<Worker>,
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
            bridge: None,
            worker: None,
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
        self.start_refresh(now, ASK_JOIN, None);
    }

    pub fn start_at(&mut self, now: Instant) {
        self.start_refresh(now, REFRESH_FLOOR, None);
    }

    fn start_refresh(&mut self, now: Instant, floor: Duration, timed_limit: Option<usize>) {
        self.poll();
        if self.next.is_none() {
            self.next = Some(now + REFRESH_INTERVAL);
        }
        if self.worker.is_some() {
            return;
        }
        let Some(bridge) = self.bridge.as_ref() else {
            return;
        };
        let waiter =
            match bridge.quota_start(now, Reuse::StartedWithin(floor), timed_limit.unwrap_or(50)) {
                Ok(waiter) => waiter,
                Err(_) => {
                    self.next = Some(now + REFRESH_INTERVAL);
                    if timed_limit.is_none() {
                        self.limit_reached = true;
                        self.value = None;
                    }
                    return;
                }
            };
        self.limit_reached = false;
        self.next = Some(waiter.asked() + REFRESH_INTERVAL);
        if let Some(outcome) = waiter.outcome() {
            self.value = Some(outcome.map(|snapshot| snapshot.display_usage()));
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        let worker =
            std::thread::spawn(move || waiter.wait(&flag).map(|snapshot| snapshot.display_usage()));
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

    pub fn tick_at(&mut self, now: Instant) {
        self.poll();
        if self.next.is_some_and(|next| now >= next) {
            self.start_refresh(now, REFRESH_FLOOR, Some(TIMED_REFRESH_SLOT_LIMIT));
        }
    }

    pub fn request_cancel(&self) {
        if let Some(worker) = &self.worker {
            worker.cancel.store(true, Ordering::Release);
        }
    }

    pub fn shutdown(&mut self) {
        if let Some(worker) = self.worker.take() {
            if !worker.handle.is_finished() {
                worker.cancel.store(true, Ordering::Release);
            }
            let _ = worker.handle.join();
        }
        if let Some(bridge) = &self.bridge {
            bridge.wait_for_quota_shutdown();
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

    #[cfg(test)]
    pub(in crate::tui::agy_bridge) fn install_test_worker(
        &mut self,
        cancel: Arc<AtomicBool>,
        handle: std::thread::JoinHandle<Result<LiveAgyUsage, LiveAgyFailure>>,
    ) {
        self.worker = Some(Worker { cancel, handle });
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
    fn a_missing_agy_is_named_on_the_card() {
        let dir = tempfile::tempdir().unwrap();
        let bridge = crate::agy::Bridge::new(dir.path().join("agy"), false, true);
        let mut usage = Usage::default();
        usage.set_bridge(Some(bridge));
        usage.refresh();
        let deadline = Instant::now() + crate::test_watchdog::TEST_WATCHDOG;
        while usage.is_refreshing() {
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
            usage.poll();
        }
        assert!(matches!(
            usage.card_view(SystemTime::now()),
            AgyCardView::Failed("agy executable not found in PATH")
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

    fn counting_usage(dir: &std::path::Path) -> Usage {
        use std::os::unix::fs::PermissionsExt;
        let program = dir.join("agy");
        let quoted = |name: &str| dir.join(name).to_string_lossy().replace('\'', "'\\''");
        std::fs::write(
            &program,
            format!(
                "#!/bin/sh\necho x >> '{calls}'\nwhile [ -e '{hold}' ]; do sleep 0.01; done\nn=$(wc -l < '{calls}' | tr -d ' ')\nprintf '{{\"status\":\"SUCCESS\",\"num_turns\":0,\"command\":{{\"data\":{{\"groups\":[{{\"name\":\"g%s\"}}]}}}}}}' \"$n\"\n",
                calls = quoted("calls"),
                hold = quoted("hold"),
            ),
        )
        .unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
        let mut usage = Usage::default();
        usage.set_bridge(Some(crate::agy::Bridge::new(program, false, true)));
        usage
    }

    fn finish(usage: &mut Usage) -> Option<String> {
        let deadline = Instant::now() + crate::test_watchdog::TEST_WATCHDOG;
        while usage.worker.is_some() {
            assert!(Instant::now() < deadline, "no quota result");
            std::thread::yield_now();
            usage.poll();
        }
        match &usage.value {
            Some(Ok(value)) => value.groups.first().map(|group| group.name.clone()),
            _ => None,
        }
    }

    #[test]
    fn a_request_after_five_seconds_shows_a_new_number() {
        let dir = tempfile::tempdir().unwrap();
        let mut usage = counting_usage(dir.path());
        let t0 = Instant::now();
        usage.start_at(t0);
        assert_eq!(finish(&mut usage).as_deref(), Some("g1"));
        usage.refresh_at(t0 + Duration::from_secs(6));
        assert_eq!(finish(&mut usage).as_deref(), Some("g2"));
    }

    #[test]
    fn a_request_joins_a_recent_or_running_attempt() {
        let dir = tempfile::tempdir().unwrap();
        let mut usage = counting_usage(dir.path());
        std::fs::write(dir.path().join("hold"), b"x").unwrap();
        let t0 = Instant::now();
        usage.refresh_at(t0);
        usage.refresh_at(t0 + Duration::from_secs(20));
        std::fs::remove_file(dir.path().join("hold")).unwrap();
        assert_eq!(finish(&mut usage).as_deref(), Some("g1"));
        usage.refresh_at(t0 + Duration::from_secs(4));
        assert!(usage.worker.is_none());
    }

    #[test]
    fn a_request_counts_from_the_start_of_an_attempt_another_reader_made() {
        let dir = tempfile::tempdir().unwrap();
        let mut usage = counting_usage(dir.path());
        let bridge = usage.bridge.clone().unwrap();
        let t0 = Instant::now();
        std::fs::write(dir.path().join("hold"), b"x").unwrap();
        drop(bridge.quota_start(t0, Reuse::Running, 50).unwrap());
        usage.refresh_at(t0 + Duration::from_secs(4));
        assert!(usage.worker.is_some());
        std::fs::remove_file(dir.path().join("hold")).unwrap();
        assert_eq!(finish(&mut usage).as_deref(), Some("g1"));
        assert_eq!(usage.next, Some(t0 + REFRESH_INTERVAL));

        usage.refresh_at(t0 + Duration::from_secs(6));
        assert_eq!(finish(&mut usage).as_deref(), Some("g2"));
    }

    #[test]
    fn the_screen_shows_a_recent_attempt_another_reader_finished() {
        let dir = tempfile::tempdir().unwrap();
        let mut usage = counting_usage(dir.path());
        let bridge = usage.bridge.clone().unwrap();
        let t0 = Instant::now();
        let waiter = bridge.quota_start(t0, Reuse::Snapshot, 50).unwrap();
        assert!(waiter.wait(&AtomicBool::new(false)).is_ok());

        usage.refresh_at(t0 + Duration::from_secs(4));
        assert_eq!(finish(&mut usage).as_deref(), Some("g1"));
        usage.start_at(t0 + Duration::from_secs(29));
        assert_eq!(finish(&mut usage).as_deref(), Some("g1"));
        usage.start_at(t0 + Duration::from_secs(30));
        assert_eq!(finish(&mut usage).as_deref(), Some("g2"));
    }

    #[test]
    fn automatic_refreshes_run_every_five_minutes_and_keep_the_thirty_second_limit() {
        let dir = tempfile::tempdir().unwrap();
        let mut usage = counting_usage(dir.path());
        let t0 = Instant::now();
        usage.start_at(t0);
        assert_eq!(finish(&mut usage).as_deref(), Some("g1"));
        usage.tick_at(t0 + Duration::from_secs(299));
        assert!(usage.worker.is_none());
        let t5 = t0 + Duration::from_secs(300);
        usage.tick_at(t5);
        assert_eq!(finish(&mut usage).as_deref(), Some("g2"));

        usage.next = Some(t5);
        usage.tick_at(t5 + Duration::from_secs(29));
        assert_eq!(finish(&mut usage).as_deref(), Some("g2"));
        usage.next = Some(t5);
        usage.tick_at(t5 + Duration::from_secs(30));
        assert_eq!(finish(&mut usage).as_deref(), Some("g3"));
    }

    #[test]
    fn a_failed_source_is_asked_again_by_a_request() {
        let mut usage = Usage::default();
        usage.set_bridge(Some(crate::agy::Bridge::new(
            PathBuf::from("/bin/false"),
            false,
            true,
        )));
        let t0 = Instant::now();
        usage.refresh_at(t0);
        assert_eq!(finish(&mut usage), None);
        usage.refresh_at(t0 + Duration::from_secs(6));
        assert!(usage.worker.is_some());
        usage.shutdown();
    }

    #[test]
    fn timed_refresh_uses_atomic_40_slot_cap_and_preserves_fresh_value_on_skip() {
        let now = SystemTime::now();
        let fresh = LiveAgyUsage {
            observed_at: now,
            groups: vec![crate::agy::live_usage::LiveAgyGroup {
                name: "Gemini".into(),
                five_hour: None,
                weekly: None,
            }],
        };
        let bridge = crate::agy::Bridge::new(PathBuf::from("/bin/false"), false, true);
        let mut permits: Vec<_> = (0..39).map(|_| bridge.usage_permit().unwrap()).collect();
        let capped = bridge.usage_permit_below(TIMED_REFRESH_SLOT_LIMIT).unwrap();
        assert_eq!(bridge.screen(None).processes_in_use, 40);
        assert!(
            bridge
                .usage_permit_below(TIMED_REFRESH_SLOT_LIMIT)
                .is_none()
        );
        let extra = bridge.usage_permit().unwrap();
        assert_eq!(bridge.screen(None).processes_in_use, 41);
        drop(extra);
        permits.push(capped);

        let mut usage = Usage::default();
        usage.set_bridge(Some(bridge.clone()));
        usage.set_test_value(Some(Ok(fresh.clone())));
        let t0 = Instant::now();
        usage.next = Some(t0);
        usage.tick_at(t0);
        assert!(usage.worker.is_none());
        assert!(matches!(usage.card_view(now), AgyCardView::Fresh { .. }));
        assert_eq!(usage.next, Some(t0 + REFRESH_INTERVAL));
        assert_eq!(bridge.screen(None).processes_in_use, 40);

        while permits.len() < 50 {
            permits.push(bridge.usage_permit().unwrap());
        }
        let t1 = t0 + REFRESH_INTERVAL;
        usage.tick_at(t1);
        assert!(usage.worker.is_none());
        assert!(matches!(usage.card_view(now), AgyCardView::Fresh { .. }));
        assert_eq!(usage.next, Some(t1 + REFRESH_INTERVAL));

        permits.truncate(39);
        let t2 = t1 + REFRESH_INTERVAL;
        usage.tick_at(t2);
        assert!(usage.worker.is_some());
        usage.shutdown();
        drop(permits);

        let stopping_bridge = crate::agy::Bridge::new(PathBuf::from("/bin/false"), false, true);
        let mut stopping_usage = Usage::default();
        stopping_usage.set_bridge(Some(stopping_bridge.clone()));
        stopping_usage.set_test_value(Some(Ok(fresh)));
        stopping_usage.next = Some(t2);
        stopping_bridge.begin_shutdown();
        stopping_usage.tick_at(t2);
        assert!(matches!(
            stopping_usage.card_view(now),
            AgyCardView::Fresh { .. }
        ));
        assert_eq!(stopping_usage.next, Some(t2 + REFRESH_INTERVAL));
    }
}
