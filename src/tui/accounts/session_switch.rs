use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use super::Accounts;

const ANSWER_WAIT: Duration = Duration::from_secs(10);
const MONITOR_FIELD_LIMIT: usize = 1024;

fn clean_field(text: &str) -> String {
    let cleaned = crate::text::filter_terminal_text(text);
    crate::text::truncate_at_char_boundary(&cleaned, MONITOR_FIELD_LIMIT).to_owned()
}

pub(super) fn label(project: Option<&str>, session: &str) -> String {
    let name = project
        .and_then(|project| project.rsplit('/').find(|part| !part.is_empty()))
        .map(clean_field)
        .filter(|name| !name.is_empty());
    name.unwrap_or_else(|| clean_field(&session.chars().take(8).collect::<String>()))
}

pub(super) struct InPlace {
    pub(super) launch: String,
    pub(super) session: String,
    pub(super) launch_profile: String,
    pub(super) label: String,
    pub(super) target_identity: Option<String>,
}

#[cfg(unix)]
struct LoadedRoster {
    names: Vec<String>,
    identities: BTreeMap<String, String>,
    selected: String,
    overridden: bool,
}

#[cfg(unix)]
enum SubmitOutcome {
    Accepted,
    Refused(String),
    SessionEnded,
    Unavailable,
    TimedOut,
    Cancelled,
}

#[cfg(unix)]
enum WorkerResult {
    Lookup {
        label: String,
        session: String,
        outcome: Result<(String, String, LoadedRoster), String>,
    },
    Submit {
        label: String,
        target: String,
        roster: Option<LoadedRoster>,
        outcome: SubmitOutcome,
    },
    Disconnected,
}

#[cfg(unix)]
#[derive(Clone, Copy, PartialEq, Eq)]
enum WorkerKind {
    Lookup,
    Submit,
}

#[cfg(unix)]
struct Worker {
    kind: WorkerKind,
    label: String,
    cancel: Arc<AtomicBool>,
    rx: mpsc::Receiver<WorkerResult>,
    thread: Option<std::thread::JoinHandle<()>>,
}

#[cfg(unix)]
impl Worker {
    fn stop(&mut self) {
        self.cancel.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }

    fn try_finish(&mut self) -> Option<WorkerResult> {
        match self.rx.try_recv() {
            Ok(result) => {
                if let Some(thread) = self.thread.take() {
                    let _ = thread.join();
                }
                Some(result)
            }
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => {
                if let Some(thread) = self.thread.take() {
                    let _ = thread.join();
                }
                Some(WorkerResult::Disconnected)
            }
        }
    }
}

#[cfg(unix)]
impl Drop for Worker {
    fn drop(&mut self) {
        self.stop();
    }
}

#[derive(Default)]
pub(super) struct SessionSwitch {
    pub(super) in_place: Option<InPlace>,
    overview_banner: Option<String>,
    #[cfg(unix)]
    worker: Option<Worker>,
    #[cfg(all(test, unix))]
    pub(super) state_dir: Option<PathBuf>,
    #[cfg(all(test, unix))]
    pub(super) answer_wait: Option<Duration>,
    #[cfg(all(test, unix))]
    pub(super) roster_loader: Option<Arc<dyn Fn() -> super::quick::RosterResult + Send + Sync>>,
    #[cfg(all(test, unix))]
    pub(super) on_published: Option<mpsc::Sender<()>>,
}

#[cfg(unix)]
impl SessionSwitch {
    pub(super) fn busy(&self) -> bool {
        self.worker.is_some()
    }

    pub(super) fn busy_label(&self) -> Option<String> {
        self.worker.as_ref().map(|worker| worker.label.clone())
    }

    pub(super) fn stop(&mut self) {
        if let Some(mut worker) = self.worker.take() {
            worker.stop();
        }
    }

    pub(super) fn stop_lookup(&mut self) {
        if self
            .worker
            .as_ref()
            .is_some_and(|worker| worker.kind == WorkerKind::Lookup)
            && let Some(mut worker) = self.worker.take()
        {
            worker.stop();
        }
    }
}

