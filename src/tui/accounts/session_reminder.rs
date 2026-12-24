use super::Accounts;
#[cfg(all(test, unix))]
use crossterm::event::KeyCode;
#[cfg(unix)]
use ratatui::layout::Position;
#[cfg(all(test, unix))]
use ratatui::layout::Rect;
#[cfg(unix)]
use std::path::PathBuf;
#[cfg(all(test, unix))]
use std::sync::atomic::AtomicUsize;
#[cfg(unix)]
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(unix)]
use std::sync::{Arc, mpsc};
#[cfg(unix)]
use std::time::{Duration, SystemTime};

#[cfg(unix)]
#[path = "session_reminder_view.rs"]
mod view;
#[cfg(unix)]
use view::ActiveReminder;
#[cfg(all(test, unix))]
use view::build_rows;

#[cfg(unix)]
const PROBE_INTERVAL: Duration = Duration::from_secs(2);

#[cfg(all(test, unix))]
pub(super) type TestProbe =
    Arc<dyn Fn(&str, &AtomicBool) -> anyhow::Result<Option<Vec<String>>> + Send + Sync>;

#[cfg(unix)]
struct ProbeMessage {
    generation: u64,
    profile: String,
    outcome: Result<Option<Vec<String>>, ()>,
}

#[cfg(unix)]
struct ProbeWorker {
    cancel: Arc<AtomicBool>,
    rx: mpsc::Receiver<ProbeMessage>,
    thread: Option<std::thread::JoinHandle<()>>,
}

#[cfg(unix)]
impl ProbeWorker {
    fn stop(&mut self) {
        self.cancel.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }

    fn try_finish(&mut self) -> Option<Option<ProbeMessage>> {
        match self.rx.try_recv() {
            Ok(msg) => {
                if let Some(thread) = self.thread.take() {
                    let _ = thread.join();
                }
                Some(Some(msg))
            }
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => {
                if let Some(thread) = self.thread.take() {
                    let _ = thread.join();
                }
                Some(None)
            }
        }
    }
}

#[cfg(unix)]
impl Drop for ProbeWorker {
    fn drop(&mut self) {
        self.stop();
    }
}

pub(super) struct SessionReminder {
    #[cfg(unix)]
    enabled: bool,
    #[cfg(unix)]
    generation: u64,
    #[cfg(unix)]
    active: Option<ActiveReminder>,
    #[cfg(unix)]
    worker: Option<ProbeWorker>,
    #[cfg(unix)]
    queued_profile: Option<(String, bool)>,
    #[cfg(unix)]
    pending_reprobe: bool,
    #[cfg(unix)]
    clear_plain_on_activate: bool,
    #[cfg(unix)]
    last_probe_at: Option<SystemTime>,
    #[cfg(all(test, unix))]
    pub(super) test_probe: Option<TestProbe>,
    #[cfg(all(test, unix))]
    probe_starts: Arc<AtomicUsize>,
}

impl SessionReminder {
    pub(super) fn new(local: bool) -> Self {
        #[cfg(unix)]
        {
            Self {
                enabled: local && crate::config::monitor_session_switch_reminder(),
                generation: 0,
                active: None,
                worker: None,
                queued_profile: None,
                pending_reprobe: false,
                clear_plain_on_activate: false,
                last_probe_at: None,
                #[cfg(test)]
                test_probe: None,
                #[cfg(test)]
                probe_starts: Arc::new(AtomicUsize::new(0)),
            }
        }
        #[cfg(not(unix))]
        {
            let _ = local;
            Self {}
        }
    }
}

impl Accounts {
    pub(in crate::tui) fn has_session_reminder(&self) -> bool {
        #[cfg(unix)]
        {
            self.local
                && self.session_reminder.enabled
                && !self.overridden
                && self.session_reminder.active.is_some()
        }
        #[cfg(not(unix))]
        {
            false
        }
    }

