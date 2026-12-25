use std::sync::Arc;

#[cfg(unix)]
mod client;
#[cfg(unix)]
mod control;
#[cfg(unix)]
mod records;

#[cfg(all(test, unix))]
pub(crate) use client::live_profile_in;
#[cfg(unix)]
pub(crate) use client::{
    LiveProfile, WaitOutcome, live_launches_for_session_in, live_profile, publish_request_in,
    request_here, unique_live_sessions_on_profile_in, wait_for_result_in,
};
#[cfg(unix)]
pub(super) use control::Registration;
#[cfg(unix)]
pub(crate) use control::{DeliveryOutcome, QUOTA_NOTICE, QUOTA_NOTICE_LOCK};
#[cfg(all(test, unix))]
pub(crate) use control::{
    Registration as TestRegistration, test_publish_result_in, test_read_request_in,
};
#[cfg(unix)]
pub(crate) use records::{MAX_CONTROL_FILE, SwitchRequest, SwitchStatus};

#[cfg(not(unix))]
pub(crate) use non_unix::request_here;

pub(crate) const VARIABLE: &str = "DUOLANE_LAUNCH";
const SESSION_HEADER: &str = "x-claude-code-session-id";
const AGENT_HEADERS: [&str; 2] = ["x-claude-code-agent-id", "x-claude-code-parent-agent-id"];

#[derive(Clone, Debug)]
pub(crate) struct LaunchId(pub(crate) Arc<str>);

pub(crate) fn valid_id(id: &str) -> bool {
    id.len() == 32
        && id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub(crate) fn canonical_session(session: &str) -> Option<String> {
    uuid::Uuid::parse_str(session)
        .ok()
        .map(|id| id.hyphenated().to_string())
}

#[cfg(test)]
pub(crate) fn valid_session(session: &str) -> bool {
    canonical_session(session).is_some()
}

pub(super) fn observed_session(headers: &http::HeaderMap) -> Option<String> {
    if AGENT_HEADERS.iter().any(|name| headers.contains_key(*name)) {
        return None;
    }
    let mut values = headers.get_all(SESSION_HEADER).iter();
    let (Some(value), None) = (values.next(), values.next()) else {
        return None;
    };
    canonical_session(value.to_str().ok()?)
}

pub(super) fn observe_session(launch: &LaunchId, headers: &http::HeaderMap) {
    if let Some(session) = observed_session(headers) {
        #[cfg(unix)]
        unix_recorder::record_session(launch, session);
        #[cfg(not(unix))]
        let _ = (launch, session);
    }
}

pub(super) fn new_id() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}

#[cfg(not(unix))]
mod non_unix {
    pub(crate) fn request_here(_: Option<String>, _: bool) -> anyhow::Result<()> {
        anyhow::bail!("switching in place is unavailable on this platform")
    }
}

#[cfg(unix)]
mod unix_recorder {
    use std::collections::{HashMap, VecDeque};
    use std::sync::{Arc, LazyLock, Mutex};

    use super::LaunchId;
    use super::control::open_launch_dir_in;
    use crate::claude_accounts::store;

    const SESSION: &str = "session";
    pub(super) const MAX_TRACKED: usize = 64;
    const MAX_PENDING: usize = 64;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(super) enum WriteOutcome {
        Written,
        Missing,
        Failed,
    }

    #[derive(Default)]
    struct RecorderState {
        remembered: HashMap<Arc<str>, (String, u64)>,
        pending: VecDeque<(Arc<str>, String)>,
        in_flight: Option<(Arc<str>, String)>,
        worker_active: bool,
        next_seq: u64,
    }

    pub(super) struct SessionRecorder {
        state: Mutex<RecorderState>,
    }

    impl SessionRecorder {
        pub(super) fn new() -> Self {
            Self {
                state: Mutex::new(RecorderState::default()),
            }
        }

