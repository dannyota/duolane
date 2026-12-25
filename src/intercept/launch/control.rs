use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use rustix::fs::{AtFlags, Dir, FlockOperation, flock, statat, unlinkat};
use rustix::io::Errno;

use super::records::{MAX_CONTROL_FILE, MAX_SESSION, SwitchRequest, SwitchResult, SwitchStatus};
use super::{canonical_session, valid_id};
use crate::account_store::store;

const DIR: &str = "launches";
pub(super) const SESSION: &str = "session";
pub(super) const PROFILE: &str = "profile";
pub(super) const REQUEST: &str = "request";
pub(super) const RESULT: &str = "result";
pub(super) const LIVENESS_LOCK: &str = "liveness.lock";
const MAILBOX_LOCK: &str = "mailbox.lock";
const REGISTRATION_LOCK: &str = ".registration.lock";
pub(crate) const QUOTA_NOTICE: &str = "quota-notice";
pub(crate) const QUOTA_NOTICE_LOCK: &str = "quota-notice.lock";
const CONTROL_FILES: [&str; 8] = [
    SESSION,
    PROFILE,
    REQUEST,
    RESULT,
    MAILBOX_LOCK,
    LIVENESS_LOCK,
    QUOTA_NOTICE,
    QUOTA_NOTICE_LOCK,
];

const MAILBOX_WAIT: Duration = Duration::from_secs(1);
const MAILBOX_RETRY: Duration = Duration::from_millis(25);
const REGISTRATION_WAIT: Duration = Duration::from_secs(5);
const CLEANUP_WAIT: Duration = Duration::from_millis(500);
const ACCEPT_MIN_WAIT: Duration = Duration::from_millis(300);
const ACCEPT_MAX_WAIT: Duration = Duration::from_secs(1);
const ACCEPT_POLL: Duration = Duration::from_millis(25);
const MAX_SCAN_ENTRIES: usize = 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Liveness {
    Live,
    Dead,
    Unavailable,
}

#[derive(Debug)]
pub(super) enum LockOutcome {
    Acquired(File),
    Cancelled,
    TimedOut,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DeliveryOutcome<P> {
    Acknowledged(P),
    TimedOut,
    Aborted,
}

enum Cleanup {
    Remove,
    Defer,
    Leave,
}

struct Undelivered {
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

