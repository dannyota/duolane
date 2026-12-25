use std::collections::BTreeMap;
#[cfg(all(test, unix))]
use std::path::PathBuf;
#[cfg(unix)]
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(unix)]
use std::sync::{Arc, mpsc};
#[cfg(all(test, unix))]
use std::time::Duration;

const MONITOR_FIELD_LIMIT: usize = 1024;

pub(super) fn clean_field(text: &str) -> String {
    let cleaned = crate::text::filter_terminal_text(text);
    crate::text::truncate_at_char_boundary(&cleaned, MONITOR_FIELD_LIMIT).to_owned()
}

pub(in crate::tui::accounts) fn label(project: Option<&str>, session: &str) -> String {
    let name = project
        .map(crate::text::filter_terminal_text)
        .and_then(|cleaned| {
            cleaned
                .rsplit('/')
                .find(|part| !part.is_empty())
                .map(|part| {
                    crate::text::truncate_at_char_boundary(part, MONITOR_FIELD_LIMIT).to_owned()
                })
        })
        .filter(|name| !name.is_empty());
    name.unwrap_or_else(|| clean_field(&session.chars().take(8).collect::<String>()))
}

pub(in crate::tui::accounts) struct InPlace {
    pub(in crate::tui::accounts) launch: String,
    pub(in crate::tui::accounts) session: String,
    pub(in crate::tui::accounts) launch_profile: String,
    pub(in crate::tui::accounts) expected_profile: Option<String>,
    pub(in crate::tui::accounts) label: String,
    pub(in crate::tui::accounts) target_identity: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::tui) enum SwitchOrigin {
    Overview,
    Usage,
}

#[cfg(unix)]
pub(super) fn load_local_roster(
    #[cfg(test)] loader: Option<
        &Arc<dyn Fn() -> crate::tui::accounts::quick::RosterResult + Send + Sync>,
    >,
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

#[cfg(unix)]
pub(super) fn run_lookup(
    state_dir: &std::path::Path,
    worker_session: &str,
    worker_label: &str,
    worker_expected: Option<&str>,
    worker_cancel: &AtomicBool,
    #[cfg(test)] roster_loader: Option<
        &Arc<dyn Fn() -> crate::tui::accounts::quick::RosterResult + Send + Sync>,
    >,
) -> Result<(String, String, LoadedRoster), String> {
    if worker_cancel.load(Ordering::Acquire) {
        return Err("Switch cancelled".into());
    }
    let matches = crate::intercept::live_launches_for_session_in(state_dir, worker_session)
        .map_err(|error| format!("Cannot inspect live launches: {error:#}"))?;
    if matches.is_empty() {
        return match worker_expected {
            Some(expected) => Err(format!("{worker_label} is no longer on {expected}")),
            None => Err(
                "This session was not started by duolane claude, so it cannot switch in place"
                    .into(),
            ),
        };
    }
    if matches.len() > 1 {
        return Err(
            "Multiple live launches match this session; switch it from its terminal".into(),
        );
    }
    let live = matches.into_iter().next().unwrap();
    let launch_profile = match (worker_expected, live.profile) {
        (Some(expected), Some(actual)) if actual != expected => {
            return Err(format!("{worker_label} is no longer on {expected}"));
        }
        (Some(expected), None) => {
            return Err(format!("{worker_label} is no longer on {expected}"));
        }
        (_, Some(actual)) => actual,
        (None, None) => {
            return Err("Launch profile metadata is unavailable".to_owned());
        }
    };
    if worker_cancel.load(Ordering::Acquire) {
        return Err("Switch cancelled".into());
    }
    let roster = load_local_roster(
        #[cfg(test)]
        roster_loader,
    )?;
    if roster.overridden {
        return Err("CLAUDE_CONFIG_DIR overrides selection".into());
    }
    Ok((live.id, launch_profile, roster))
}

#[cfg(unix)]
pub(super) struct LoadedRoster {
    pub(super) names: Vec<String>,
    pub(super) identities: BTreeMap<String, String>,
    pub(super) selected: String,
    pub(super) overridden: bool,
}

#[cfg(unix)]
pub(super) enum SubmitOutcome {
    Accepted,
    Refused(String),
    SessionEnded,
    Unavailable,
    TimedOut,
    Cancelled,
}

#[cfg(unix)]
pub(super) enum WorkerResult {
    Lookup {
        origin: SwitchOrigin,
        expected_profile: Option<String>,
        prefer_selected: bool,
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
    Disconnected {
        origin: SwitchOrigin,
    },
}

#[cfg(unix)]
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum WorkerKind {
    Lookup,
    Submit,
}

#[cfg(unix)]
pub(super) struct Worker {
    pub(super) kind: WorkerKind,
    pub(super) origin: SwitchOrigin,
    pub(super) label: String,
    pub(super) cancel: Arc<AtomicBool>,
    pub(super) rx: mpsc::Receiver<WorkerResult>,
    pub(super) thread: Option<std::thread::JoinHandle<()>>,
}

#[cfg(unix)]
impl Worker {
    pub(super) fn stop(&mut self) {
        self.cancel.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }

    pub(super) fn try_finish(&mut self) -> Option<WorkerResult> {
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
                Some(WorkerResult::Disconnected {
                    origin: self.origin,
                })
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
pub(in crate::tui::accounts) struct SessionSwitch {
    pub(in crate::tui::accounts) in_place: Option<InPlace>,
    pub(super) overview_banner: Option<String>,
    #[cfg(unix)]
    pub(super) worker: Option<Worker>,
    #[cfg(all(test, unix))]
    pub(in crate::tui::accounts) state_dir: Option<PathBuf>,
    #[cfg(all(test, unix))]
    pub(in crate::tui::accounts) answer_wait: Option<Duration>,
    #[cfg(all(test, unix))]
    pub(in crate::tui::accounts) roster_loader:
        Option<Arc<dyn Fn() -> crate::tui::accounts::quick::RosterResult + Send + Sync>>,
    #[cfg(all(test, unix))]
    pub(in crate::tui::accounts) on_published: Option<mpsc::Sender<()>>,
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