        pub(super) fn enqueue(&self, id: Arc<str>, session: String) -> bool {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if let Some((_, queued)) = state.pending.iter_mut().find(|(k, _)| *k == id) {
                *queued = session;
            } else {
                let unchanged = match &state.in_flight {
                    Some((active_id, active_session)) if *active_id == id => {
                        *active_session == session
                    }
                    _ => state
                        .remembered
                        .get(&id)
                        .is_some_and(|(known, _)| *known == session),
                };
                if unchanged {
                    return false;
                }
                if state.pending.len() >= MAX_PENDING {
                    let known = state.remembered.contains_key(&id);
                    if let Some(pos) = state
                        .pending
                        .iter()
                        .position(|(k, _)| !state.remembered.contains_key(k))
                    {
                        state.pending.remove(pos);
                    } else if !known {
                        return false;
                    } else {
                        state.pending.pop_front();
                    }
                }
                state.pending.push_back((id, session));
            }
            if state.worker_active {
                false
            } else {
                state.worker_active = true;
                true
            }
        }

        pub(super) fn drain(&self, mut writer: impl FnMut(&str, &str) -> WriteOutcome) {
            struct Reset<'a> {
                state: &'a Mutex<RecorderState>,
                active: bool,
            }
            impl Drop for Reset<'_> {
                fn drop(&mut self) {
                    if self.active {
                        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                        state.in_flight = None;
                        state.worker_active = false;
                    }
                }
            }
            let mut reset = Reset {
                state: &self.state,
                active: true,
            };
            loop {
                let next = {
                    let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                    let Some((id, session)) = state.pending.pop_front() else {
                        state.in_flight = None;
                        state.worker_active = false;
                        reset.active = false;
                        return;
                    };
                    if state
                        .remembered
                        .get(&id)
                        .is_some_and(|(known, _)| *known == session)
                    {
                        continue;
                    }
                    state.in_flight = Some((id.clone(), session.clone()));
                    (id, session)
                };
                let outcome = writer(&next.0, &next.1);
                let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                state.in_flight = None;
                match outcome {
                    WriteOutcome::Written => {
                        if !state.remembered.contains_key(&next.0)
                            && state.remembered.len() >= MAX_TRACKED
                            && let Some(oldest) = state
                                .remembered
                                .iter()
                                .min_by_key(|(_, (_, seq))| *seq)
                                .map(|(k, _)| k.clone())
                        {
                            state.remembered.remove(&oldest);
                        }
                        state.next_seq = state.next_seq.wrapping_add(1);
                        let seq = state.next_seq;
                        state.remembered.insert(next.0, (next.1, seq));
                    }
                    WriteOutcome::Missing => {
                        state.remembered.remove(&next.0);
                    }
                    WriteOutcome::Failed => {}
                }
            }
        }

        #[cfg(test)]
        pub(super) fn remembered_len(&self) -> usize {
            self.state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remembered
                .len()
        }

        #[cfg(test)]
        pub(super) fn remembered(&self, id: &str) -> Option<String> {
            self.state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remembered
                .get(id)
                .map(|(session, _)| session.clone())
        }
    }

    static RECORDER: LazyLock<SessionRecorder> = LazyLock::new(SessionRecorder::new);

    pub(super) fn write_session_in(
        state_dir: &std::path::Path,
        id: &str,
        session: &str,
    ) -> WriteOutcome {
        match open_launch_dir_in(state_dir, id, false) {
            Ok(Some(dir)) => match store::private_replace(&dir, SESSION, session.as_bytes()) {
                Ok(()) => WriteOutcome::Written,
                Err(_) => WriteOutcome::Failed,
            },
            Ok(None) => WriteOutcome::Missing,
            Err(_) => WriteOutcome::Failed,
        }
    }

    fn write_session(id: &str, session: &str) -> WriteOutcome {
        write_session_in(&crate::paths::state_dir(), id, session)
    }

    pub(super) fn record_session(launch: &LaunchId, session: String) {
        if !RECORDER.enqueue(launch.0.clone(), session) {
            return;
        }
        let drain = || RECORDER.drain(write_session);
        match tokio::runtime::Handle::try_current() {
            Ok(runtime) => {
                runtime.spawn_blocking(drain);
            }
            Err(_) => drain(),
        }
    }
}

#[cfg(test)]
mod tests {
    use http::{HeaderMap, HeaderName, HeaderValue};

    use super::{observed_session, valid_session};

