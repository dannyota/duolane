use std::sync::Arc;

#[cfg(unix)]
pub(super) use unix::Registration;
pub(crate) use unix::{answer, launch_for_session, record_session, request_here, send};

pub(crate) const VARIABLE: &str = "DUOLANE_LAUNCH";
const MAX_SESSION: usize = 64;

#[derive(Clone, Debug)]
pub(crate) struct LaunchId(pub(crate) Arc<str>);

pub(crate) fn valid_id(id: &str) -> bool {
    id.len() == 32
        && id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub(crate) fn valid_session(session: &str) -> bool {
    (1..=MAX_SESSION).contains(&session.len())
        && session
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

pub(super) fn new_id() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}

#[cfg(not(unix))]
mod unix {
    pub(crate) fn record_session(_: &super::LaunchId, _: &str) {}

    pub(crate) fn request_here(_: Option<String>, _: bool) -> anyhow::Result<()> {
        anyhow::bail!("switching in place is unavailable on this platform")
    }

    pub(crate) fn send(_: &str, _: &str) -> anyhow::Result<()> {
        anyhow::bail!("switching in place is unavailable on this platform")
    }

    pub(crate) fn answer(_: &str) -> anyhow::Result<Option<Result<String, String>>> {
        Ok(None)
    }

    pub(crate) fn launch_for_session(_: &str) -> Option<String> {
        None
    }
}

#[cfg(unix)]
mod unix {
    use std::collections::HashMap;
    use std::fs::File;
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use anyhow::{Context, Result, bail, ensure};

    use super::{LaunchId, MAX_SESSION, VARIABLE, valid_id, valid_session};
    use crate::claude_accounts::store;

    const DIR: &str = "launches";
    const SESSION: &str = "session";
    const REQUEST: &str = "request";
    const RESULT: &str = "result";
    const MAX_MESSAGE: u64 = 512;
    const MAX_TRACKED: usize = 64;
    const REPLY_WAIT: Duration = Duration::from_secs(10);
    const POLL: Duration = Duration::from_millis(100);
    const NEXT: &str = "--next";

    static RECORDED: Mutex<Option<HashMap<Arc<str>, String>>> = Mutex::new(None);

    fn root() -> PathBuf {
        crate::paths::state_dir().join(DIR)
    }

    fn open(id: &str, create: bool) -> Result<Option<File>> {
        ensure!(valid_id(id), "invalid launch id");
        if create {
            store::checked_dir(&root(), true)?.context("launch directory unavailable")?;
        }
        store::checked_dir(&root().join(id), create)
    }

    pub(crate) fn record_session(launch: &LaunchId, session: &str) {
        if !valid_session(session) {
            return;
        }
        let changed = RECORDED.lock().is_ok_and(|mut recorded| {
            let recorded = recorded.get_or_insert_with(HashMap::new);
            if recorded
                .get(&launch.0)
                .is_some_and(|known| known == session)
            {
                return false;
            }
            if recorded.len() >= MAX_TRACKED && !recorded.contains_key(&launch.0) {
                recorded.clear();
            }
            recorded.insert(launch.0.clone(), session.to_owned());
            true
        });
        if !changed {
            return;
        }
        let id = launch.0.clone();
        let session = session.to_owned();
        let write = move || {
            let saved = open(&id, false).and_then(|dir| match dir {
                Some(dir) => store::private_replace(&dir, SESSION, session.as_bytes()),
                None => Ok(()),
            });
            if saved.is_err()
                && let Ok(mut recorded) = RECORDED.lock()
                && let Some(recorded) = recorded.as_mut()
            {
                recorded.remove(&id);
            }
        };
        match tokio::runtime::Handle::try_current() {
            Ok(runtime) => {
                runtime.spawn_blocking(write);
            }
            Err(_) => write(),
        }
    }

    fn read_text(dir: &File, name: &str, limit: u64) -> Result<Option<String>> {
        Ok(store::private_read(dir, name, limit)?
            .map(|bytes| String::from_utf8_lossy(&bytes).trim().to_owned()))
    }

    pub(crate) struct Registration {
        id: String,
        dir: File,
    }

    impl Registration {
        pub(crate) fn create(id: &str) -> Result<Self> {
            let dir = open(id, true)?.context("launch directory unavailable")?;
            for name in [SESSION, REQUEST, RESULT] {
                store::key_remove(&dir, name)?;
            }
            Ok(Self {
                id: id.to_owned(),
                dir,
            })
        }

        pub(crate) fn session(&self) -> Option<String> {
            read_text(&self.dir, SESSION, MAX_SESSION as u64)
                .ok()
                .flatten()
                .filter(|session| valid_session(session))
        }

        pub(crate) fn take_request(&self) -> Option<String> {
            let request = read_text(&self.dir, REQUEST, MAX_MESSAGE).ok().flatten();
            let _ = store::key_remove(&self.dir, REQUEST);
            request
        }

        pub(crate) fn answer(&self, result: Result<&str, &str>) {
            let text = match result {
                Ok(message) => format!("ok {message}"),
                Err(error) => format!("error {error}"),
            };
            let _ = store::private_replace(&self.dir, RESULT, text.as_bytes());
        }

        pub(crate) fn forget_session(&self) {
            let _ = store::key_remove(&self.dir, SESSION);
        }
    }

    impl Drop for Registration {
        fn drop(&mut self) {
            for name in [SESSION, REQUEST, RESULT] {
                let _ = store::key_remove(&self.dir, name);
            }
            if let Ok(Some(parent)) = store::checked_dir(&root(), false) {
                let _ =
                    rustix::fs::unlinkat(&parent, self.id.as_str(), rustix::fs::AtFlags::REMOVEDIR);
            }
        }
    }

    pub(crate) fn request_here(name: Option<String>, next: bool) -> Result<()> {
        let id = std::env::var(VARIABLE)
            .ok()
            .filter(|id| valid_id(id))
            .context("not inside a session started by duolane claude")?;
        let target = match (name, next) {
            (Some(name), false) => {
                ensure!(
                    crate::claude_accounts::valid_profile_tag(&name),
                    "invalid profile name"
                );
                name
            }
            (None, true) => NEXT.to_owned(),
            _ => bail!("give a profile name or --next"),
        };
        send(&id, &target)?;
        let deadline = Instant::now() + REPLY_WAIT;
        while Instant::now() < deadline {
            match answer(&id)? {
                Some(Ok(message)) => {
                    println!("{message}");
                    return Ok(());
                }
                Some(Err(error)) => bail!("{error}"),
                None => std::thread::sleep(POLL),
            }
        }
        if let Some(dir) = open(&id, false)? {
            let _ = store::key_remove(&dir, REQUEST);
        }
        bail!("duolane claude did not answer the switch")
    }

    pub(crate) fn send(id: &str, target: &str) -> Result<()> {
        ensure!(
            target == NEXT || crate::claude_accounts::valid_profile_tag(target),
            "invalid profile name"
        );
        let dir = open(id, false)?.context("this session no longer accepts a switch")?;
        store::key_remove(&dir, RESULT)?;
        store::private_replace(&dir, REQUEST, target.as_bytes())
    }

    pub(crate) fn answer(id: &str) -> Result<Option<Result<String, String>>> {
        let dir = open(id, false)?.context("the session ended before it answered")?;
        let Some(result) = read_text(&dir, RESULT, MAX_MESSAGE)? else {
            return Ok(None);
        };
        let _ = store::key_remove(&dir, RESULT);
        Ok(Some(match result.strip_prefix("ok ") {
            Some(message) => Ok(message.to_owned()),
            None => Err(result.strip_prefix("error ").unwrap_or(&result).to_owned()),
        }))
    }

    pub(crate) fn launch_for_session(session: &str) -> Option<String> {
        let entries = std::fs::read_dir(root()).ok()?;
        entries
            .take(MAX_TRACKED)
            .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
            .filter(|id| valid_id(id))
            .find(|id| {
                open(id, false)
                    .ok()
                    .flatten()
                    .and_then(|dir| read_text(&dir, SESSION, MAX_SESSION as u64).ok().flatten())
                    .is_some_and(|recorded| recorded == session)
            })
    }
}
