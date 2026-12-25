use std::fs::File;
use std::time::{Duration, Instant};

use anyhow::Result;

use super::super::records::{SwitchResult, SwitchStatus};
use super::{
    LockOutcome, RESULT, Registration, RequestFile, ResultFile, acquire_mailbox_lock,
    inspect_request_locked, inspect_result_locked,
};
use crate::account_store::store;

const ACCEPT_MIN_WAIT: Duration = Duration::from_millis(300);
const ACCEPT_MAX_WAIT: Duration = Duration::from_secs(1);
const ACCEPT_POLL: Duration = Duration::from_millis(25);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DeliveryOutcome<P> {
    Acknowledged(P),
    TimedOut,
    Aborted,
}

enum Cleanup {
    Withdraw,
    Remove,
    Defer,
    Leave,
}

#[derive(Debug, PartialEq, Eq)]
enum Withdrawal {
    Taken,
    Withdrawn,
    Blocked,
}

pub(super) struct Undelivered {
    aborted: bool,
    cleanup: Cleanup,
}

impl Undelivered {
    fn timed_out(cleanup: Cleanup) -> Self {
        Self {
            aborted: false,
            cleanup,
        }
    }

    fn aborted(cleanup: Cleanup) -> Self {
        Self {
            aborted: true,
            cleanup,
        }
    }
}

pub(super) fn publish_result_locked(
    dir: &File,
    bytes: &[u8],
    replace: impl FnOnce(&File, &str, &[u8]) -> Result<()>,
) -> bool {
    let published = replace(dir, RESULT, bytes).is_ok();
    if !published {
        let _ = store::private_remove(dir, RESULT);
    }
    published
}