    fn aborted() -> Self {
        Self {
            aborted: true,
            cleanup: Cleanup::Remove,
        }
    }
}

pub(super) enum RequestFile {
    Missing,
    Unsafe,
    Invalid,
    Valid(SwitchRequest),
}

pub(super) enum ResultFile {
    Missing,
    Unsafe(anyhow::Error),
    Invalid,
    Valid(SwitchResult),
}

pub(super) fn open_launches_in(state_dir: &Path, create: bool) -> Result<Option<File>> {
    let Some(state) = store::checked_dir(state_dir, create)? else {
        return Ok(None);
    };
    store::checked_private_child(&state, DIR, create)
}

pub(super) fn open_launch_dir_in(state_dir: &Path, id: &str, create: bool) -> Result<Option<File>> {
    ensure!(valid_id(id), "invalid launch id");
    let Some(launches) = open_launches_in(state_dir, create)? else {
        return Ok(None);
    };
    store::checked_private_child(&launches, id, create)
}

pub(super) fn probe_liveness(dir: &File) -> Liveness {
    let file = match store::open_existing_private_readonly(dir, LIVENESS_LOCK) {
        Ok(Some(file)) => file,
        Ok(None) => return Liveness::Dead,
        Err(_) => return Liveness::Unavailable,
    };
    loop {
        match flock(&file, FlockOperation::NonBlockingLockShared) {
            Ok(()) => {
                drop(file);
                return Liveness::Dead;
            }
            Err(Errno::WOULDBLOCK) => return Liveness::Live,
            Err(Errno::INTR) => continue,
            Err(_) => return Liveness::Unavailable,
        }
    }
}

fn acquire_lock_bounded(
    dir: &File,
    name: &str,
    max_wait: Duration,
    enclosing_deadline: Option<Instant>,
    retry: Duration,
    mut stop: impl FnMut() -> bool,
) -> Result<LockOutcome> {
    let file = store::open_private_lock(dir, name)?;
    let now = Instant::now();
    let max_deadline = now + max_wait;
    let deadline = enclosing_deadline.map_or(max_deadline, |limit| limit.min(max_deadline));
    loop {
        if stop() {
            return Ok(LockOutcome::Cancelled);
        }
        match flock(&file, FlockOperation::NonBlockingLockExclusive) {
            Ok(()) => return Ok(LockOutcome::Acquired(file)),
            Err(Errno::INTR) => continue,
            Err(Errno::WOULDBLOCK) => {}
            Err(error) => return Err(error.into()),
        }
        let now = Instant::now();
        if now >= deadline {
            return Ok(LockOutcome::TimedOut);
        }
        std::thread::sleep(deadline.saturating_duration_since(now).min(retry));
    }
}

pub(super) fn acquire_mailbox_lock(
    dir: &File,
    enclosing_deadline: Option<Instant>,
    stop: impl FnMut() -> bool,
) -> Result<LockOutcome> {
    acquire_lock_bounded(
        dir,
        MAILBOX_LOCK,
        MAILBOX_WAIT,
        enclosing_deadline,
        MAILBOX_RETRY,
        stop,
    )
}

pub(super) fn read_session(dir: &File) -> Result<Option<String>> {
    let Some(bytes) = store::private_read(dir, SESSION, MAX_SESSION)? else {
        return Ok(None);
    };
    Ok(std::str::from_utf8(&bytes)
        .ok()
        .and_then(|text| canonical_session(text.trim())))
}

pub(super) fn read_profile(dir: &File) -> Result<Option<String>> {
    let Some(bytes) = store::private_read(dir, PROFILE, MAX_CONTROL_FILE)? else {
        return Ok(None);
    };
    let text = std::str::from_utf8(&bytes)
        .context("launch profile is not valid UTF-8")?
        .trim();
    ensure!(
        crate::claude_accounts::valid_profile_tag(text),
        "launch profile is invalid"
    );
    Ok(Some(text.to_owned()))
}

fn read_bounded_private(file: File, limit: u64) -> Result<Option<Vec<u8>>> {
    let mut data = Vec::new();
    file.take(limit.checked_add(1).context("invalid size limit")?)
        .read_to_end(&mut data)?;
    if data.len() as u64 > limit {
        return Ok(None);
    }
    Ok(Some(data))
}

pub(super) fn inspect_request_locked(dir: &File) -> RequestFile {
    let file = match store::open_existing_private_readonly(dir, REQUEST) {
        Ok(Some(file)) => file,
        Ok(None) => return RequestFile::Missing,
        Err(_) => return RequestFile::Unsafe,
    };
    match read_bounded_private(file, MAX_CONTROL_FILE) {
        Ok(Some(bytes)) => match SwitchRequest::decode(&bytes) {
            Ok(request) => RequestFile::Valid(request),
            Err(_) => RequestFile::Invalid,
        },
        Ok(None) => RequestFile::Invalid,
        Err(_) => RequestFile::Unsafe,
    }
}

pub(super) fn inspect_result_locked(dir: &File) -> ResultFile {
    let file = match store::open_existing_private_readonly(dir, RESULT) {
        Ok(Some(file)) => file,
        Ok(None) => return ResultFile::Missing,
        Err(error) => return ResultFile::Unsafe(error),
    };
    match read_bounded_private(file, MAX_CONTROL_FILE) {
        Ok(Some(bytes)) => match SwitchResult::decode(&bytes) {
            Ok(result) => ResultFile::Valid(result),
            Err(_) => ResultFile::Invalid,
        },
        Ok(None) => ResultFile::Invalid,
        Err(error) => ResultFile::Unsafe(error),
    }
}

pub(super) fn dir_entry_names(dir: &File) -> Result<Vec<String>> {
    let dup = dir.try_clone()?;
    let reader = Dir::read_from(&dup)?;
    let mut names = Vec::new();
    for entry in reader {
        let entry = entry?;
        if let Ok(name) = entry.file_name().to_str()
            && name != "."
            && name != ".."
        {
            names.push(name.to_owned());
            if names.len() >= MAX_SCAN_ENTRIES {
                break;
            }
        }
    }
    Ok(names)
}

fn remove_known_launch_files(dir: &File) {
    if let Ok(names) = dir_entry_names(dir) {
        for name in names {
            if CONTROL_FILES.contains(&name.as_str()) || name.starts_with(".duolane-") {
                let _ = store::private_remove(dir, &name);
            }
        }
    } else {
        for name in CONTROL_FILES {
            let _ = store::private_remove(dir, name);
        }
    }
}

fn stale_cleanup_locked(launches_dir: &File) {
    let Ok(names) = dir_entry_names(launches_dir) else {
        return;
    };
    for name in names {
        if !valid_id(&name) {
            continue;
        }
        let Ok(Some(entry_dir)) = store::checked_private_child(launches_dir, &name, false) else {
            continue;
        };
        if probe_liveness(&entry_dir) != Liveness::Dead {
            continue;
        }
        let liveness_guard = match store::open_existing_private_readonly(&entry_dir, LIVENESS_LOCK)
        {
            Ok(Some(file)) => match flock(&file, FlockOperation::NonBlockingLockExclusive) {
                Ok(()) => Some(file),
                Err(_) => continue,
            },
            Ok(None) => None,
            Err(_) => continue,
        };
        remove_known_launch_files(&entry_dir);
        let _ = unlinkat(launches_dir, name.as_str(), AtFlags::REMOVEDIR);
        drop(liveness_guard);
    }
}

fn cleanup_matching_locked(dir: &File, request_id: &str) -> bool {
    let mut cleaned = true;
    match inspect_request_locked(dir) {
        RequestFile::Valid(req) if req.id == request_id => {
            if store::private_remove(dir, REQUEST).is_err() {
                cleaned = false;
            }
        }
        RequestFile::Valid(_) | RequestFile::Missing | RequestFile::Invalid => {}
        RequestFile::Unsafe => {
            cleaned = false;
        }
    }
    match inspect_result_locked(dir) {
        ResultFile::Valid(res) if res.id == request_id => {
            if store::private_remove(dir, RESULT).is_err() {
                cleaned = false;
            }
        }
        ResultFile::Valid(_)
        | ResultFile::Missing
        | ResultFile::Invalid
        | ResultFile::Unsafe(_) => {}
    }
    cleaned
}

pub(crate) struct Registration {
    state_dir: PathBuf,
    id: String,
    dir: File,
    _liveness: File,
    active_id: Option<String>,
    finished_id: Option<String>,
}

impl Registration {
    pub(crate) fn create(id: &str, profile: &str) -> Result<Self> {
        Self::create_in(&crate::paths::state_dir(), id, profile)
    }

