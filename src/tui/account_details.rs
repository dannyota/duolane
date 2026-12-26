use crate::claude_accounts::profile_state::Roster;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

const REUSE: Duration = Duration::from_secs(300);

static SEQUENCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

pub(super) fn next_sequence() -> u64 {
    SEQUENCE.fetch_add(1, Ordering::Relaxed)
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum JobKind {
    All,
    #[cfg(unix)]
    Profile(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Pending {
    All,
    #[cfg(unix)]
    Profile(String),
}

struct Job {
    kind: JobKind,
    receiver: mpsc::Receiver<Option<Roster>>,
    sequence: u64,
    cancelled: Arc<AtomicBool>,
    handle: std::thread::JoinHandle<()>,
}

#[derive(Default)]
pub(super) struct Details {
    checked: Option<(Roster, Instant, u64)>,
    full_checked_at: Option<Instant>,
    #[cfg(unix)]
    account_sequences: std::collections::BTreeMap<String, u64>,
    job: Option<Job>,
    pending: Option<Pending>,
    #[cfg(all(test, unix))]
    use_real: bool,
}

impl Details {
    pub(super) fn request(&mut self, force: bool) {
        #[cfg(all(unix, not(test)))]
        self.request_with(force, crate::claude_accounts::monitor_details);
        #[cfg(all(unix, test))]
        if self.use_real {
            self.request_with(force, crate::claude_accounts::monitor_details);
        }
        #[cfg(not(unix))]
        let _ = force;
    }

    #[cfg(unix)]
    pub(super) fn request_profile(&mut self, name: &str, force: bool) -> bool {
        #[cfg(not(test))]
        {
            let target = name.to_owned();
            self.request_profile_with(name, force, move |cancelled| {
                crate::claude_accounts::monitor_profile_details(&target, cancelled)
            })
        }
        #[cfg(test)]
        if self.use_real {
            let target = name.to_owned();
            self.request_profile_with(name, force, move |cancelled| {
                crate::claude_accounts::monitor_profile_details(&target, cancelled)
            })
        } else {
            let _ = (name, force);
            false
        }
    }

    #[cfg(all(test, unix))]
    pub(super) fn use_real_runner(&mut self) {
        self.use_real = true;
    }

    pub(super) fn request_with(
        &mut self,
        force: bool,
        check: impl FnOnce(&AtomicBool) -> Option<Roster> + Send + 'static,
    ) {
        let fresh = self.full_checked_at.is_some_and(|at| at.elapsed() < REUSE);
        if let Some(job) = &self.job {
            if force || (!fresh && job.kind != JobKind::All) {
                self.pending = Some(Pending::All);
            }
            return;
        }
        if fresh && !force {
            return;
        }
        self.spawn_job(JobKind::All, check);
    }

    #[cfg(unix)]
    pub(super) fn request_profile_with(
        &mut self,
        name: &str,
        force: bool,
        check: impl FnOnce(&AtomicBool) -> Option<Roster> + Send + 'static,
    ) -> bool {
        if let Some(job) = &self.job {
            if self.pending == Some(Pending::All) {
                return false;
            }
            if force {
                self.pending = Some(Pending::Profile(name.to_owned()));
                return true;
            }
            if matches!(&job.kind, JobKind::Profile(running) if running != name) {
                self.pending = Some(Pending::Profile(name.to_owned()));
                return true;
            }
            return false;
        }
        self.spawn_job(JobKind::Profile(name.to_owned()), check)
    }

    fn spawn_job(
        &mut self,
        kind: JobKind,
        check: impl FnOnce(&AtomicBool) -> Option<Roster> + Send + 'static,
    ) -> bool {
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
                kind,
                receiver,
                sequence,
                cancelled,
                handle,
            });
            true
        } else {
            false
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
            let now = Instant::now();
            match job.kind {
                JobKind::All => {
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
                    self.checked = Some((roster, now, job.sequence));
                    self.full_checked_at = Some(now);
                }
                #[cfg(unix)]
                JobKind::Profile(target) => {
                    for name in roster.live_accounts().keys() {
                        self.account_sequences.insert(name.clone(), job.sequence);
                    }
                    let previous = self
                        .checked
                        .as_ref()
                        .map_or_else(Roster::default, |(previous, _, _)| previous.clone());
                    let mut update = roster;
                    update.retain_failed(&previous);
                    let mut merged = previous;
                    merged.merge_profile(&target, update);
                    self.checked = Some((merged, now, job.sequence));
                }
            }
        }
        match self.pending.take() {
            Some(Pending::All) => self.request(true),
            #[cfg(unix)]
            Some(Pending::Profile(name)) => {
                self.request_profile(&name, true);
            }
            None => {}
        }
    }

    pub(super) fn cancel(&mut self) {
        self.pending = None;
        if let Some(job) = self.job.take() {
            job.cancelled.store(true, Ordering::Relaxed);
            let _ = job.handle.join();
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
        let now = Instant::now();
        self.checked = Some((roster, now, next_sequence()));
        self.full_checked_at = Some(now);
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

    pub(super) fn recorded_login(
        &self,
        name: &str,
        identity: Option<&String>,
    ) -> Option<(String, bool)> {
        self.checked.as_ref()?.0.recorded_login(name, identity)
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
        self.cancel();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wait(details: &mut Details) {
        let deadline = std::time::Instant::now() + crate::test_watchdog::TEST_WATCHDOG;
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
        assert!(details.pending.is_none());
        details.request_with(true, |_| panic!("second check started during a check"));
        assert_eq!(details.pending, Some(Pending::All));
        release.send(()).unwrap();
        wait(&mut details);
        assert!(details.pending.is_none());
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

    #[cfg(unix)]
    #[test]
    fn an_organization_is_kept_only_for_the_same_email() {
        let mut details = Details::default();
        let names = vec!["backup".to_owned()];
        let ids = [("backup".to_owned(), "test".to_owned())].into();
        for (status, matched) in [
            (
                r#"{"loggedIn":true,"email":"a@x.test","orgId":"org"}"#,
                true,
            ),
            (r#"{"loggedIn":true,"email":"A@x.test"}"#, true),
            ("{}", true),
            (r#"{"loggedIn":true,"email":"a@x.test"}"#, true),
            (r#"{"loggedIn":true,"email":"b@x.test"}"#, false),
            (r#"{"loggedIn":true,"email":"a@x.test"}"#, false),
        ] {
            details.request_with(true, move |_| {
                Some(Roster::from_status(&[("backup", status)]))
            });
            wait(&mut details);
            let found = details.live_accounts(&names, &ids).unwrap();
            assert!(found.contains_key("backup") == matched, "{status}");
        }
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