    pub(in crate::tui) fn reminder_open(&self) -> bool {
        #[cfg(unix)]
        {
            self.has_session_reminder()
                && self
                    .session_reminder
                    .active
                    .as_ref()
                    .is_some_and(|active| active.overlay_open)
        }
        #[cfg(not(unix))]
        {
            false
        }
    }

    #[cfg(unix)]
    fn reminder_state_dir(&self) -> Option<PathBuf> {
        #[cfg(test)]
        {
            if let Some(dir) = &self.session_switch.state_dir {
                return Some(dir.clone());
            }
            if matches!(self.test_roster, super::quick::TestRoster::InMemory) {
                return None;
            }
            std::env::var_os("DUOLANE_STATE_DIR").map(|_| crate::paths::state_dir())
        }
        #[cfg(not(test))]
        {
            Some(self.state_dir())
        }
    }

    #[cfg(unix)]
    fn spawn_probe_worker(&mut self, profile: String, now: SystemTime) {
        #[cfg(test)]
        let test_probe = self.session_reminder.test_probe.clone();
        let state_dir = self.reminder_state_dir();
        #[cfg(test)]
        if test_probe.is_none() && state_dir.is_none() {
            return;
        }
        #[cfg(not(test))]
        let Some(state_dir) = state_dir else {
            return;
        };
        #[cfg(test)]
        self.session_reminder
            .probe_starts
            .fetch_add(1, Ordering::SeqCst);
        self.session_reminder.last_probe_at = Some(now);
        let generation = self.session_reminder.generation;
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = cancel.clone();
        let (tx, rx) = mpsc::channel();
        let worker_profile = profile.clone();
        let spawned = std::thread::Builder::new()
            .name("session-reminder".into())
            .spawn(move || {
                let outcome = {
                    #[cfg(test)]
                    if let Some(probe) = test_probe {
                        probe(&worker_profile, &worker_cancel).map_err(|_| ())
                    } else {
                        let Some(dir) = state_dir else {
                            return;
                        };
                        crate::intercept::unique_live_sessions_on_profile_in(
                            &dir,
                            &worker_profile,
                            || worker_cancel.load(Ordering::Acquire),
                        )
                        .map_err(|_| ())
                    }
                    #[cfg(not(test))]
                    {
                        crate::intercept::unique_live_sessions_on_profile_in(
                            &state_dir,
                            &worker_profile,
                            || worker_cancel.load(Ordering::Acquire),
                        )
                        .map_err(|_| ())
                    }
                };
                let _ = tx.send(ProbeMessage {
                    generation,
                    profile: worker_profile,
                    outcome,
                });
            });
        if let Ok(thread) = spawned {
            self.session_reminder.worker = Some(ProbeWorker {
                cancel,
                rx,
                thread: Some(thread),
            });
        }
    }

    #[cfg(unix)]
    fn start_probe_for(&mut self, profile: &str, clear_plain: bool, now: SystemTime) {
        self.session_reminder.generation = self.session_reminder.generation.wrapping_add(1);
        self.session_reminder.active = None;
        self.session_reminder.pending_reprobe = false;
        self.session_reminder.queued_profile = None;
        self.session_reminder.clear_plain_on_activate = clear_plain;
        self.clear_drawn_footer_session_reminder();
        if let Some(worker) = self.session_reminder.worker.as_mut() {
            if worker.try_finish().is_some() {
                self.session_reminder.worker = None;
            } else {
                worker.cancel.store(true, Ordering::Release);
                self.session_reminder.queued_profile = Some((profile.to_owned(), clear_plain));
                return;
            }
        }
        self.spawn_probe_worker(profile.to_owned(), now);
    }

    pub(super) fn on_session_reminder_selection_changed(&mut self, previous: &str) {
        #[cfg(unix)]
        {
            if !self.local || !self.session_reminder.enabled || self.overridden {
                self.clear_session_reminder();
                return;
            }
            if !previous.is_empty() && !self.selected.is_empty() && previous != self.selected {
                let now = self.clock_now();
                self.start_probe_for(previous, true, now);
            } else if self
                .session_reminder
                .active
                .as_ref()
                .is_some_and(|active| active.profile == self.selected)
            {
                self.clear_session_reminder();
            }
        }
        #[cfg(not(unix))]
        let _ = previous;
    }

