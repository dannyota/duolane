use crate::claude_accounts::profile_state::Roster;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

const REUSE: Duration = Duration::from_secs(300);

static SEQUENCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

pub(super) fn next_sequence() -> u64 {
    SEQUENCE.fetch_add(1, Ordering::Relaxed)
}

struct Job {
    receiver: mpsc::Receiver<Option<Roster>>,
    sequence: u64,
    cancelled: Arc<AtomicBool>,
    handle: std::thread::JoinHandle<()>,
}

#[derive(Default)]
pub(super) struct Details {
    checked: Option<(Roster, Instant, u64)>,
    #[cfg(unix)]
    account_sequences: std::collections::BTreeMap<String, u64>,
    job: Option<Job>,
    again: bool,
}

impl Details {
    pub(super) fn request(&mut self, force: bool) {
        #[cfg(all(unix, not(test)))]
        self.request_with(force, crate::claude_accounts::monitor_details);
        #[cfg(any(not(unix), test))]
        let _ = force;
    }

    pub(super) fn request_with(
        &mut self,
        force: bool,
        check: impl FnOnce(&AtomicBool) -> Option<Roster> + Send + 'static,
    ) {
        let fresh = self
            .checked
            .as_ref()
            .is_some_and(|(_, at, _)| at.elapsed() < REUSE);
        if self.job.is_some() {
            self.again |= force;
            return;
        }
        if fresh && !force {
            return;
        }
        let sequence = next_sequence();
        let (sender, receiver) = mpsc::channel();
        let cancelled = Arc::new(AtomicBool::new(false));
        let flag = cancelled.clone();
        let spawned = std::thread::Builder::new()
            .name("account-details".into())
            .spawn(move || {
                let _ = sender.send(check(&flag));
            });
        if let Ok(handle) = spawned {
            self.job = Some(Job {
                receiver,
                sequence,
                cancelled,
                handle,
            });
        }
    }

    pub(super) fn poll(&mut self) {
        let Some(job) = &self.job else {
            return;
        };
        let result = match job.receiver.try_recv() {
            Err(mpsc::TryRecvError::Empty) => return,
            Ok(result) => result,
            Err(mpsc::TryRecvError::Disconnected) => None,
        };
        let Some(job) = self.job.take() else { return };
        let _ = job.handle.join();
        if let Some(roster) = result {
            #[cfg(unix)]
            for name in roster.live_accounts().keys() {
                self.account_sequences.insert(name.clone(), job.sequence);
            }
            #[cfg(unix)]
            let roster = {
                let mut roster = roster;
                roster.retain_failed(
                    self.checked
                        .as_ref()
                        .map_or(&Roster::default(), |(previous, _, _)| previous),
                );
                roster
            };
            self.checked = Some((roster, Instant::now(), job.sequence));
        }
        if std::mem::take(&mut self.again) {
            self.request(true);
        }
    }

    pub(super) fn checking(&self) -> bool {
        self.job.is_some()
    }

    #[cfg(unix)]
    pub(super) fn checked_roster(&self) -> Option<Roster> {
        self.checked.as_ref().map(|(roster, _, _)| roster.clone())
    }

    #[cfg(test)]
    pub(super) fn set_checked(&mut self, roster: Roster) {
        self.checked = Some((roster, Instant::now(), next_sequence()));
    }

    pub(super) fn roster(
        &self,
        names: &[String],
        identities: &std::collections::BTreeMap<String, String>,
    ) -> Roster {
        match &self.checked {
            Some((roster, _, _)) => roster.aligned_identities(names, identities),
            None => Roster::unknown(names),
        }
    }

    #[cfg(unix)]
    pub(super) fn live_accounts(
        &self,
        names: &[String],
        identities: &std::collections::BTreeMap<String, String>,
    ) -> Option<
        std::collections::BTreeMap<String, Option<crate::claude_accounts::live_usage::LiveAccount>>,
    > {
        self.checked
            .as_ref()
            .map(|(roster, _, _)| roster.aligned_identities(names, identities).live_accounts())
    }

