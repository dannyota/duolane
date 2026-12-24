use super::{
    review_preflight::{self, Site},
    review_profile::ReviewProfile,
    session::spawn_resolver_job,
    task::Task,
};
use anyhow::{Result, anyhow};
use serde_json::json;
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::sync::oneshot;

const JOB_TIMEOUT: Duration = Duration::from_secs(5);

#[cfg(test)]
type VerifyGate = (oneshot::Sender<()>, oneshot::Receiver<()>);
#[cfg(test)]
pub(in crate::agy) static VERIFY_GATE: Mutex<Option<VerifyGate>> = Mutex::new(None);

fn unavailable() -> anyhow::Error {
    anyhow!("review policy unavailable")
}

pub(super) struct ReviewLaunch {
    profile: Option<Arc<ReviewProfile>>,
    site: Site,
    task: Option<Arc<Task>>,
}

impl ReviewLaunch {
    pub(super) fn begin(
        home: Option<PathBuf>,
        site: Site,
        task: Option<Arc<Task>>,
    ) -> Result<oneshot::Receiver<Result<Self>>> {
        let home = home.ok_or_else(unavailable)?;
        spawn_resolver_job(move || {
            let profile = ReviewProfile::create(&home)?;
            Ok(Self {
                profile: Some(Arc::new(profile)),
                site,
                task,
            })
        })
        .ok_or_else(unavailable)
    }

    fn profile(&self) -> Result<&Arc<ReviewProfile>> {
        self.profile.as_ref().ok_or_else(unavailable)
    }

    pub(super) fn home(&self) -> Result<&Path> {
        Ok(self.profile()?.home())
    }

    pub(super) fn name(&self) -> Result<&str> {
        Ok(self.profile()?.name())
    }

    pub(super) fn verify(&self) -> Result<()> {
        Ok(self.profile()?.verify()?)
    }

    pub(super) async fn verify_bounded(&self) -> Result<()> {
        #[cfg(test)]
        {
            let gate = VERIFY_GATE.lock().unwrap().take();
            if let Some((entered, release)) = gate {
                let _ = entered.send(());
                let _ = release.await;
            }
        }
        review_preflight::check_bounded(&self.site).await?;
        let profile = self.profile()?.clone();
        let job = spawn_resolver_job(move || profile.verify()).ok_or_else(unavailable)?;
        match tokio::time::timeout(JOB_TIMEOUT, job).await {
            Ok(Ok(Ok(()))) => Ok(()),
            _ => Err(unavailable()),
        }
    }

    pub(super) async fn finish(self) -> bool {
        let cell = Arc::new(Mutex::new(Some(self)));
        let worker = cell.clone();
        let job = spawn_resolver_job(move || {
            let launch = worker.lock().unwrap_or_else(|e| e.into_inner()).take();
            launch.is_none_or(|mut launch| launch.close())
        });
        match job {
            Some(job) => matches!(tokio::time::timeout(JOB_TIMEOUT, job).await, Ok(Ok(true))),
            None => {
                let launch = cell.lock().unwrap_or_else(|e| e.into_inner()).take();
                if let Some(mut launch) = launch {
                    launch.profile.take();
                    launch.record_failure();
                }
                false
            }
        }
    }

    fn close(&mut self) -> bool {
        let Some(profile) = self.profile.take() else {
            return true;
        };
        let cleaned = Arc::try_unwrap(profile)
            .ok()
            .is_some_and(|profile| profile.cleanup().is_ok());
        if !cleaned {
            self.record_failure();
        }
        cleaned
    }

    fn record_failure(&self) {
        if let Some(task) = &self.task {
            task.append_event_at("review_profile_cleanup_failed", json!({}), Instant::now());
        }
    }
}

#[cfg(test)]
#[path = "review_launch_tests.rs"]
pub(in crate::agy) mod tests;

impl Drop for ReviewLaunch {
    fn drop(&mut self) {
        self.close();
    }
}