    pub(super) fn clear_session_reminder(&mut self) {
        #[cfg(unix)]
        {
            self.session_reminder.generation = self.session_reminder.generation.wrapping_add(1);
            self.session_reminder.active = None;
            self.session_reminder.queued_profile = None;
            self.session_reminder.pending_reprobe = false;
            self.session_reminder.clear_plain_on_activate = false;
            if let Some(worker) = self.session_reminder.worker.as_mut() {
                worker.cancel.store(true, Ordering::Release);
            }
            self.clear_drawn_footer_session_reminder();
        }
    }

    pub(in crate::tui) fn dismiss_session_reminder(&mut self) {
        self.clear_session_reminder();
    }

    pub(in crate::tui) fn close_session_reminder_overlay(&mut self) {
        #[cfg(unix)]
        if let Some(active) = &mut self.session_reminder.active {
            active.close_overlay();
        }
    }

    #[cfg(unix)]
    fn finish_probe_worker(&mut self, now: SystemTime) {
        let finished = self
            .session_reminder
            .worker
            .as_mut()
            .and_then(ProbeWorker::try_finish);
        let Some(result) = finished else {
            return;
        };
        self.session_reminder.worker = None;
        let Some(msg) = result else {
            return;
        };
        if msg.generation != self.session_reminder.generation {
            return;
        }
        self.session_reminder.last_probe_at = Some(now);
        match msg.outcome {
            Ok(Some(sessions)) if !sessions.is_empty() => {
                let was_inactive = self.session_reminder.active.is_none();
                if let Some(active) = self
                    .session_reminder
                    .active
                    .as_mut()
                    .filter(|active| active.profile == msg.profile)
                {
                    active.update_sessions(sessions);
                } else {
                    self.session_reminder.active = Some(ActiveReminder::new(msg.profile, sessions));
                }
                if was_inactive && self.session_reminder.clear_plain_on_activate {
                    self.session_reminder.clear_plain_on_activate = false;
                    if self.plain_selection_status {
                        self.status.clear();
                        self.plain_selection_status = false;
                        self.keep_status = false;
                    }
                }
            }
            Ok(Some(_)) | Err(()) => {
                self.session_reminder.active = None;
                self.session_reminder.clear_plain_on_activate = false;
                self.clear_drawn_footer_session_reminder();
            }
            Ok(None) => {}
        }
    }

    pub(super) fn reprobe_session_reminder_now(&mut self) {
        #[cfg(unix)]
        {
            if !self.local || !self.session_reminder.enabled || self.overridden {
                return;
            }
            let now = self.clock_now();
            self.finish_probe_worker(now);
            let Some(profile) = self
                .session_reminder
                .active
                .as_ref()
                .map(|active| active.profile.clone())
            else {
                return;
            };
            if self.session_reminder.worker.is_some() {
                self.session_reminder.pending_reprobe = true;
            } else {
                self.spawn_probe_worker(profile, now);
            }
        }
    }

    pub(super) fn poll_session_reminder_at(&mut self, now: std::time::SystemTime) {
        #[cfg(unix)]
        {
            if !self.local || !self.session_reminder.enabled || self.overridden {
                self.clear_session_reminder();
                if let Some(worker) = self.session_reminder.worker.as_mut()
                    && worker.try_finish().is_some()
                {
                    self.session_reminder.worker = None;
                }
                return;
            }
            self.finish_probe_worker(now);
            if self.session_reminder.worker.is_none() {
                if let Some((profile, clear_plain)) = self.session_reminder.queued_profile.take() {
                    self.session_reminder.clear_plain_on_activate = clear_plain;
                    self.spawn_probe_worker(profile, now);
                } else if self.session_reminder.pending_reprobe {
                    self.session_reminder.pending_reprobe = false;
                    if let Some(profile) = self
                        .session_reminder
                        .active
                        .as_ref()
                        .map(|active| active.profile.clone())
                    {
                        self.spawn_probe_worker(profile, now);
                    }
                } else if let Some(profile) = self
                    .session_reminder
                    .active
                    .as_ref()
                    .map(|active| active.profile.clone())
                    && self.session_reminder.last_probe_at.is_none_or(|last| {
                        now.duration_since(last)
                            .is_ok_and(|elapsed| elapsed >= PROBE_INTERVAL)
                    })
                {
                    self.spawn_probe_worker(profile, now);
                }
            }
        }
        #[cfg(not(unix))]
        let _ = now;
    }

