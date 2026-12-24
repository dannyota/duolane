use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use rustix::fs::{AtFlags, statat};
use rustix::io::Errno;

use super::control::{
    Liveness, LockOutcome, REQUEST, RESULT, RequestFile, ResultFile, acquire_mailbox_lock,
    dir_entry_names, inspect_request_locked, inspect_result_locked, open_launch_dir_in,
    open_launches_in, probe_liveness, read_profile, read_session,
};
use super::records::{SwitchRequest, SwitchResult, SwitchStatus};
use super::{VARIABLE, canonical_session, new_id, valid_id};
use crate::claude_accounts::store;

const REQUESTER_WAIT: Duration = Duration::from_secs(10);
const REQUESTER_POLL: Duration = Duration::from_millis(25);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum WaitOutcome {
    Answered(SwitchResult),
    SessionEnded,
    Unavailable,
    TimedOut,
    Cancelled,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LiveLaunch {
    pub(crate) id: String,
    pub(crate) profile: Option<String>,
}

pub(crate) struct LiveProfile {
    pub(crate) dir: std::fs::File,
    pub(crate) name: String,
}

pub(crate) fn publish_request_in(
    state_dir: &Path,
    launch_id: &str,
    target: &str,
    session: Option<String>,
    identity: Option<String>,
    enclosing_deadline: Option<Instant>,
    stop: impl FnMut() -> bool,
) -> Result<String> {
    let request_id = new_id();
    let request = SwitchRequest::new(request_id.clone(), target.to_owned(), session, identity)?;
    let bytes = request.encode()?;
    let dir = open_launch_dir_in(state_dir, launch_id, false)?
        .context("this session no longer accepts a switch")?;
    let _lock = match acquire_mailbox_lock(&dir, enclosing_deadline, stop)? {
        LockOutcome::Acquired(lock) => lock,
        LockOutcome::Cancelled => bail!("switch cancelled"),
        LockOutcome::TimedOut => bail!("switch control channel timed out"),
    };
    match probe_liveness(&dir) {
        Liveness::Live => {}
        Liveness::Dead => bail!("this session is no longer running"),
        Liveness::Unavailable => bail!("this session is unavailable"),
    }
    match statat(&dir, REQUEST, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(_) => bail!("a switch is already in progress for this session"),
        Err(Errno::NOENT) => {}
        Err(error) => return Err(error.into()),
    }
    store::private_remove(&dir, RESULT)?;
    store::private_create(&dir, REQUEST, &bytes).map_err(|error| {
        if error
            .downcast_ref::<Errno>()
            .is_some_and(|errno| *errno == Errno::EXIST)
        {
            anyhow::anyhow!("a switch is already in progress for this session")
        } else {
            error
        }
    })?;
    Ok(request_id)
}

pub(super) fn poll_result_once_in(
    state_dir: &Path,
    launch_id: &str,
    request_id: &str,
    enclosing_deadline: Option<Instant>,
    stop: impl FnMut() -> bool,
) -> Result<Option<WaitOutcome>> {
    ensure!(valid_id(request_id), "invalid request id");
    let Some(dir) = open_launch_dir_in(state_dir, launch_id, false)? else {
        return Ok(Some(WaitOutcome::SessionEnded));
    };
    match probe_liveness(&dir) {
        Liveness::Live => {}
        Liveness::Dead => return Ok(Some(WaitOutcome::SessionEnded)),
        Liveness::Unavailable => bail!("this session is unavailable"),
    }
    let _lock = match acquire_mailbox_lock(&dir, enclosing_deadline, stop)? {
        LockOutcome::Acquired(lock) => lock,
        LockOutcome::Cancelled => return Ok(Some(WaitOutcome::Cancelled)),
        LockOutcome::TimedOut => {
            if enclosing_deadline.is_some_and(|limit| Instant::now() >= limit) {
                return Ok(Some(WaitOutcome::TimedOut));
            }
            bail!("switch control channel timed out");
        }
    };
    match inspect_result_locked(&dir) {
        ResultFile::Valid(result) if result.id == request_id => {
            store::private_remove(&dir, RESULT)?;
            return Ok(Some(WaitOutcome::Answered(result)));
        }
        ResultFile::Unsafe(error) => return Err(error),
        ResultFile::Valid(_) | ResultFile::Invalid | ResultFile::Missing => {}
    }
    match inspect_request_locked(&dir) {
        RequestFile::Valid(req) if req.id == request_id => Ok(None),
        RequestFile::Unsafe => bail!("launch request file is unsafe"),
        RequestFile::Valid(_) | RequestFile::Invalid | RequestFile::Missing => {
            Ok(Some(WaitOutcome::Unavailable))
        }
    }
}

pub(crate) fn wait_for_result_in(
    state_dir: &Path,
    launch_id: &str,
    request_id: &str,
    deadline: Instant,
    mut stop: impl FnMut() -> bool,
) -> Result<WaitOutcome> {
    loop {
        if stop() {
            return Ok(WaitOutcome::Cancelled);
        }
        if let Some(outcome) =
            poll_result_once_in(state_dir, launch_id, request_id, Some(deadline), &mut stop)?
        {
            return Ok(outcome);
        }
        let now = Instant::now();
        if now >= deadline {
            return Ok(WaitOutcome::TimedOut);
        }
        std::thread::sleep(deadline.saturating_duration_since(now).min(REQUESTER_POLL));
    }
}

fn read_live_profile_in(state_dir: &Path, launch_id: &str) -> Result<String> {
    let dir = open_launch_dir_in(state_dir, launch_id, false)?
        .context("this session no longer accepts a switch")?;
    match probe_liveness(&dir) {
        Liveness::Live => {}
        Liveness::Dead => bail!("this session is no longer running"),
        Liveness::Unavailable => bail!("this session is unavailable"),
    }
    read_profile(&dir)?.context("launch profile is unavailable")
}

fn config_dir_matches(
    config_dir: &Path,
    profile: &str,
    claude_config_dir: Option<&std::ffi::OsStr>,
) -> bool {
    let actual = claude_config_dir.filter(|value| !value.is_empty());
    if profile == "default" {
        return actual.is_none();
    }
    let Some(actual) = actual else {
        return false;
    };
    crate::claude_accounts::profile_path_in(config_dir, profile)
        .is_some_and(|expected| actual == expected.as_os_str())
}

pub(crate) fn live_profile_in(
    state_dir: &Path,
    config_dir: &Path,
    launch_id: &str,
    claude_config_dir: Option<&std::ffi::OsStr>,
) -> Option<LiveProfile> {
    if !valid_id(launch_id) {
        return None;
    }
    let dir = open_launch_dir_in(state_dir, launch_id, false).ok()??;
    if probe_liveness(&dir) != Liveness::Live {
        return None;
    }
    let name = read_profile(&dir).ok()??;
    if !config_dir_matches(config_dir, &name, claude_config_dir) {
        return None;
    }
    Some(LiveProfile { dir, name })
}

pub(crate) fn live_profile() -> Option<LiveProfile> {
    let id = std::env::var(VARIABLE).ok()?;
    let claude_config_dir = std::env::var_os("CLAUDE_CONFIG_DIR");
    live_profile_in(
        &crate::paths::state_dir(),
        &crate::paths::config_dir(),
        &id,
        claude_config_dir.as_deref(),
    )
}

pub(crate) fn live_launches_for_session_in(
    state_dir: &Path,
    session: &str,
) -> Result<Vec<LiveLaunch>> {
    let Some(canonical) = canonical_session(session) else {
        return Ok(Vec::new());
    };
    let Some(launches_dir) = open_launches_in(state_dir, false)? else {
        return Ok(Vec::new());
    };
    let mut matches = Vec::new();
    for id in dir_entry_names(&launches_dir)? {
        if !valid_id(&id) {
            continue;
        }
        let Ok(Some(dir)) = store::checked_private_child(&launches_dir, &id, false) else {
            continue;
        };
        if probe_liveness(&dir) != Liveness::Live {
            continue;
        }
        let Ok(Some(recorded)) = read_session(&dir) else {
            continue;
        };
        if recorded != canonical {
            continue;
        }
        let profile = read_profile(&dir).ok().flatten();
        matches.push(LiveLaunch { id, profile });
    }
    Ok(matches)
}

pub(crate) fn unique_live_sessions_on_profile_in(
    state_dir: &Path,
    profile: &str,
    mut stop: impl FnMut() -> bool,
) -> Result<Option<Vec<String>>> {
    if stop() {
        return Ok(None);
    }
    if !crate::claude_accounts::valid_profile_tag(profile) {
        return Ok(Some(Vec::new()));
    }
    let Some(launches_dir) = open_launches_in(state_dir, false)? else {
        return Ok(Some(Vec::new()));
    };
    let mut by_session: std::collections::HashMap<String, (usize, Option<String>)> =
        std::collections::HashMap::new();
    for id in dir_entry_names(&launches_dir)? {
        if stop() {
            return Ok(None);
        }
        if !valid_id(&id) {
            continue;
        }
        let Ok(Some(dir)) = store::checked_private_child(&launches_dir, &id, false) else {
            continue;
        };
        if probe_liveness(&dir) != Liveness::Live {
            continue;
        }
        let Ok(Some(session)) = read_session(&dir) else {
            continue;
        };
        let recorded_profile = read_profile(&dir).ok().flatten();
        let entry = by_session.entry(session).or_insert((0, None));
        entry.0 += 1;
        if entry.0 == 1 {
            entry.1 = recorded_profile;
        }
    }
    if stop() {
        return Ok(None);
    }
    let mut sessions: Vec<String> = by_session
        .into_iter()
        .filter_map(|(session, (count, recorded_profile))| {
            (count == 1 && recorded_profile.as_deref() == Some(profile)).then_some(session)
        })
        .collect();
    sessions.sort();
    Ok(Some(sessions))
}

pub(crate) fn request_here(name: Option<String>, next: bool) -> Result<()> {
    ensure!(
        matches!((&name, next), (Some(_), false) | (None, true)),
        "give a profile name or --next"
    );
    let id = std::env::var(VARIABLE)
        .ok()
        .filter(|id| valid_id(id))
        .context("not inside a session started by duolane claude")?;
    let state_dir = crate::paths::state_dir();
    let current = read_live_profile_in(&state_dir, &id)?;
    let target = match (name, next) {
        (Some(name), false) => {
            crate::claude_accounts::check_in_place_target(&name, &current)?;
            name
        }
        (None, true) => crate::claude_accounts::next_in_place_target(&current)?,
        _ => unreachable!(),
    };
    let deadline = Instant::now() + REQUESTER_WAIT;
    let request_id =
        publish_request_in(&state_dir, &id, &target, None, None, Some(deadline), || {
            false
        })?;
    match wait_for_result_in(&state_dir, &id, &request_id, deadline, || false)? {
        WaitOutcome::Answered(result) if result.status == SwitchStatus::Accepted => {
            println!("{}", result.message);
            Ok(())
        }
        WaitOutcome::Answered(result) => bail!("{}", result.message),
        WaitOutcome::SessionEnded => bail!("the session ended before it answered"),
        WaitOutcome::Unavailable => bail!("the switch result is unavailable"),
        WaitOutcome::TimedOut => bail!("duolane claude did not answer the switch"),
        WaitOutcome::Cancelled => bail!("switch cancelled"),
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};

    use super::super::control::Registration;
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
    fn concurrent_requesters_get_busy_and_leave_active_records_untouched() {
        let (_root, state) = temp_state();
        let id = "0123456789abcdef0123456789abcdef";
        let _reg = Registration::create_in(&state, id, "default").unwrap();
        let dir = state.join("launches").join(id);

        let first = publish_request_in(&state, id, "backup", None, None, None, || false).unwrap();
        let original_request = std::fs::read_to_string(dir.join(REQUEST)).unwrap();
        let marker = SwitchResult::new(&first, SwitchStatus::Accepted, "still active")
            .encode()
            .unwrap();
        write_private(&dir.join(RESULT), &marker);

        let second = publish_request_in(&state, id, "work", None, None, None, || false);
        assert!(second.is_err());
        assert_eq!(
            std::fs::read_to_string(dir.join(REQUEST)).unwrap(),
            original_request
        );
        assert_eq!(std::fs::read(dir.join(RESULT)).unwrap(), marker);
    }

    #[test]
    fn stale_result_id_is_ignored_and_disappeared_reservation_reports_unavailable() {
        let (_root, state) = temp_state();
        let id = "0123456789abcdef0123456789abcdef";
        let _reg = Registration::create_in(&state, id, "default").unwrap();
        let dir = state.join("launches").join(id);

        let req_id = publish_request_in(&state, id, "backup", None, None, None, || false).unwrap();
        let other_id = "ffffffffffffffffffffffffffffffff";
        let stale = SwitchResult::new(other_id, SwitchStatus::Refused, "old")
            .encode()
            .unwrap();
        write_private(&dir.join(RESULT), &stale);

        assert_eq!(
            poll_result_once_in(&state, id, &req_id, None, || false).unwrap(),
            None
        );
        assert!(dir.join(RESULT).exists());

        let matching = SwitchResult::new(&req_id, SwitchStatus::Accepted, "ok")
            .encode()
            .unwrap();
        write_private(&dir.join(RESULT), &matching);
        let outcome = poll_result_once_in(&state, id, &req_id, None, || false).unwrap();
        assert!(matches!(
            outcome,
            Some(WaitOutcome::Answered(res)) if res.id == req_id && res.status == SwitchStatus::Accepted
        ));
        assert!(!dir.join(RESULT).exists());

        std::fs::remove_file(dir.join(REQUEST)).unwrap();
        assert_eq!(
            poll_result_once_in(&state, id, &req_id, None, || false).unwrap(),
            Some(WaitOutcome::Unavailable)
        );
    }

    #[test]
    fn live_profile_requires_matching_claude_config_dir() {
        use std::ffi::OsStr;
        use std::os::unix::fs::symlink;

        let (root, state) = temp_state();
        let config = root.path().join("config");
        let accounts = config.join("claude-accounts");
        let backup = accounts.join("backup");
        let work = accounts.join("work");
        for dir in [&config, &accounts, &backup, &work] {
            std::fs::create_dir(dir).unwrap();
            set_private(dir, 0o700);
        }
        let backup_canonical = backup.canonicalize().unwrap();
        let work_canonical = work.canonicalize().unwrap();
        let alias = root.path().join("alias");
        symlink(&backup_canonical, &alias).unwrap();

        let default_id = "0123456789abcdef0123456789abcdef";
        let default_reg = Registration::create_in(&state, default_id, "default").unwrap();
        assert_eq!(
            live_profile_in(&state, &config, default_id, None).map(|live| live.name),
            Some("default".into())
        );
        assert_eq!(
            live_profile_in(&state, &config, default_id, Some(OsStr::new("")))
                .map(|live| live.name),
            Some("default".into())
        );
        assert!(
            live_profile_in(
                &state,
                &config,
                default_id,
                Some(backup_canonical.as_os_str())
            )
            .is_none()
        );
        assert!(live_profile_in(&state, &config, default_id, Some(OsStr::new("/tmp"))).is_none());
        drop(default_reg);
        assert!(live_profile_in(&state, &config, default_id, None).is_none());

        let named_id = "1123456789abcdef0123456789abcdef";
        let named_reg = Registration::create_in(&state, named_id, "backup").unwrap();
        assert_eq!(
            live_profile_in(
                &state,
                &config,
                named_id,
                Some(backup_canonical.as_os_str())
            )
            .map(|live| live.name),
            Some("backup".into())
        );
        for hostile in [
            None,
            Some(OsStr::new("")),
            Some(work_canonical.as_os_str()),
            Some(alias.as_os_str()),
        ] {
            assert!(live_profile_in(&state, &config, named_id, hostile).is_none());
        }
        drop(named_reg);
    }
}