    pub(crate) fn create_in(state_dir: &Path, id: &str, profile: &str) -> Result<Self> {
        ensure!(valid_id(id), "invalid launch id");
        ensure!(
            crate::claude_accounts::valid_profile_tag(profile),
            "invalid profile name"
        );
        let launches_dir =
            open_launches_in(state_dir, true)?.context("launch directory unavailable")?;
        let reg_lock = match acquire_lock_bounded(
            &launches_dir,
            REGISTRATION_LOCK,
            REGISTRATION_WAIT,
            None,
            MAILBOX_RETRY,
            || false,
        )? {
            LockOutcome::Acquired(lock) => lock,
            LockOutcome::TimedOut | LockOutcome::Cancelled => {
                bail!("launch registration lock is busy")
            }
        };
        stale_cleanup_locked(&launches_dir);
        let dir = store::checked_private_child(&launches_dir, id, true)?
            .context("launch directory unavailable")?;
        let liveness = match acquire_lock_bounded(
            &dir,
            LIVENESS_LOCK,
            Duration::ZERO,
            None,
            MAILBOX_RETRY,
            || false,
        )? {
            LockOutcome::Acquired(lock) => lock,
            LockOutcome::TimedOut | LockOutcome::Cancelled => {
                bail!("launch liveness lock is busy")
            }
        };
        let _ = store::open_private_lock(&dir, MAILBOX_LOCK)?;
        for name in [SESSION, REQUEST, RESULT, QUOTA_NOTICE] {
            store::private_remove(&dir, name)?;
        }
        store::private_replace(&dir, PROFILE, profile.as_bytes())?;
        drop(reg_lock);
        Ok(Self {
            state_dir: state_dir.to_path_buf(),
            id: id.to_owned(),
            dir,
            _liveness: liveness,
            active_id: None,
            finished_id: None,
        })
    }

    pub(crate) fn session(&self) -> Option<String> {
        read_session(&self.dir).ok().flatten()
    }

    pub(crate) fn set_profile(&self, profile: &str) -> Result<()> {
        ensure!(
            crate::claude_accounts::valid_profile_tag(profile),
            "invalid profile name"
        );
        store::private_replace(&self.dir, PROFILE, profile.as_bytes())?;
        let _ = store::private_remove(&self.dir, QUOTA_NOTICE);
        Ok(())
    }

    pub(crate) fn poll_request(&mut self, stop: impl FnMut() -> bool) -> Option<SwitchRequest> {
        if self.finished_id.is_none()
            && matches!(
                statat(&self.dir, REQUEST, AtFlags::SYMLINK_NOFOLLOW),
                Err(Errno::NOENT)
            )
        {
            return None;
        }
        let Ok(LockOutcome::Acquired(_lock)) = acquire_mailbox_lock(&self.dir, None, stop) else {
            return None;
        };
        if let Some(old_id) = self.finished_id.take()
            && !cleanup_matching_locked(&self.dir, &old_id)
        {
            self.finished_id = Some(old_id);
        }
        if self.active_id.is_some() {
            return None;
        }
        match inspect_request_locked(&self.dir) {
            RequestFile::Missing | RequestFile::Unsafe => None,
            RequestFile::Invalid => {
                let _ = store::private_remove(&self.dir, REQUEST);
                None
            }
            RequestFile::Valid(request) => {
                if self.finished_id.as_deref() == Some(request.id.as_str()) {
                    return None;
                }
                self.active_id = Some(request.id.clone());
                Some(request)
            }
        }
    }