impl Registration {
    pub(crate) fn accept_and_wait_delivery<P>(
        &mut self,
        request_id: &str,
        message: &str,
        preparation: P,
        abort: impl FnMut() -> bool,
    ) -> DeliveryOutcome<P> {
        self.accept_and_wait_delivery_with(
            request_id,
            message,
            preparation,
            ACCEPT_MIN_WAIT,
            ACCEPT_MAX_WAIT,
            ACCEPT_POLL,
            abort,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn accept_and_wait_delivery_with<P>(
        &mut self,
        request_id: &str,
        message: &str,
        preparation: P,
        min_wait: Duration,
        max_wait: Duration,
        poll: Duration,
        mut abort: impl FnMut() -> bool,
    ) -> DeliveryOutcome<P> {
        let waited = self.wait_delivery(request_id, message, min_wait, max_wait, poll, &mut abort);
        self.conclude_delivery(request_id, preparation, waited, &mut abort)
    }

    pub(super) fn conclude_delivery<P>(
        &mut self,
        request_id: &str,
        preparation: P,
        waited: Result<(), Undelivered>,
        abort: &mut impl FnMut() -> bool,
    ) -> DeliveryOutcome<P> {
        let Err(mut undelivered) = waited else {
            return DeliveryOutcome::Acknowledged(preparation);
        };
        if matches!(undelivered.cleanup, Cleanup::Withdraw) {
            undelivered.cleanup = match self.withdraw_result(request_id) {
                Withdrawal::Taken if !undelivered.aborted => {
                    if !abort() {
                        return DeliveryOutcome::Acknowledged(preparation);
                    }
                    undelivered.aborted = true;
                    Cleanup::Remove
                }
                Withdrawal::Taken | Withdrawal::Withdrawn => Cleanup::Remove,
                Withdrawal::Blocked => Cleanup::Defer,
            };
        }
        drop(preparation);
        match undelivered.cleanup {
            Cleanup::Withdraw | Cleanup::Remove => self.cleanup_attempt(request_id, || false),
            Cleanup::Defer => {
                self.active_id = None;
                self.finished_id = Some(request_id.to_owned());
            }
            Cleanup::Leave => self.active_id = None,
        }
        if undelivered.aborted {
            DeliveryOutcome::Aborted
        } else {
            DeliveryOutcome::TimedOut
        }
    }

    fn withdraw_result(&self, request_id: &str) -> Withdrawal {
        let Ok(LockOutcome::Acquired(_lock)) = acquire_mailbox_lock(&self.dir, None, || false)
        else {
            return Withdrawal::Blocked;
        };
        let requested = matches!(
            inspect_request_locked(&self.dir),
            RequestFile::Valid(req) if req.id == request_id
        );
        match inspect_result_locked(&self.dir) {
            ResultFile::Missing if requested => return Withdrawal::Taken,
            ResultFile::Valid(res)
                if res.id == request_id && store::private_remove(&self.dir, RESULT).is_err() =>
            {
                return Withdrawal::Blocked;
            }
            _ => {}
        }
        Withdrawal::Withdrawn
    }

    pub(super) fn wait_delivery(
        &mut self,
        request_id: &str,
        message: &str,
        min_wait: Duration,
        max_wait: Duration,
        poll: Duration,
        mut abort: impl FnMut() -> bool,
    ) -> Result<(), Undelivered> {
        let result = SwitchResult::new(request_id, SwitchStatus::Accepted, message);
        let Ok(bytes) = result.encode() else {
            return Err(Undelivered::timed_out(Cleanup::Remove));
        };
        let published_at = match acquire_mailbox_lock(&self.dir, None, &mut abort) {
            Ok(LockOutcome::Acquired(_lock)) => {
                let matches = matches!(
                    inspect_request_locked(&self.dir),
                    RequestFile::Valid(req) if req.id == request_id
                );
                if !matches {
                    return Err(Undelivered::timed_out(Cleanup::Leave));
                }
                if !publish_result_locked(&self.dir, &bytes, store::private_replace) {
                    return Err(Undelivered::timed_out(Cleanup::Remove));
                }
                Instant::now()
            }
            Ok(LockOutcome::Cancelled) => return Err(Undelivered::aborted(Cleanup::Remove)),
            Ok(LockOutcome::TimedOut) | Err(_) => {
                return Err(Undelivered::timed_out(Cleanup::Defer));
            }
        };
        let min_deadline = published_at + min_wait;
        let max_deadline = published_at + max_wait;
        let mut acknowledged = false;
        loop {
            if abort() {
                return Err(Undelivered::aborted(Cleanup::Withdraw));
            }
            if !acknowledged {
                match acquire_mailbox_lock(&self.dir, Some(max_deadline), &mut abort) {
                    Ok(LockOutcome::Acquired(_lock)) => {
                        let request_matches = matches!(
                            inspect_request_locked(&self.dir),
                            RequestFile::Valid(req) if req.id == request_id
                        );
                        if !request_matches {
                            return Err(Undelivered::timed_out(Cleanup::Withdraw));
                        }
                        match inspect_result_locked(&self.dir) {
                            ResultFile::Valid(res) if res.id == request_id => {}
                            ResultFile::Missing => {
                                acknowledged = true;
                            }
                            ResultFile::Valid(_) | ResultFile::Invalid | ResultFile::Unsafe(_) => {
                                return Err(Undelivered::timed_out(Cleanup::Withdraw));
                            }
                        }
                    }
                    Ok(LockOutcome::Cancelled) => {
                        return Err(Undelivered::aborted(Cleanup::Withdraw));
                    }
                    Ok(LockOutcome::TimedOut) | Err(_) => {
                        return Err(Undelivered::timed_out(Cleanup::Withdraw));
                    }
                }
            }
            let now = Instant::now();
            if acknowledged && now >= min_deadline {
                return Ok(());
            }
            if now >= max_deadline {
                if acknowledged {
                    return Ok(());
                }
                return Err(Undelivered::timed_out(Cleanup::Withdraw));
            }
            let target = if acknowledged {
                min_deadline
            } else {
                max_deadline
            };
            std::thread::sleep(target.saturating_duration_since(now).min(poll));
        }
    }
}