#[cfg(not(unix))]
impl SessionSwitch {
    pub(super) fn busy(&self) -> bool {
        false
    }
    pub(super) fn busy_label(&self) -> Option<String> {
        None
    }
    pub(super) fn stop(&mut self) {}
    pub(super) fn stop_lookup(&mut self) {}
}

#[cfg(unix)]
fn load_local_roster(
    #[cfg(test)] loader: Option<&Arc<dyn Fn() -> super::quick::RosterResult + Send + Sync>>,
) -> Result<LoadedRoster, String> {
    #[cfg(test)]
    if let Some(loader) = loader {
        let (names, identities, selected, overridden) =
            loader().map_err(|_| "Unable to load local profiles".to_owned())?;
        return Ok(LoadedRoster {
            names,
            identities,
            selected,
            overridden,
        });
    }
    let roster = crate::claude_accounts::monitor_roster()
        .map_err(|_| "Unable to load local profiles".to_owned())?;
    Ok(LoadedRoster {
        names: roster.names,
        identities: roster.identities,
        selected: roster.selected,
        overridden: roster.overridden,
    })
}

impl Accounts {
    pub(in crate::tui) fn overridden(&self) -> bool {
        self.overridden
    }

    pub(in crate::tui) fn overview_banner(&self) -> Option<&str> {
        self.session_switch.overview_banner.as_deref()
    }

    pub(in crate::tui) fn clear_overview_banner(&mut self) {
        self.session_switch.overview_banner = None;
        self.session_switch.stop_lookup();
    }

    pub(in crate::tui) fn action_busy(&self) -> bool {
        self.controls.busy() || self.session_switch.busy()
    }

    pub(super) fn busy_label(&self) -> Option<String> {
        self.controls
            .running_label()
            .or_else(|| self.session_switch.busy_label())
    }

    pub(in crate::tui) fn stop_session_switch(&mut self) {
        self.session_switch.stop();
    }

    pub(in crate::tui) fn open_for_session_switch(&mut self) {
        #[cfg(unix)]
        if let Some(live) = &mut self.live {
            live.open(&self.names, &self.identities, SystemTime::now());
        }
        self.focus = self.focus.min(self.max_focus());
        if self.local {
            self.details.request(false);
        }
    }

    #[cfg(unix)]
    fn state_dir(&self) -> PathBuf {
        #[cfg(test)]
        if let Some(dir) = &self.session_switch.state_dir {
            return dir.clone();
        }
        crate::paths::state_dir()
    }

    #[cfg(unix)]
    fn answer_wait(&self) -> Duration {
        #[cfg(test)]
        if let Some(wait) = self.session_switch.answer_wait {
            return wait;
        }
        ANSWER_WAIT
    }

    #[cfg(unix)]
    fn apply_loaded_roster(&mut self, roster: LoadedRoster) {
        if let Some(live) = &mut self.live {
            for (name, identity) in &self.identities {
                if roster.identities.get(name) != Some(identity) {
                    live.discard(name);
                }
            }
        }
        self.identity_checked = Some(Instant::now());
        self.names = roster.names;
        self.identities = roster.identities;
        self.selected = roster.selected;
        self.overridden = roster.overridden;
        self.focus = self.focus.min(self.max_focus());
    }

