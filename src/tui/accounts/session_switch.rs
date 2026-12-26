use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use super::Accounts;
use super::picker::Outcome;

const ANSWER_WAIT: Duration = Duration::from_secs(10);

#[path = "session_switch_worker.rs"]
mod worker;
pub(in crate::tui) use worker::SwitchOrigin;
pub(super) use worker::{InPlace, SessionSwitch, label};
#[cfg(unix)]
use worker::{
    LoadedRoster, SubmitOutcome, Worker, WorkerKind, WorkerResult, clean_field, load_local_roster,
    run_lookup,
};

#[cfg(all(test, unix))]
impl Accounts {
    pub(super) fn set_test_overview_banner(&mut self, banner: Option<&str>) {
        self.session_switch.overview_banner = banner.map(str::to_owned);
    }

    pub(super) fn set_test_submit_worker(
        &mut self,
        label: Option<&str>,
    ) -> Option<Box<dyn std::any::Any>> {
        let Some(label) = label else {
            self.session_switch.worker = None;
            return None;
        };
        let (tx, rx) = mpsc::channel();
        self.session_switch.worker = Some(Worker {
            kind: WorkerKind::Submit,
            origin: SwitchOrigin::Usage,
            label: label.to_owned(),
            cancel: Arc::new(AtomicBool::new(false)),
            rx,
            thread: None,
        });
        Some(Box::new(tx))
    }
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

    pub(super) fn session_switch_busy_label(&self) -> Option<String> {
        self.session_switch.busy_label()
    }

    pub(in crate::tui) fn stop_session_switch(&mut self) {
        self.session_switch.stop();
        self.set_live_blocked_profile(None);
    }

    pub(in crate::tui) fn open_for_session_switch(&mut self) {
        #[cfg(unix)]
        {
            let overview = self.summary_profile();
            if let Some(live) = &mut self.live {
                live.sync_overview_profile(overview.as_deref());
                live.open(&self.names, &self.identities, SystemTime::now());
            }
        }
        self.focus = self.focus.min(self.max_focus());
        if self.local {
            self.details.request(false);
        }
    }