    fn headers(pairs: &[(&str, &str)]) -> HeaderMap {
        let mut map = HeaderMap::new();
        for (name, value) in pairs {
            map.append(
                HeaderName::from_bytes(name.as_bytes()).unwrap(),
                HeaderValue::from_str(value).unwrap(),
            );
        }
        map
    }

    #[test]
    fn session_rejects_non_uuid_values() {
        assert!(!valid_session("abc-1"));
        assert!(valid_session("550e8400-e29b-41d4-a716-446655440000"));
    }

    #[test]
    fn session_observation_requires_single_uuid_and_ignores_agent_headers() {
        let uuid_upper = "550E8400E29B41D4A716446655440000";
        let uuid_canon = "550e8400-e29b-41d4-a716-446655440000";
        assert_eq!(
            observed_session(&headers(&[("x-claude-code-session-id", uuid_upper)])).as_deref(),
            Some(uuid_canon)
        );
        assert_eq!(observed_session(&headers(&[])), None);
        assert_eq!(
            observed_session(&headers(&[("x-claude-code-session-id", "not-a-uuid")])),
            None
        );
        assert_eq!(
            observed_session(&headers(&[
                ("x-claude-code-session-id", uuid_canon),
                ("x-claude-code-session-id", uuid_canon),
            ])),
            None
        );
        assert_eq!(
            observed_session(&headers(&[
                ("x-claude-code-session-id", uuid_canon),
                ("x-claude-code-agent-id", "agent-1"),
            ])),
            None
        );
        assert_eq!(
            observed_session(&headers(&[
                ("x-claude-code-session-id", uuid_canon),
                ("x-claude-code-parent-agent-id", "parent-1"),
            ])),
            None
        );
    }

    #[cfg(unix)]
    #[test]
    fn session_recorder_keeps_observation_order_across_delayed_writes() {
        use std::sync::{Arc, Mutex, mpsc};

        use super::unix_recorder::{SessionRecorder, WriteOutcome};

        let recorder = Arc::new(SessionRecorder::new());
        let launch: Arc<str> = Arc::from("0123456789abcdef0123456789abcdef");
        let first = "550e8400-e29b-41d4-a716-446655440001";
        let second = "550e8400-e29b-41d4-a716-446655440002";
        let third = "550e8400-e29b-41d4-a716-446655440001";
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let written = Arc::new(Mutex::new(Vec::new()));

        assert!(recorder.enqueue(launch.clone(), first.into()));
        let worker_recorder = recorder.clone();
        let worker_written = written.clone();
        let handle = std::thread::spawn(move || {
            let mut blocked_once = false;
            worker_recorder.drain(|_, session| {
                if !blocked_once {
                    blocked_once = true;
                    entered_tx.send(()).unwrap();
                    release_rx.recv().unwrap();
                }
                worker_written.lock().unwrap().push(session.to_owned());
                WriteOutcome::Written
            });
        });

        entered_rx.recv().unwrap();
        assert!(!recorder.enqueue(launch.clone(), second.into()));
        assert!(!recorder.enqueue(launch.clone(), third.into()));
        release_tx.send(()).unwrap();
        handle.join().unwrap();

        assert_eq!(*written.lock().unwrap(), vec![first.to_owned()]);
        assert_eq!(recorder.remembered(&launch).as_deref(), Some(first));

        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        written.lock().unwrap().clear();
        assert!(recorder.enqueue(launch.clone(), second.into()));
        let worker_recorder = recorder.clone();
        let worker_written = written.clone();
        let handle = std::thread::spawn(move || {
            let mut blocked_once = false;
            worker_recorder.drain(|_, session| {
                if !blocked_once {
                    blocked_once = true;
                    entered_tx.send(()).unwrap();
                    release_rx.recv().unwrap();
                }
                worker_written.lock().unwrap().push(session.to_owned());
                WriteOutcome::Written
            });
        });
        entered_rx.recv().unwrap();
        assert!(!recorder.enqueue(launch.clone(), third.into()));
        release_tx.send(()).unwrap();
        handle.join().unwrap();

        assert_eq!(
            *written.lock().unwrap(),
            vec![second.to_owned(), third.to_owned()]
        );
        assert_eq!(recorder.remembered(&launch).as_deref(), Some(third));
    }