    pub(in crate::tui) fn switch_session(&mut self, session: Option<&str>, project: Option<&str>) {
        if !self.local || self.action_busy() || self.confirming() || self.picker_open() {
            return;
        }
        #[cfg(unix)]
        {
            if self.overridden {
                self.session_switch.overview_banner =
                    Some(clean_field("CLAUDE_CONFIG_DIR overrides selection"));
                return;
            }
            let Some(raw_session) = session else {
                self.session_switch.overview_banner = Some(clean_field(
                    "Selected session has no Claude Code session UUID",
                ));
                return;
            };
            let Some(canonical) = crate::intercept::canonical_session(raw_session) else {
                self.session_switch.overview_banner =
                    Some(clean_field("Selected session is not a valid UUID"));
                return;
            };
            let label = label(project, &canonical);
            self.session_switch.overview_banner = Some(clean_field(&format!("Checking {label}…")));
            let state_dir = self.state_dir();
            #[cfg(test)]
            let roster_loader = self.session_switch.roster_loader.clone();
            let cancel = Arc::new(AtomicBool::new(false));
            let worker_cancel = cancel.clone();
            let (tx, rx) = mpsc::channel();
            let worker_label = label.clone();
            let worker_session = canonical.clone();
            let spawned = std::thread::Builder::new()
                .name("session-switch".into())
                .spawn(move || {
                    let outcome = (|| -> Result<(String, String, LoadedRoster), String> {
                        if worker_cancel.load(Ordering::Acquire) {
                            return Err("Switch cancelled".into());
                        }
                        let matches = crate::intercept::live_launches_for_session_in(
                            &state_dir,
                            &worker_session,
                        )
                        .map_err(|error| format!("Cannot inspect live launches: {error:#}"))?;
                        if matches.is_empty() {
                            return Err(
                                "This session was not started by duolane claude, so it cannot switch in place"
                                    .into(),
                            );
                        }
                        if matches.len() > 1 {
                            return Err(
                                "Multiple live launches match this session; switch it from its terminal"
                                    .into(),
                            );
                        }
                        let live = matches.into_iter().next().unwrap();
                        let launch_profile = live
                            .profile
                            .ok_or_else(|| "Launch profile metadata is unavailable".to_owned())?;
                        if worker_cancel.load(Ordering::Acquire) {
                            return Err("Switch cancelled".into());
                        }
                        let roster = load_local_roster(
                            #[cfg(test)]
                            roster_loader.as_ref(),
                        )?;
                        if roster.overridden {
                            return Err("CLAUDE_CONFIG_DIR overrides selection".into());
                        }
                        Ok((live.id, launch_profile, roster))
                    })();
                    let _ = tx.send(WorkerResult::Lookup {
                        label: worker_label,
                        session: worker_session,
                        outcome,
                    });
                });
            match spawned {
                Ok(thread) => {
                    self.session_switch.worker = Some(Worker {
                        kind: WorkerKind::Lookup,
                        label: format!("Switch {label}"),
                        cancel,
                        rx,
                        thread: Some(thread),
                    });
                }
                Err(_) => {
                    self.session_switch.overview_banner =
                        Some(clean_field("Could not start session lookup"));
                }
            }
        }
        #[cfg(not(unix))]
        let _ = (session, project);
    }

    pub(in crate::tui) fn next_in_place(&mut self) {
        let Some(launch_profile) = self
            .session_switch
            .in_place
            .as_ref()
            .map(|in_place| in_place.launch_profile.clone())
        else {
            return;
        };
        let after = self.pending.as_ref().map(|(name, _)| name.clone());
        let states = self.current_states();
        let index = super::quick::target(&self.names, &states, &launch_profile, after.as_deref())
            .or_else(|| {
                after
                    .as_ref()
                    .and_then(|name| self.names.iter().position(|item| item == name))
            });
        if let Some(index) = index {
            let target_name = self.names[index].clone();
            let target_identity = self.identities.get(&target_name).cloned();
            self.confirmation_visible = false;
            self.pending = Some((target_name, launch_profile));
            if let Some(in_place) = &mut self.session_switch.in_place {
                in_place.target_identity = target_identity;
            }
            self.status.clear();
        } else {
            self.status = "No other profile to switch to".into();
        }
    }

    pub(in crate::tui) fn switching_in_place(&self) -> bool {
        self.session_switch.in_place.is_some()
    }