    pub(super) fn shutdown_session_reminder(&mut self) {
        #[cfg(unix)]
        {
            self.session_reminder.generation = self.session_reminder.generation.wrapping_add(1);
            self.session_reminder.active = None;
            self.session_reminder.queued_profile = None;
            self.session_reminder.pending_reprobe = false;
            self.session_reminder.clear_plain_on_activate = false;
            if let Some(mut worker) = self.session_reminder.worker.take() {
                worker.stop();
            }
            self.clear_drawn_footer_session_reminder();
        }
    }

    pub(in crate::tui) fn open_session_reminder(
        &mut self,
        snapshot: &crate::monitor::snapshot::MonitorSnapshot,
    ) {
        #[cfg(unix)]
        {
            if !self.has_session_reminder()
                || self.action_busy()
                || self.confirming()
                || self.picker_open()
                || self.typing()
            {
                return;
            }
            let now = self.clock_now();
            if let Some(active) = &mut self.session_reminder.active {
                let rows = active.reconcile_rows(snapshot, now);
                if rows.is_empty() {
                    self.session_reminder.active = None;
                    return;
                }
                active.overlay_open = true;
                active.drawn_rows.clear();
                active.drawn_buttons.clear();
            }
            self.reprobe_session_reminder_now();
        }
        #[cfg(not(unix))]
        let _ = snapshot;
    }

    pub(in crate::tui) fn reminder_up(
        &mut self,
        snapshot: &crate::monitor::snapshot::MonitorSnapshot,
    ) {
        #[cfg(unix)]
        {
            let now = self.clock_now();
            if let Some(active) = &mut self.session_reminder.active {
                let rows = active.reconcile_rows(snapshot, now);
                if !rows.is_empty() {
                    active.focused_index = active.focused_index.saturating_sub(1);
                    active.focused_uuid = Some(rows[active.focused_index].session.clone());
                }
            }
        }
        #[cfg(not(unix))]
        let _ = snapshot;
    }

    pub(in crate::tui) fn reminder_down(
        &mut self,
        snapshot: &crate::monitor::snapshot::MonitorSnapshot,
    ) {
        #[cfg(unix)]
        {
            let now = self.clock_now();
            if let Some(active) = &mut self.session_reminder.active {
                let rows = active.reconcile_rows(snapshot, now);
                if !rows.is_empty() {
                    active.focused_index = (active.focused_index + 1).min(rows.len() - 1);
                    active.focused_uuid = Some(rows[active.focused_index].session.clone());
                }
            }
        }
        #[cfg(not(unix))]
        let _ = snapshot;
    }

    pub(in crate::tui) fn reminder_switch_focused(
        &mut self,
        snapshot: &crate::monitor::snapshot::MonitorSnapshot,
        from_usage: bool,
    ) {
        #[cfg(unix)]
        {
            let now = self.clock_now();
            let target = self.session_reminder.active.as_mut().and_then(|active| {
                let focused = active.focused_uuid.clone()?;
                let rows = active.reconcile_rows(snapshot, now);
                let row = rows.into_iter().find(|row| row.session == focused)?;
                let profile = active.profile.clone();
                active.close_overlay();
                Some((row.session, row.raw_project, profile))
            });
            if let Some((session, raw_project, profile)) = target {
                self.switch_session_from_reminder(
                    &session,
                    raw_project.as_deref(),
                    &profile,
                    from_usage,
                );
            }
        }
        #[cfg(not(unix))]
        let _ = (snapshot, from_usage);
    }