    #[cfg(unix)]
    pub(super) fn state_dir(&self) -> PathBuf {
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

    #[cfg(all(test, unix))]
    pub(super) fn apply_test_roster(
        &mut self,
        names: Vec<String>,
        identities: std::collections::BTreeMap<String, String>,
        selected: &str,
    ) {
        self.apply_loaded_roster(LoadedRoster {
            names,
            identities,
            selected: selected.into(),
            overridden: false,
        });
    }

    #[cfg(unix)]
    fn apply_loaded_roster(&mut self, roster: LoadedRoster) {
        self.keeping_focus(|accounts| accounts.replace_roster(roster));
    }

    #[cfg(unix)]
    fn replace_roster(&mut self, roster: LoadedRoster) {
        let previous_selected = self.selected.clone();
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
        self.on_roster_selection_changed(&previous_selected);
    }

    #[cfg(unix)]
    pub(super) fn report_switch_refusal(
        &mut self,
        origin: SwitchOrigin,
        tone: crate::claude_accounts::profile_state::Tone,
        message: &str,
    ) {
        match origin {
            SwitchOrigin::Overview => {
                self.session_switch.overview_banner = Some(clean_field(message));
            }
            SwitchOrigin::Usage => {
                self.session_switch.overview_banner = None;
                self.say(tone, clean_field(message));
            }
        }
    }

    pub(super) fn show_overview_message(&mut self, text: &str) {
        self.session_switch.overview_banner = Some(text.to_owned());
    }

    pub(in crate::tui) fn show_outcome(&mut self, outcome: Option<Outcome>) {
        let Some(outcome) = outcome else { return };
        self.show_overview_message(&outcome.text);
        self.controls.passing = outcome.done.then_some(outcome.text);
    }

    pub(in crate::tui) fn expire_overview_message(&mut self) {
        if let Some(passing) = self.controls.passing.take()
            && self.session_switch.overview_banner.as_ref() == Some(&passing)
        {
            self.session_switch.overview_banner = None;
        }
    }

    pub(in crate::tui) fn switch_session(&mut self, session: Option<&str>, project: Option<&str>) {
        if self.reminder_open() {
            return;
        }
        self.switch_session_with(session, project, SwitchOrigin::Overview, None, false);
    }

    #[cfg(unix)]
    pub(super) fn switch_session_from_reminder(
        &mut self,
        session: &str,
        project: Option<&str>,
        expected_profile: &str,
        from_usage: bool,
    ) {
        let origin = if from_usage {
            SwitchOrigin::Usage
        } else {
            SwitchOrigin::Overview
        };
        self.switch_session_with(
            Some(session),
            project,
            origin,
            Some(expected_profile.to_owned()),
            true,
        );
    }

    fn switch_session_with(
        &mut self,
        session: Option<&str>,
        project: Option<&str>,
        origin: SwitchOrigin,
        expected_profile: Option<String>,
        prefer_selected: bool,
    ) {
        if !self.local || self.action_busy() || self.confirming() || self.picker_open() {
            return;
        }
        #[cfg(unix)]
        {
            use crate::claude_accounts::profile_state::Tone;
            if self.overridden {
                self.report_switch_refusal(
                    origin,
                    Tone::Warn,
                    "CLAUDE_CONFIG_DIR overrides selection",
                );
                return;
            }
            let Some(raw_session) = session else {
                self.report_switch_refusal(
                    origin,
                    Tone::Warn,
                    "Selected session has no Claude Code session UUID",
                );
                return;
            };
            let Some(canonical) = crate::intercept::canonical_session(raw_session) else {
                self.report_switch_refusal(
                    origin,
                    Tone::Warn,
                    "Selected session is not a valid UUID",
                );
                return;
            };
            let label = label(project, &canonical);
            if origin == SwitchOrigin::Overview {
                self.session_switch.overview_banner =
                    Some(clean_field(&format!("Checking {label}…")));
            } else {
                self.session_switch.overview_banner = None;
            }
            let state_dir = self.state_dir();
            #[cfg(test)]
            let roster_loader = self.session_switch.roster_loader.clone();
            let cancel = Arc::new(AtomicBool::new(false));
            let worker_cancel = cancel.clone();
            let (tx, rx) = mpsc::channel();
            let worker_label = label.clone();
            let worker_session = canonical.clone();
            let worker_expected = expected_profile.clone();
            let spawned = std::thread::Builder::new()
                .name("session-switch".into())
                .spawn(move || {
                    let outcome = run_lookup(
                        &state_dir,
                        &worker_session,
                        &worker_label,
                        worker_expected.as_deref(),
                        &worker_cancel,
                        #[cfg(test)]
                        roster_loader.as_ref(),
                    );
                    let _ = tx.send(WorkerResult::Lookup {
                        origin,
                        expected_profile: worker_expected,
                        prefer_selected,
                        label: worker_label,
                        session: worker_session,
                        outcome,
                    });
                });
            match spawned {
                Ok(thread) => {
                    self.session_switch.worker = Some(Worker {
                        kind: WorkerKind::Lookup,
                        origin,
                        label: format!("Checking {label}"),
                        cancel,
                        rx,
                        thread: Some(thread),
                    });
                }
                Err(_) => {
                    self.report_switch_refusal(origin, Tone::Bad, "Could not start session lookup");
                }
            }
        }
        #[cfg(not(unix))]
        let _ = (session, project, origin, expected_profile, prefer_selected);
    }

    fn states_from(
        &self,
        launch: &str,
    ) -> Vec<crate::claude_accounts::profile_state::ProfileState> {
        let mut states = self.current_states();
        crate::claude_accounts::profile_state::mark_suggestion(&self.names, &mut states, launch);
        states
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
        let after = self.pending.as_ref().map(|(name, ..)| name.clone());
        let states = self.states_from(&launch_profile);
        let after_name = after.as_deref();
        let index =
            super::quick::in_place_target(&self.names, &states, &launch_profile, after_name)
                .or_else(|| {
                    after
                        .as_ref()
                        .and_then(|name| self.names.iter().position(|item| item == name))
                });
        if let Some(index) = index {
            let target_name = self.names[index].clone();
            let target_identity = self.identities.get(&target_name).cloned();
            self.confirmation_visible = false;
            self.pending = Some((target_name, launch_profile, None));
            if let Some(in_place) = &mut self.session_switch.in_place {
                in_place.target_identity = target_identity;
            }
            self.status.clear();
            self.plain_selection_status = false;
        } else {
            #[cfg(unix)]
            {
                self.cancel();
                self.refuse_without_target(SwitchOrigin::Usage, &states, &launch_profile);
            }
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
                self.plain_selection_status = false;
                return;
            }
            let target_name = target.to_owned();
            let status_label = in_place.label.clone();
            self.stop_live_usage_for_profile(&target_name);
            self.set_live_blocked_profile(Some(&target_name));
            self.status = clean_field(&format!("Switching {status_label} to {target_name}…"));
            self.plain_selection_status = false;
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
                        if let Some(expected) = &in_place.expected_profile
                            && launch_profile != *expected
                        {
                            return SubmitOutcome::Refused(format!("is no longer on {expected}"));
                        }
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
                        let eligible = crate::claude_accounts::profile_state::is_candidate(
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
                        origin: SwitchOrigin::Usage,
                        label: format!("Switching {status_label} to {target_name}"),
                        cancel,
                        rx,
                        thread: Some(thread),
                    });
                }
                Err(_) => {
                    self.set_live_blocked_profile(None);
                    self.status = clean_field(&format!("{status_label} could not start switch"));
                    self.plain_selection_status = false;
                }
            }
        }
        #[cfg(not(unix))]
        let _ = (target, in_place);
    }

    pub(super) fn poll_in_place(&mut self) -> Option<SwitchOrigin> {
        #[cfg(unix)]
        {
            use crate::claude_accounts::profile_state::Tone;
            let result = self
                .session_switch
                .worker
                .as_mut()
                .and_then(Worker::try_finish)?;
            self.session_switch.worker = None;
            match result {
                WorkerResult::Lookup {
                    origin,
                    expected_profile,
                    prefer_selected,
                    label,
                    session,
                    outcome: Ok((launch, launch_profile, roster)),
                } => {
                    self.apply_loaded_roster(roster);
                    if self.overridden {
                        self.report_switch_refusal(
                            origin,
                            Tone::Warn,
                            "CLAUDE_CONFIG_DIR overrides selection",
                        );
                        return None;
                    }
                    let states = self.states_from(&launch_profile);
                    let preferred = prefer_selected
                        .then(|| {
                            crate::claude_accounts::profile_state::is_candidate(
                                &self.names,
                                &states,
                                &launch_profile,
                                &self.selected,
                            )
                            .then(|| self.names.iter().position(|name| name == &self.selected))
                            .flatten()
                        })
                        .flatten();
                    let Some(index) = preferred.or_else(|| {
                        super::quick::in_place_target(&self.names, &states, &launch_profile, None)
                    }) else {
                        self.refuse_without_target(origin, &states, &launch_profile);
                        return None;
                    };
                    let target_name = self.names[index].clone();
                    let target_identity = self.identities.get(&target_name).cloned();
                    self.session_switch.overview_banner = None;
                    self.controls.clear_message();
                    self.display_notice = None;
                    self.status.clear();
                    self.plain_selection_status = false;
                    self.keep_status = false;
                    self.confirmation_visible = false;
                    self.session_switch.in_place = Some(InPlace {
                        launch,
                        session,
                        launch_profile: launch_profile.clone(),
                        expected_profile,
                        label,
                        target_identity,
                    });
                    self.pending = Some((target_name, launch_profile, None));
                    Some(origin)
                }
                WorkerResult::Lookup {
                    origin,
                    expected_profile,
                    outcome: Err(reason),
                    ..
                } => {
                    self.report_switch_refusal(origin, Tone::Warn, &reason);
                    if expected_profile.is_some() {
                        self.reprobe_session_reminder_now();
                    }
                    None
                }
                WorkerResult::Submit {
                    label,
                    target,
                    roster,
                    outcome,
                } => {
                    self.set_live_blocked_profile(None);
                    if let Some(roster) = roster {
                        self.apply_loaded_roster(roster);
                    }
                    self.controls.clear_message();
                    self.display_notice = None;
                    self.keep_status = false;
                    self.plain_selection_status = false;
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
                    self.reprobe_session_reminder_now();
                    None
                }
                WorkerResult::Disconnected { origin } => {
                    self.set_live_blocked_profile(None);
                    self.report_switch_refusal(
                        origin,
                        Tone::Bad,
                        "Session switch failed unexpectedly",
                    );
                    None
                }
            }
        }
        #[cfg(not(unix))]
        {
            None
        }
    }
}

#[cfg(all(test, unix))]
#[path = "session_switch_tests.rs"]
mod tests;