    pub(super) fn send_in_place(&mut self, target: &str, in_place: InPlace) {
        #[cfg(unix)]
        {
            if self.action_busy() {
                self.status = clean_field("Another account action is already running");
                return;
            }
            let target_name = target.to_owned();
            let status_label = in_place.label.clone();
            self.status = clean_field(&format!("Switching {status_label} to {target_name}…"));
            let state_dir = self.state_dir();
            let wait = self.answer_wait();
            let now = SystemTime::now();
            let now_secs = now.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
            let usage = self.usage_limits(now);
            let cached_details = self.details.checked_roster();
            #[cfg(test)]
            let roster_loader = self.session_switch.roster_loader.clone();
            #[cfg(test)]
            let on_published = self.session_switch.on_published.clone();
            let cancel = Arc::new(AtomicBool::new(false));
            let worker_cancel = cancel.clone();
            let (tx, rx) = mpsc::channel();
            let worker_target = target_name.clone();
            let worker_label = status_label.clone();
            let spawned = std::thread::Builder::new()
                .name("session-switch".into())
                .spawn(move || {
                    let mut loaded_roster = None;
                    let outcome = (|| -> SubmitOutcome {
                        if worker_cancel.load(Ordering::Acquire) {
                            return SubmitOutcome::Cancelled;
                        }
                        let matches = match crate::intercept::live_launches_for_session_in(
                            &state_dir,
                            &in_place.session,
                        ) {
                            Ok(matches) => matches,
                            Err(error) => {
                                return SubmitOutcome::Refused(format!(
                                    "cannot inspect live launches: {error:#}"
                                ));
                            }
                        };
                        if matches.is_empty() {
                            return SubmitOutcome::Refused("session is no longer running".into());
                        }
                        if matches.len() > 1 {
                            return SubmitOutcome::Refused(
                                "multiple live launches match this session".into(),
                            );
                        }
                        let live = matches.into_iter().next().unwrap();
                        if live.id != in_place.launch {
                            return SubmitOutcome::Refused(
                                "session moved to another launch".into(),
                            );
                        }
                        let Some(launch_profile) = live.profile else {
                            return SubmitOutcome::Refused(
                                "launch profile metadata is unavailable".into(),
                            );
                        };
                        let roster = match load_local_roster(
                            #[cfg(test)]
                            roster_loader.as_ref(),
                        ) {
                            Ok(roster) => roster,
                            Err(error) => return SubmitOutcome::Refused(error),
                        };
                        if roster.overridden {
                            loaded_roster = Some(roster);
                            return SubmitOutcome::Refused(
                                "CLAUDE_CONFIG_DIR overrides selection".into(),
                            );
                        }
                        if !roster.names.iter().any(|name| name == &worker_target) {
                            loaded_roster = Some(roster);
                            return SubmitOutcome::Refused(format!(
                                "{worker_target} is no longer registered"
                            ));
                        }
                        if roster.identities.get(&worker_target)
                            != in_place.target_identity.as_ref()
                        {
                            loaded_roster = Some(roster);
                            return SubmitOutcome::Refused(format!(
                                "{worker_target} changed since it was confirmed; reload and retry"
                            ));
                        }
                        let aligned = match &cached_details {
                            Some(details) => {
                                details.aligned_identities(&roster.names, &roster.identities)
                            }
                            None => crate::claude_accounts::profile_state::Roster::unknown(
                                &roster.names,
                            ),
                        };
                        let states = aligned.verified_states(&usage, now_secs);
                        let eligible = super::quick::is_candidate(
                            &roster.names,
                            &states,
                            &launch_profile,
                            &worker_target,
                        );
                        loaded_roster = Some(roster);
                        if !eligible {
                            return SubmitOutcome::Refused(format!(
                                "{worker_target} is no longer eligible to switch to"
                            ));
                        }
                        if worker_cancel.load(Ordering::Acquire) {
                            return SubmitOutcome::Cancelled;
                        }
                        let deadline = Instant::now() + wait;
                        let request_id = match crate::intercept::publish_request_in(
                            &state_dir,
                            &in_place.launch,
                            &worker_target,
                            Some(in_place.session),
                            in_place.target_identity,
                            Some(deadline),
                            || worker_cancel.load(Ordering::Acquire),
                        ) {
                            Ok(id) => id,
                            Err(error) => return SubmitOutcome::Refused(format!("{error:#}")),
                        };
                        #[cfg(test)]
                        if let Some(signal) = &on_published {
                            let _ = signal.send(());
                        }
                        match crate::intercept::wait_for_result_in(
                            &state_dir,
                            &in_place.launch,
                            &request_id,
                            deadline,
                            || worker_cancel.load(Ordering::Acquire),
                        ) {
                            Ok(crate::intercept::WaitOutcome::Answered(result))
                                if result.status == crate::intercept::SwitchStatus::Accepted =>
                            {
                                SubmitOutcome::Accepted
                            }
                            Ok(crate::intercept::WaitOutcome::Answered(result)) => {
                                SubmitOutcome::Refused(clean_field(&result.message))
                            }
                            Ok(crate::intercept::WaitOutcome::SessionEnded) => {
                                SubmitOutcome::SessionEnded
                            }
                            Ok(crate::intercept::WaitOutcome::Unavailable) => {
                                SubmitOutcome::Unavailable
                            }
                            Ok(crate::intercept::WaitOutcome::TimedOut) => SubmitOutcome::TimedOut,
                            Ok(crate::intercept::WaitOutcome::Cancelled) => {
                                SubmitOutcome::Cancelled
                            }
                            Err(error) => SubmitOutcome::Refused(format!("{error:#}")),
                        }
                    })();
                    let _ = tx.send(WorkerResult::Submit {
                        label: worker_label,
                        target: worker_target,
                        roster: loaded_roster,
                        outcome,
                    });
                });
            match spawned {
                Ok(thread) => {
                    self.session_switch.worker = Some(Worker {
                        kind: WorkerKind::Submit,
                        label: format!("Switching {status_label} to {target_name}"),
                        cancel,
                        rx,
                        thread: Some(thread),
                    });
                }
                Err(_) => {
                    self.status = clean_field(&format!("{status_label} could not start switch"));
                }
            }
        }
        #[cfg(not(unix))]
        let _ = (target, in_place);
    }