    #[cfg(unix)]
    #[test]
    fn session_recorder_does_not_cache_or_evict_on_unknown_or_failed_writes() {
        use std::sync::Arc;

        use super::unix_recorder::{MAX_TRACKED, SessionRecorder, WriteOutcome};

        let recorder = SessionRecorder::new();
        let uuid = "550e8400-e29b-41d4-a716-446655440000";
        for i in 0..MAX_TRACKED {
            let id: Arc<str> = Arc::from(format!("{i:032x}"));
            assert!(recorder.enqueue(id, uuid.into()));
            recorder.drain(|_, _| WriteOutcome::Written);
        }
        assert_eq!(recorder.remembered_len(), MAX_TRACKED);

        let unknown: Arc<str> = Arc::from("fffffffffffffffffffffffffffffffe");
        assert!(recorder.enqueue(unknown.clone(), uuid.into()));
        recorder.drain(|_, _| WriteOutcome::Missing);

        let failed: Arc<str> = Arc::from("ffffffffffffffffffffffffffffffff");
        assert!(recorder.enqueue(failed.clone(), uuid.into()));
        recorder.drain(|_, _| WriteOutcome::Failed);

        assert_eq!(recorder.remembered_len(), MAX_TRACKED);
        assert!(recorder.remembered(&unknown).is_none());
        assert!(recorder.remembered(&failed).is_none());
        let first_real: Arc<str> = Arc::from(format!("{:032x}", 0));
        assert_eq!(recorder.remembered(&first_real).as_deref(), Some(uuid));
        assert!(!recorder.enqueue(first_real, uuid.into()));
        assert!(recorder.enqueue(failed, uuid.into()));
    }

    #[cfg(unix)]
    #[test]
    fn session_writer_refuses_unsafe_launch_dir_and_symlink_session_file() {
        use std::os::unix::fs::{PermissionsExt, symlink};

        use super::unix_recorder::{WriteOutcome, write_session_in};

        let root = tempfile::tempdir().unwrap();
        let state = root.path().join("state");
        let launches = state.join("launches");
        let good = "0123456789abcdef0123456789abcdef";
        let loose = "1123456789abcdef0123456789abcdef";
        let link_dir = "2123456789abcdef0123456789abcdef";
        let sym_session = "3123456789abcdef0123456789abcdef";
        let missing = "4123456789abcdef0123456789abcdef";
        let uuid = "550e8400-e29b-41d4-a716-446655440000";

        std::fs::create_dir_all(launches.join(good)).unwrap();
        std::fs::create_dir_all(launches.join(loose)).unwrap();
        std::fs::create_dir_all(launches.join(sym_session)).unwrap();
        std::fs::set_permissions(&state, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::set_permissions(&launches, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::set_permissions(launches.join(good), std::fs::Permissions::from_mode(0o700))
            .unwrap();
        std::fs::set_permissions(launches.join(loose), std::fs::Permissions::from_mode(0o755))
            .unwrap();
        std::fs::set_permissions(
            launches.join(sym_session),
            std::fs::Permissions::from_mode(0o700),
        )
        .unwrap();
        symlink(launches.join(good), launches.join(link_dir)).unwrap();
        let target = root.path().join("outside");
        std::fs::write(&target, "untouched").unwrap();
        symlink(&target, launches.join(sym_session).join("session")).unwrap();

        let good_res = write_session_in(&state, good, uuid);
        let loose_res = write_session_in(&state, loose, uuid);
        let link_res = write_session_in(&state, link_dir, uuid);
        let sym_res = write_session_in(&state, sym_session, uuid);
        let missing_res = write_session_in(&state, missing, uuid);

        assert_eq!(good_res, WriteOutcome::Written);
        assert_eq!(
            std::fs::read_to_string(launches.join(good).join("session")).unwrap(),
            uuid
        );
        assert_eq!(
            std::fs::metadata(launches.join(good).join("session"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
        assert_eq!(loose_res, WriteOutcome::Failed);
        assert_eq!(
            std::fs::metadata(launches.join(loose))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o755
        );
        assert_eq!(link_res, WriteOutcome::Failed);
        assert_eq!(sym_res, WriteOutcome::Failed);
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "untouched");
        assert_eq!(missing_res, WriteOutcome::Missing);
        assert!(!launches.join(missing).exists());
    }
}