    #[cfg(unix)]
    pub(super) fn sequence(&self, name: &str) -> Option<u64> {
        self.account_sequences.get(name).copied()
    }

    pub(super) fn summary(&self) -> String {
        match (&self.checked, self.checking()) {
            (_, true) => "Accounts checking".into(),
            (Some((_, at, _)), false) => format!(
                "Accounts checked {} ago",
                super::cells::format_duration(at.elapsed())
            ),
            (None, false) => "Accounts not checked".into(),
        }
    }
}

impl Drop for Details {
    fn drop(&mut self) {
        if let Some(job) = self.job.take() {
            job.cancelled.store(true, Ordering::Relaxed);
            let _ = job.handle.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wait(details: &mut Details) {
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        while std::time::Instant::now() < deadline {
            details.poll();
            if !details.checking() {
                return;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        panic!("check did not finish");
    }

    #[test]
    fn check_runs_once_at_a_time_and_reuses_a_fresh_result() {
        let mut details = Details::default();
        assert_eq!(details.summary(), "Accounts not checked");
        let (release, gate) = mpsc::channel::<()>();
        details.request_with(false, move |_| {
            let _ = gate.recv();
            Some(Roster::default())
        });
        assert_eq!(details.summary(), "Accounts checking");
        details.request_with(false, |_| panic!("second check started during a check"));
        assert!(!details.again);
        details.request_with(true, |_| panic!("second check started during a check"));
        assert!(details.again);
        release.send(()).unwrap();
        wait(&mut details);
        assert!(!details.again);
        assert!(details.summary().starts_with("Accounts checked "));
        details.request_with(false, |_| panic!("fresh result was not reused"));
        assert!(!details.checking());
        details.request_with(true, |_| None);
        assert!(details.checking());
        wait(&mut details);
        assert!(details.summary().starts_with("Accounts checked "));
    }

    #[cfg(unix)]
    #[test]
    fn retained_failed_details_keep_their_original_sequence() {
        let mut details = Details::default();
        details.request_with(true, |_| {
            Some(Roster::from_status(&[("backup", r#"{"loggedIn":false}"#)]))
        });
        wait(&mut details);
        let old = details.sequence("backup").unwrap();
        details.request_with(true, |_| Some(Roster::from_status(&[("backup", "{}")])));
        wait(&mut details);
        assert_eq!(details.sequence("backup"), Some(old));
    }

    #[cfg(unix)]
    #[test]
    fn incomplete_signed_in_details_keep_verified_account_and_sequence() {
        let mut details = Details::default();
        details.request_with(true, |_| {
            Some(Roster::from_status(&[(
                "backup",
                r#"{"loggedIn":true,"email":"a@example.test","orgId":"org"}"#,
            )]))
        });
        wait(&mut details);
        let old = details.sequence("backup");
        let names = vec!["backup".to_owned()];
        let ids = [("backup".to_owned(), "test".to_owned())].into();
        let account = details.live_accounts(&names, &ids);
        details.request_with(true, |_| {
            Some(Roster::from_status(&[(
                "backup",
                r#"{"loggedIn":true,"email":"a@example.test"}"#,
            )]))
        });
        wait(&mut details);
        assert_eq!(details.sequence("backup"), old);
        assert_eq!(details.live_accounts(&names, &ids), account);
    }

    #[test]
    fn leaving_cancels_a_running_check_and_waits_for_it() {
        let mut details = Details::default();
        let finished = Arc::new(AtomicBool::new(false));
        let seen = finished.clone();
        details.request_with(false, move |cancelled| {
            while !cancelled.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(1));
            }
            seen.store(true, Ordering::Relaxed);
            None
        });
        drop(details);
        assert!(finished.load(Ordering::Relaxed));
    }
}