    pub(super) fn poll_in_place(&mut self) -> bool {
        #[cfg(unix)]
        {
            let Some(result) = self
                .session_switch
                .worker
                .as_mut()
                .and_then(Worker::try_finish)
            else {
                return false;
            };
            self.session_switch.worker = None;
            match result {
                WorkerResult::Lookup {
                    label,
                    session,
                    outcome: Ok((launch, launch_profile, roster)),
                } => {
                    self.apply_loaded_roster(roster);
                    if self.overridden {
                        self.session_switch.overview_banner =
                            Some(clean_field("CLAUDE_CONFIG_DIR overrides selection"));
                        return false;
                    }
                    let states = self.current_states();
                    let Some(index) =
                        super::quick::target(&self.names, &states, &launch_profile, None)
                    else {
                        self.session_switch.overview_banner =
                            Some(clean_field("No other profile to switch to"));
                        return false;
                    };
                    let target_name = self.names[index].clone();
                    let target_identity = self.identities.get(&target_name).cloned();
                    self.session_switch.overview_banner = None;
                    self.controls.clear_message();
                    self.display_notice = None;
                    self.status.clear();
                    self.keep_status = false;
                    self.confirmation_visible = false;
                    self.session_switch.in_place = Some(InPlace {
                        launch,
                        session,
                        launch_profile: launch_profile.clone(),
                        label,
                        target_identity,
                    });
                    self.pending = Some((target_name, launch_profile));
                    true
                }
                WorkerResult::Lookup {
                    outcome: Err(reason),
                    ..
                } => {
                    self.session_switch.overview_banner = Some(clean_field(&reason));
                    false
                }
                WorkerResult::Submit {
                    label,
                    target,
                    roster,
                    outcome,
                } => {
                    if let Some(roster) = roster {
                        self.apply_loaded_roster(roster);
                    }
                    self.controls.clear_message();
                    self.display_notice = None;
                    self.keep_status = false;
                    self.status = clean_field(&match outcome {
                        SubmitOutcome::Accepted => {
                            format!("{label} switching to {target} in its terminal")
                        }
                        SubmitOutcome::Refused(reason) => {
                            format!("{label} did not switch: {reason}")
                        }
                        SubmitOutcome::SessionEnded => {
                            format!("{label} ended before it answered")
                        }
                        SubmitOutcome::Unavailable => {
                            format!("{label} switch result unavailable")
                        }
                        SubmitOutcome::TimedOut => {
                            format!("{label} did not answer the switch")
                        }
                        SubmitOutcome::Cancelled => format!("{label} switch cancelled"),
                    });
                    false
                }
                WorkerResult::Disconnected => {
                    self.session_switch.overview_banner =
                        Some(clean_field("Session switch failed unexpectedly"));
                    false
                }
            }
        }
        #[cfg(not(unix))]
        {
            false
        }
    }
}

#[cfg(all(test, unix))]
#[path = "session_switch_tests.rs"]
mod tests;