    pub(in crate::tui) fn reminder_click(
        &mut self,
        x: u16,
        y: u16,
        snapshot: &crate::monitor::snapshot::MonitorSnapshot,
        size: (u16, u16),
    ) -> Option<crossterm::event::KeyCode> {
        #[cfg(unix)]
        {
            let now = self.clock_now();
            let active = self.session_reminder.active.as_mut()?;
            if !active.overlay_open || active.drawn_size != size {
                return None;
            }
            let at = Position::new(x, y);
            if let Some((_, uuid)) = active
                .drawn_rows
                .iter()
                .find(|(rect, _)| rect.contains(at))
                .cloned()
            {
                let rows = active.reconcile_rows(snapshot, now);
                if let Some(pos) = rows.iter().position(|row| row.session == uuid) {
                    active.focused_index = pos;
                    active.focused_uuid = Some(uuid);
                }
                return None;
            }
            active
                .drawn_buttons
                .iter()
                .find(|(rect, _)| rect.contains(at))
                .map(|(_, code)| *code)
        }
        #[cfg(not(unix))]
        {
            let _ = (x, y, snapshot, size);
            None
        }
    }

    pub(in crate::tui) fn render_session_reminder(
        &mut self,
        frame: &mut ratatui::Frame<'_>,
        area: ratatui::layout::Rect,
        snapshot: &crate::monitor::snapshot::MonitorSnapshot,
        now: std::time::SystemTime,
    ) {
        #[cfg(unix)]
        {
            if !self.reminder_open() {
                return;
            }
            let keep = self
                .session_reminder
                .active
                .as_mut()
                .is_some_and(|active| view::render_overlay(active, frame, area, snapshot, now));
            if !keep {
                self.session_reminder.active = None;
                self.clear_drawn_footer_session_reminder();
            }
        }
        #[cfg(not(unix))]
        let _ = (frame, area, snapshot, now);
    }

    #[cfg(all(test, unix))]
    pub(super) fn reminder_enabled(&self) -> bool {
        self.session_reminder.enabled
    }

    #[cfg(all(test, unix))]
    pub(super) fn set_test_reminder_enabled(&mut self, enabled: bool) {
        self.session_reminder.enabled = enabled;
    }

    #[cfg(all(test, unix))]
    pub(super) fn reminder_profile(&self) -> Option<&str> {
        self.session_reminder
            .active
            .as_ref()
            .map(|active| active.profile.as_str())
    }

    #[cfg(all(test, unix))]
    pub(super) fn reminder_focused_uuid(&self) -> Option<&str> {
        self.session_reminder
            .active
            .as_ref()
            .and_then(|active| active.focused_uuid.as_deref())
    }

    #[cfg(all(test, unix))]
    pub(super) fn reminder_probe_busy(&self) -> bool {
        self.session_reminder.worker.is_some()
    }

    #[cfg(all(test, unix))]
    pub(super) fn reminder_probe_starts(&self) -> usize {
        self.session_reminder.probe_starts.load(Ordering::SeqCst)
    }

    #[cfg(all(test, unix))]
    pub(super) fn reminder_drawn_rows(&self) -> Vec<(Rect, String)> {
        self.session_reminder
            .active
            .as_ref()
            .map(|active| active.drawn_rows.clone())
            .unwrap_or_default()
    }

    #[cfg(all(test, unix))]
    pub(super) fn reminder_drawn_buttons(&self) -> Vec<(Rect, KeyCode)> {
        self.session_reminder
            .active
            .as_ref()
            .map(|active| active.drawn_buttons.clone())
            .unwrap_or_default()
    }
}

#[cfg(all(test, unix))]
#[path = "session_reminder_tests.rs"]
mod tests;