    pub(crate) fn refuse_request(
        &mut self,
        request_id: &str,
        message: &str,
        stop: impl FnMut() -> bool,
    ) {
        let result = SwitchResult::new(request_id, SwitchStatus::Refused, message);
        let Ok(bytes) = result.encode() else {
            self.cleanup_attempt(request_id, stop);
            return;
        };
        let cleaned = match acquire_mailbox_lock(&self.dir, None, stop) {
            Ok(LockOutcome::Acquired(_lock)) => match inspect_request_locked(&self.dir) {
                RequestFile::Valid(req) if req.id == request_id => {
                    let _ = store::private_replace(&self.dir, RESULT, &bytes);
                    store::private_remove(&self.dir, REQUEST).is_ok()
                }
                RequestFile::Valid(_) | RequestFile::Missing | RequestFile::Invalid => true,
                RequestFile::Unsafe => false,
            },
            _ => false,
        };
        self.active_id = None;
        if !cleaned {
            self.finished_id = Some(request_id.to_owned());
        }
    }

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
        abort: impl FnMut() -> bool,
    ) -> DeliveryOutcome<P> {
        let Err(undelivered) =
            self.wait_delivery(request_id, message, min_wait, max_wait, poll, abort)
        else {
            return DeliveryOutcome::Acknowledged(preparation);
        };
        drop(preparation);
        match undelivered.cleanup {
            Cleanup::Remove => self.cleanup_attempt(request_id, || false),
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

    fn wait_delivery(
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
                if store::private_replace(&self.dir, RESULT, &bytes).is_err() {
                    return Err(Undelivered::timed_out(Cleanup::Remove));
                }
                Instant::now()
            }
            Ok(LockOutcome::Cancelled) => return Err(Undelivered::aborted()),
            Ok(LockOutcome::TimedOut) | Err(_) => {
                return Err(Undelivered::timed_out(Cleanup::Defer));
            }
        };
        let min_deadline = published_at + min_wait;
        let max_deadline = published_at + max_wait;
        let mut acknowledged = false;
        loop {
            if abort() {
                return Err(Undelivered::aborted());
            }
            if !acknowledged {
                match acquire_mailbox_lock(&self.dir, Some(max_deadline), &mut abort) {
                    Ok(LockOutcome::Acquired(_lock)) => {
                        let request_matches = matches!(
                            inspect_request_locked(&self.dir),
                            RequestFile::Valid(req) if req.id == request_id
                        );
                        if !request_matches {
                            return Err(Undelivered::timed_out(Cleanup::Remove));
                        }
                        match inspect_result_locked(&self.dir) {
                            ResultFile::Valid(res) if res.id == request_id => {}
                            ResultFile::Missing => {
                                acknowledged = true;
                            }
                            ResultFile::Valid(_) | ResultFile::Invalid | ResultFile::Unsafe(_) => {
                                return Err(Undelivered::timed_out(Cleanup::Remove));
                            }
                        }
                    }
                    Ok(LockOutcome::Cancelled) => return Err(Undelivered::aborted()),
                    Ok(LockOutcome::TimedOut) | Err(_) => {
                        return Err(Undelivered::timed_out(Cleanup::Remove));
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
                return Err(Undelivered::timed_out(Cleanup::Remove));
            }
            let target = if acknowledged {
                min_deadline
            } else {
                max_deadline
            };
            std::thread::sleep(target.saturating_duration_since(now).min(poll));
        }
    }

    pub(crate) fn release_reservation(&mut self, request_id: &str, stop: impl FnMut() -> bool) {
        self.cleanup_attempt(request_id, stop);
    }

    fn cleanup_attempt(&mut self, request_id: &str, stop: impl FnMut() -> bool) {
        let cleaned = match acquire_mailbox_lock(&self.dir, None, stop) {
            Ok(LockOutcome::Acquired(_lock)) => cleanup_matching_locked(&self.dir, request_id),
            _ => false,
        };
        self.active_id = None;
        if !cleaned {
            self.finished_id = Some(request_id.to_owned());
        }
    }
}

#[cfg(test)]
pub(crate) fn test_read_request_in(
    state_dir: &Path,
    launch_id: &str,
) -> Result<Option<SwitchRequest>> {
    let Some(dir) = open_launch_dir_in(state_dir, launch_id, false)? else {
        return Ok(None);
    };
    let LockOutcome::Acquired(_lock) = acquire_mailbox_lock(&dir, None, || false)? else {
        bail!("mailbox lock unavailable");
    };
    Ok(match inspect_request_locked(&dir) {
        RequestFile::Valid(req) => Some(req),
        _ => None,
    })
}

#[cfg(test)]
pub(crate) fn test_publish_result_in(
    state_dir: &Path,
    launch_id: &str,
    request_id: &str,
    status: SwitchStatus,
    message: &str,
) -> Result<()> {
    let dir = open_launch_dir_in(state_dir, launch_id, false)?.context("launch dir missing")?;
    let LockOutcome::Acquired(_lock) = acquire_mailbox_lock(&dir, None, || false)? else {
        bail!("mailbox lock unavailable");
    };
    let bytes = SwitchResult::new(request_id, status, message).encode()?;
    store::private_replace(&dir, RESULT, &bytes)
}

impl Drop for Registration {
    fn drop(&mut self) {
        let launches = open_launches_in(&self.state_dir, false).ok().flatten();
        let reg_lock = launches.as_ref().and_then(|parent| {
            match acquire_lock_bounded(
                parent,
                REGISTRATION_LOCK,
                CLEANUP_WAIT,
                None,
                MAILBOX_RETRY,
                || false,
            ) {
                Ok(LockOutcome::Acquired(lock)) => Some(lock),
                _ => None,
            }
        });
        remove_known_launch_files(&self.dir);
        if let Some(parent) = launches.as_ref() {
            let _ = unlinkat(parent, self.id.as_str(), AtFlags::REMOVEDIR);
        }
        drop(reg_lock);
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::path::Path;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::super::client::{WaitOutcome, publish_request_in, wait_for_result_in};
    use super::*;

    fn set_private(path: &Path, mode: u32) {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    }

    fn write_private(path: &Path, data: &[u8]) {
        std::fs::write(path, data).unwrap();
        set_private(path, 0o600);
    }

    fn temp_state() -> (tempfile::TempDir, PathBuf) {
        let root = tempfile::tempdir().unwrap();
        let state = root.path().join("state");
        std::fs::create_dir(&state).unwrap();
        set_private(&state, 0o700);
        (root, state)
    }

    #[test]
    fn stale_cleanup_removes_dead_launches_and_preserves_live_and_unsafe() {
        let (_root, state) = temp_state();
        let live_id = "0123456789abcdef0123456789abcdef";
        let dead_id = "1123456789abcdef0123456789abcdef";
        let loose_id = "2123456789abcdef0123456789abcdef";
        let link_id = "3123456789abcdef0123456789abcdef";
        let next_id = "4123456789abcdef0123456789abcdef";

        let live = Registration::create_in(&state, live_id, "default").unwrap();
        let launches = state.join("launches");
        write_private(&launches.join(live_id).join(QUOTA_NOTICE), b"{}");
        write_private(&launches.join(live_id).join(QUOTA_NOTICE_LOCK), b"");

        let dead_dir = launches.join(dead_id);
        std::fs::create_dir(&dead_dir).unwrap();
        set_private(&dead_dir, 0o700);
        write_private(&dead_dir.join(LIVENESS_LOCK), b"");
        write_private(&dead_dir.join(PROFILE), b"backup");
        write_private(&dead_dir.join("quota-notice"), b"{}");
        write_private(&dead_dir.join("quota-notice.lock"), b"");
        write_private(&dead_dir.join(".duolane-leftover"), b"tmp");

        let loose_dir = launches.join(loose_id);
        std::fs::create_dir(&loose_dir).unwrap();
        set_private(&loose_dir, 0o755);

        symlink(&dead_dir, launches.join(link_id)).unwrap();

        let next = Registration::create_in(&state, next_id, "backup").unwrap();
        assert!(!dead_dir.exists());
        assert!(launches.join(live_id).is_dir());
        assert!(launches.join(next_id).is_dir());
        assert!(loose_dir.is_dir());
        assert_eq!(
            std::fs::metadata(&loose_dir).unwrap().permissions().mode() & 0o777,
            0o755
        );
        assert!(std::fs::symlink_metadata(launches.join(link_id)).is_ok());

        drop(next);
        drop(live);
        assert!(!launches.join(live_id).exists());
        assert!(!launches.join(next_id).exists());
    }

    #[test]
    fn shared_liveness_probes_do_not_make_dead_launch_appear_live() {
        let (root, state) = temp_state();
        let live_id = "0123456789abcdef0123456789abcdef";
        let dead_id = "1123456789abcdef0123456789abcdef";
        let unsafe_id = "2123456789abcdef0123456789abcdef";

        let live = Registration::create_in(&state, live_id, "default").unwrap();
        let live_dir = open_launch_dir_in(&state, live_id, false).unwrap().unwrap();
        assert_eq!(probe_liveness(&live_dir), Liveness::Live);

        let dead_path = state.join("launches").join(dead_id);
        std::fs::create_dir(&dead_path).unwrap();
        set_private(&dead_path, 0o700);
        write_private(&dead_path.join(LIVENESS_LOCK), b"");
        let dead_dir = open_launch_dir_in(&state, dead_id, false).unwrap().unwrap();
        let held_shared = store::open_existing_private_readonly(&dead_dir, LIVENESS_LOCK)
            .unwrap()
            .unwrap();
        flock(&held_shared, FlockOperation::NonBlockingLockShared).unwrap();
        assert_eq!(probe_liveness(&dead_dir), Liveness::Dead);
        drop(held_shared);

        let unsafe_path = state.join("launches").join(unsafe_id);
        std::fs::create_dir(&unsafe_path).unwrap();
        set_private(&unsafe_path, 0o700);
        let decoy = root.path().join("decoy");
        write_private(&decoy, b"");
        symlink(&decoy, unsafe_path.join(LIVENESS_LOCK)).unwrap();
        let unsafe_dir = open_launch_dir_in(&state, unsafe_id, false)
            .unwrap()
            .unwrap();
        assert_eq!(probe_liveness(&unsafe_dir), Liveness::Unavailable);

        drop(live);
    }

    #[test]
    fn malformed_and_oversized_regular_requests_are_cleaned_while_unsafe_files_stay() {
        let (root, state) = temp_state();
        let id = "0123456789abcdef0123456789abcdef";
        let mut reg = Registration::create_in(&state, id, "default").unwrap();
        let dir = state.join("launches").join(id);

        write_private(&dir.join(REQUEST), b"{not-json");
        assert!(reg.poll_request(|| false).is_none());
        assert!(!dir.join(REQUEST).exists());

        let big = vec![b' '; MAX_CONTROL_FILE as usize + 10];
        write_private(&dir.join(REQUEST), &big);
        assert!(reg.poll_request(|| false).is_none());
        assert!(!dir.join(REQUEST).exists());

        let decoy = root.path().join("decoy");
        write_private(&decoy, b"keep");
        symlink(&decoy, dir.join(REQUEST)).unwrap();
        assert!(reg.poll_request(|| false).is_none());
        assert!(std::fs::symlink_metadata(dir.join(REQUEST)).is_ok());
        std::fs::remove_file(dir.join(REQUEST)).unwrap();

        std::fs::write(dir.join(REQUEST), b"{bad").unwrap();
        set_private(&dir.join(REQUEST), 0o644);
        assert!(reg.poll_request(|| false).is_none());
        assert!(dir.join(REQUEST).exists());
        set_private(&dir.join(REQUEST), 0o600);
    }

    #[test]
    fn acceptance_delivery_requires_ack_expires_cleanly_and_aborts_on_shutdown() {
        let (_root, state) = temp_state();
        let id = "0123456789abcdef0123456789abcdef";
        let mut reg = Registration::create_in(&state, id, "default").unwrap();
        let dir = state.join("launches").join(id);

        let req_id = publish_request_in(&state, id, "backup", None, None, None, || false).unwrap();
        let req = reg.poll_request(|| false).unwrap();
        assert_eq!(req.id, req_id);
        let outcome = reg.accept_and_wait_delivery_with(
            &req.id,
            "Switching",
            (),
            Duration::from_millis(20),
            Duration::from_millis(80),
            Duration::from_millis(10),
            || false,
        );
        assert_eq!(outcome, DeliveryOutcome::TimedOut);
        assert!(!dir.join(REQUEST).exists());
        assert!(!dir.join(RESULT).exists());

        let _req_id = publish_request_in(&state, id, "backup", None, None, None, || false).unwrap();
        let req = reg.poll_request(|| false).unwrap();
        let aborted = Arc::new(AtomicBool::new(false));
        let trigger = aborted.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            trigger.store(true, Ordering::Release);
        });
        let outcome = reg.accept_and_wait_delivery_with(
            &req.id,
            "Switching",
            (),
            Duration::from_millis(200),
            Duration::from_millis(400),
            Duration::from_millis(10),
            || aborted.load(Ordering::Acquire),
        );
        assert_eq!(outcome, DeliveryOutcome::Aborted);
        assert!(!dir.join(REQUEST).exists());
        assert!(!dir.join(RESULT).exists());

        let req_id = publish_request_in(&state, id, "backup", None, None, None, || false).unwrap();
        let req = reg.poll_request(|| false).unwrap();
        let req_id_ack = req_id.clone();
        let state_ack = state.clone();
        let ack_thread = std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(2);
            wait_for_result_in(&state_ack, id, &req_id_ack, deadline, || false).unwrap()
        });
        let started = Instant::now();
        let outcome = reg.accept_and_wait_delivery_with(
            &req.id,
            "Switching",
            (),
            Duration::from_millis(80),
            Duration::from_millis(500),
            Duration::from_millis(10),
            || false,
        );
        assert_eq!(outcome, DeliveryOutcome::Acknowledged(()));
        assert!(started.elapsed() >= Duration::from_millis(75));
        assert!(dir.join(REQUEST).exists());
        assert!(matches!(
            ack_thread.join().unwrap(),
            WaitOutcome::Answered(res) if res.id == req_id && res.status == SwitchStatus::Accepted
        ));
        reg.release_reservation(&req.id, || false);
        assert!(!dir.join(REQUEST).exists());
    }

    #[test]
    fn an_abandoned_delivery_releases_the_preparation_before_removing_the_reservation() {
        struct Preparation<'a> {
            dir: &'a Path,
            seen: &'a std::cell::Cell<Option<bool>>,
        }
        impl Drop for Preparation<'_> {
            fn drop(&mut self) {
                self.seen.set(Some(self.dir.join(REQUEST).exists()));
            }
        }

        let (_root, state) = temp_state();
        let id = "0123456789abcdef0123456789abcdef";
        let mut reg = Registration::create_in(&state, id, "default").unwrap();
        let dir = state.join("launches").join(id);

        for (abort, expected) in [(false, "timed out"), (true, "aborted")] {
            publish_request_in(&state, id, "backup", None, None, None, || false).unwrap();
            let req = reg.poll_request(|| false).unwrap();
            let seen = std::cell::Cell::new(None);
            let preparation = Preparation {
                dir: &dir,
                seen: &seen,
            };
            let outcome = reg.accept_and_wait_delivery_with(
                &req.id,
                "Switching",
                preparation,
                Duration::ZERO,
                Duration::ZERO,
                Duration::from_millis(10),
                || abort,
            );
            let outcome = match outcome {
                DeliveryOutcome::Acknowledged(_) => "acknowledged",
                DeliveryOutcome::TimedOut => "timed out",
                DeliveryOutcome::Aborted => "aborted",
            };
            assert_eq!(outcome, expected);
            assert_eq!(seen.get(), Some(true), "{expected}");
            assert!(!dir.join(REQUEST).exists());
        }
    }

    #[test]
    fn mailbox_lock_waits_are_bounded_cancellable_and_defer_cleanup_via_finished_id() {
        let (_root, state) = temp_state();
        let id = "0123456789abcdef0123456789abcdef";
        let mut reg = Registration::create_in(&state, id, "default").unwrap();
        let dir_handle = open_launch_dir_in(&state, id, false).unwrap().unwrap();
        let dir = state.join("launches").join(id);

        let req_id = publish_request_in(&state, id, "backup", None, None, None, || false).unwrap();
        let req = reg.poll_request(|| false).unwrap();
        assert_eq!(req.id, req_id);

        let held = match acquire_mailbox_lock(&dir_handle, None, || false).unwrap() {
            LockOutcome::Acquired(lock) => lock,
            other => panic!("expected lock, got {other:?}"),
        };

        let cancelled = Arc::new(AtomicBool::new(false));
        let trigger = cancelled.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            trigger.store(true, Ordering::Release);
        });
        assert!(matches!(
            acquire_mailbox_lock(&dir_handle, None, || cancelled.load(Ordering::Acquire)).unwrap(),
            LockOutcome::Cancelled
        ));

        let short = Instant::now() + Duration::from_millis(40);
        assert!(matches!(
            acquire_mailbox_lock(&dir_handle, Some(short), || false).unwrap(),
            LockOutcome::TimedOut
        ));

        reg.refuse_request(&req.id, "refused", || true);
        assert!(dir.join(REQUEST).exists());

        drop(held);
        assert!(reg.poll_request(|| false).is_none());
        assert!(!dir.join(REQUEST).exists());
    }

    #[test]
    fn delivery_cancels_on_unsafe_corrupted_mismatched_result_or_missing_request() {
        let (_root, state) = temp_state();
        let id = "0123456789abcdef0123456789abcdef";
        let mut reg = Registration::create_in(&state, id, "default").unwrap();
        let dir = state.join("launches").join(id);

        type TamperFn = Box<dyn FnOnce(&Path, &File) + Send>;
        let tamper_during_delivery = |reg: &mut Registration, tamper: TamperFn| {
            let req_id =
                publish_request_in(&state, id, "backup", None, None, None, || false).unwrap();
            let req = reg.poll_request(|| false).unwrap();
            assert_eq!(req.id, req_id);
            let dir_clone = dir.clone();
            let state_clone = state.clone();
            let worker = std::thread::spawn(move || {
                let deadline = Instant::now() + Duration::from_secs(2);
                let handle = open_launch_dir_in(&state_clone, id, false)
                    .unwrap()
                    .unwrap();
                loop {
                    let LockOutcome::Acquired(_lock) =
                        acquire_mailbox_lock(&handle, Some(deadline), || false).unwrap()
                    else {
                        panic!("mailbox lock timed out");
                    };
                    if matches!(
                        inspect_result_locked(&handle),
                        ResultFile::Valid(res) if res.id == req_id
                    ) {
                        tamper(&dir_clone, &handle);
                        return;
                    }
                    drop(_lock);
                    assert!(Instant::now() < deadline);
                    std::thread::sleep(Duration::from_millis(5));
                }
            });
            let outcome = reg.accept_and_wait_delivery_with(
                &req.id,
                "Switching",
                (),
                Duration::from_millis(30),
                Duration::from_millis(500),
                Duration::from_millis(10),
                || false,
            );
            worker.join().unwrap();
            outcome
        };

        let outcome = tamper_during_delivery(
            &mut reg,
            Box::new(|dir, _| set_private(&dir.join(RESULT), 0o644)),
        );
        assert_eq!(outcome, DeliveryOutcome::TimedOut);
        assert!(!dir.join(REQUEST).exists());
        set_private(&dir.join(RESULT), 0o600);
        std::fs::remove_file(dir.join(RESULT)).unwrap();

        let outcome = tamper_during_delivery(
            &mut reg,
            Box::new(|_, handle| {
                store::private_replace(handle, RESULT, b"{bad").unwrap();
            }),
        );
        assert_eq!(outcome, DeliveryOutcome::TimedOut);
        assert!(!dir.join(REQUEST).exists());
        let _ = std::fs::remove_file(dir.join(RESULT));

        let outcome = tamper_during_delivery(
            &mut reg,
            Box::new(|_, handle| {
                let other = SwitchResult::new(
                    "ffffffffffffffffffffffffffffffff",
                    SwitchStatus::Accepted,
                    "other",
                )
                .encode()
                .unwrap();
                store::private_replace(handle, RESULT, &other).unwrap();
            }),
        );
        assert_eq!(outcome, DeliveryOutcome::TimedOut);
        assert!(!dir.join(REQUEST).exists());
        let _ = std::fs::remove_file(dir.join(RESULT));

        let outcome = tamper_during_delivery(
            &mut reg,
            Box::new(|_, handle| {
                store::private_remove(handle, REQUEST).unwrap();
                store::private_remove(handle, RESULT).unwrap();
            }),
        );
        assert_eq!(outcome, DeliveryOutcome::TimedOut);
    }

    #[test]
    fn failed_request_removal_keeps_finished_id_and_never_reprocesses_request() {
        let (_root, state) = temp_state();
        let id = "0123456789abcdef0123456789abcdef";
        let mut reg = Registration::create_in(&state, id, "default").unwrap();
        let dir = state.join("launches").join(id);

        let first_id =
            publish_request_in(&state, id, "backup", None, None, None, || false).unwrap();
        let req = reg.poll_request(|| false).unwrap();
        assert_eq!(req.id, first_id);

        set_private(&dir, 0o500);
        reg.refuse_request(&req.id, "refused", || false);
        assert!(dir.join(REQUEST).exists());
        assert!(reg.poll_request(|| false).is_none());
        assert!(dir.join(REQUEST).exists());

        set_private(&dir, 0o700);
        assert!(reg.poll_request(|| false).is_none());
        assert!(!dir.join(REQUEST).exists());

        let second_id =
            publish_request_in(&state, id, "backup", None, None, None, || false).unwrap();
        let req = reg.poll_request(|| false).unwrap();
        assert_eq!(req.id, second_id);

        set_private(&dir, 0o500);
        reg.release_reservation(&req.id, || false);
        assert!(dir.join(REQUEST).exists());
        assert!(reg.poll_request(|| false).is_none());

        set_private(&dir, 0o700);
        assert!(reg.poll_request(|| false).is_none());
        assert!(!dir.join(REQUEST).exists());
    }

    #[test]
    fn set_profile_removes_quota_notice_and_never_fails_because_of_it() {
        let (root, state) = temp_state();
        let id = "0123456789abcdef0123456789abcdef";
        let reg = Registration::create_in(&state, id, "default").unwrap();
        let dir = state.join("launches").join(id);

        write_private(&dir.join(QUOTA_NOTICE), b"{}");
        reg.set_profile("backup").unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.join(PROFILE)).unwrap(),
            "backup"
        );
        assert!(!dir.join(QUOTA_NOTICE).exists());

        reg.set_profile("default").unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.join(PROFILE)).unwrap(),
            "default"
        );

        let decoy = root.path().join("decoy");
        write_private(&decoy, b"keep");
        symlink(&decoy, dir.join(QUOTA_NOTICE)).unwrap();
        reg.set_profile("backup").unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.join(PROFILE)).unwrap(),
            "backup"
        );
        assert_eq!(std::fs::read(&decoy).unwrap(), b"keep");
    }
}
