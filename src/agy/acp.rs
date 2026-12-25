use super::{
    review_launch::ReviewLaunch,
    review_tracker::{Answer, ReviewTracker, Violation},
    wire,
};
use crate::process_group::{
    Leader, kill_exited_group_paced, kill_group_after_exit, kill_group_paced, kill_groups, leader,
};
#[path = "acp_review.rs"]
mod review;
use anyhow::{Result, anyhow, bail};
use review::ReplayGuard;
use serde_json::{Value, json};
use std::{
    fs::File,
    os::unix::process::CommandExt,
    path::Path,
    process::{Child, Command, Stdio},
    time::Duration,
};
use tokio::process::{ChildStdin, ChildStdout};

#[cfg(test)]
type ReapGate = (
    tokio::sync::oneshot::Sender<()>,
    tokio::sync::oneshot::Receiver<()>,
);
#[cfg(test)]
pub(in crate::agy) static REAP_GATE: std::sync::Mutex<Option<ReapGate>> =
    std::sync::Mutex::new(None);

#[derive(Debug)]
pub(super) struct AcpError {
    pub(super) id: u64,
    pub(super) code: i64,
}

impl std::fmt::Display for AcpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.code == -32000 {
            write!(
                f,
                "ACP request {} failed ({}); run agy acp --login if authentication is required",
                self.id, self.code
            )
        } else {
            write!(f, "ACP request {} failed ({})", self.id, self.code)
        }
    }
}
impl std::error::Error for AcpError {}

pub(super) struct Client {
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: wire::Reader<ChildStdout>,
    pgid: Option<u32>,
    id: u64,
    children: std::sync::Arc<super::children::Children>,
    slot: Option<usize>,
    child_id: u32,
    permit: Option<std::sync::Arc<super::children::ProcessPermit>>,
    review: Option<ReviewLaunch>,
    tracker: Option<ReviewTracker>,
    session: Option<String>,
    replaying: std::sync::Arc<std::sync::atomic::AtomicBool>,
    mode_config: Option<String>,
    request_allowed: bool,
}

pub(super) enum Launch {
    Bypass,
    Interactive,
    Review(ReviewLaunch),
}

impl Launch {
    pub(super) fn normal(review: bool) -> Self {
        if review {
            Self::Interactive
        } else {
            Self::Bypass
        }
    }

    fn arguments(&self) -> Result<Vec<String>> {
        let mut arguments = vec!["acp".to_owned(), "--sandbox".to_owned()];
        match self {
            Self::Bypass => arguments.push("--dangerously-skip-permissions".to_owned()),
            Self::Interactive => {}
            Self::Review(review) => {
                arguments.push("--cli_dir_name".to_owned());
                arguments.push(review.name()?.to_owned());
            }
        }
        Ok(arguments)
    }

    fn into_review(self) -> Option<ReviewLaunch> {
        match self {
            Self::Review(review) => Some(review),
            _ => None,
        }
    }
}

pub(crate) fn apply_child_env(command: &mut Command) {
    command.env_clear();
    for key in [
        "HOME",
        "USER",
        "LOGNAME",
        "TMPDIR",
        "XDG_CONFIG_HOME",
        "XDG_DATA_HOME",
        "XDG_STATE_HOME",
        "XDG_CACHE_HOME",
        "LANG",
        "LC_ALL",
        "GOOGLE_APPLICATION_CREDENTIALS",
        "GOOGLE_CLOUD_PROJECT",
        "GOOGLE_CLOUD_LOCATION",
        "GOOGLE_CLOUD_QUOTA_PROJECT",
    ] {
        if let Some(value) = std::env::var_os(key) {
            command.env(key, value);
        }
    }
    let paths: Vec<_> = std::env::var_os("PATH")
        .map(|path| {
            std::env::split_paths(&path)
                .filter(|p| p.is_absolute())
                .collect()
        })
        .unwrap_or_default();
    let path = if paths.is_empty() {
        std::ffi::OsString::from("/usr/bin:/bin")
    } else {
        std::env::join_paths(paths).unwrap_or_else(|_| std::ffi::OsString::from("/usr/bin:/bin"))
    };
    command.env("PATH", path);
}

impl Client {
    #[cfg(test)]
    pub(super) fn start(program: &Path, cwd: &File, review: bool) -> Result<Self> {
        Self::start_shared(
            program,
            cwd,
            Launch::normal(review),
            std::sync::Arc::new(super::children::Children::new()),
            None,
        )
    }
    pub(super) fn start_shared(
        program: &Path,
        cwd: &File,
        launch: Launch,
        children: std::sync::Arc<super::children::Children>,
        permit: Option<std::sync::Arc<super::children::ProcessPermit>>,
    ) -> Result<Self> {
        if !program.is_absolute() {
            bail!("agy program path must be absolute");
        }
        let cwd = cwd
            .try_clone()
            .map_err(|_| anyhow!("workspace unavailable"))?;
        let mut command = Command::new(program);
        unsafe {
            command.pre_exec(move || rustix::process::fchdir(&cwd).map_err(Into::into));
        }
        apply_child_env(&mut command);
        let arguments = launch.arguments()?;
        if let Launch::Review(review) = &launch {
            command.env("HOME", review.home()?);
        }
        command
            .args(arguments)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .process_group(0);
        if let Launch::Review(review) = &launch {
            review.verify()?;
        }
        let mut child = command
            .spawn()
            .map_err(|_| anyhow!("failed to start agy"))?;
        let child_id = child.id();
        let Some(slot) = children.insert(child_id) else {
            kill_groups(&[child_id]);
            let _ = child.kill();
            kill_group_after_exit(child_id);
            let _ = child.wait();
            bail!("process limit reached");
        };
        let pgid = Some(child_id);
        let pipes = (|| -> Result<(ChildStdin, ChildStdout)> {
            let stdin = child
                .stdin
                .take()
                .ok_or_else(|| anyhow!("agy stdin unavailable"))?;
            let stdout = child
                .stdout
                .take()
                .ok_or_else(|| anyhow!("agy stdout unavailable"))?;
            Ok((ChildStdin::from_std(stdin)?, ChildStdout::from_std(stdout)?))
        })();
        let (stdin, stdout) = match pipes {
            Ok(pipes) => pipes,
            Err(error) => {
                kill_groups(&[child_id]);
                let _ = child.kill();
                children.remove(slot, child_id);
                kill_group_after_exit(child_id);
                let _ = child.wait();
                return Err(error);
            }
        };
        Ok(Self {
            child,
            stdin: Some(stdin),
            stdout: wire::Reader::new(stdout),
            pgid,
            id: 0,
            children,
            slot: Some(slot),
            child_id,
            permit,
            tracker: matches!(launch, Launch::Review(_)).then(ReviewTracker::default),
            review: launch.into_review(),
            session: None,
            replaying: Default::default(),
            mode_config: None,
            request_allowed: false,
        })
    }

    pub(super) async fn verify_review(&self) -> Result<()> {
        match &self.review {
            Some(review) => review.verify_bounded().await,
            None => Ok(()),
        }
    }

    pub(super) async fn finish_review(&mut self) -> bool {
        if self.slot.is_some() {
            return false;
        }
        match self.review.take() {
            Some(review) => review.finish().await,
            None => true,
        }
    }

    pub(super) fn next_id(&mut self) -> u64 {
        self.id = self.id.checked_add(1).expect("ACP request ID exhausted");
        self.id
    }

    pub(super) async fn send(&mut self, value: &Value) -> Result<()> {
        let mut stdin = self
            .stdin
            .take()
            .ok_or_else(|| anyhow!("agy stdin closed"))?;
        match tokio::time::timeout(Duration::from_secs(2), wire::write(&mut stdin, value)).await {
            Ok(Ok(())) => {
                self.stdin = Some(stdin);
                Ok(())
            }
            Ok(Err(error)) => Err(error),
            Err(_) => Err(anyhow!("agy write timed out")),
        }
    }

    pub(super) async fn next(&mut self) -> Result<Value> {
        let message = match self.stdout.next().await {
            Ok(Some(message)) => message,
            Ok(None) => bail!("agy closed stdout"),
            Err(error) => {
                self.fail_review_stream();
                return Err(error);
            }
        };
        if let Err(error) = validate_envelope(&message) {
            self.fail_review_stream();
            return Err(error);
        }
        self.observe_frame(&message);
        Ok(message)
    }

    pub(super) async fn call(&mut self, method: &str, params: Value) -> Result<Value> {
        let id = self.next_id();
        let _replay = (method == "session/load").then(|| ReplayGuard::start(&self.replaying));
        let result = tokio::time::timeout(Duration::from_secs(30), async {
            self.send(&json!({"jsonrpc":"2.0", "id":id, "method":method, "params":params})).await?;
            loop {
                let message = self.next().await?;
                if self.review_violated() {
                    return Err(anyhow!("review policy unavailable"));
                }
                if let Some(method) = message.get("method").and_then(Value::as_str) {
                    if let Some(request_id) = message.get("id") {
                        let response = if method == "session/request_permission" {
                            json!({"jsonrpc":"2.0", "id":request_id, "result":{"outcome":{"outcome":"cancelled"}}})
                        } else {
                            json!({"jsonrpc":"2.0", "id":request_id, "error":{"code":-32601,"message":"Method not found"}})
                        };
                        if let Err(error) = self.send(&response).await {
                            if method == "session/request_permission" {
                                self.observe_unanswerable(&message);
                            }
                            return Err(error);
                        }
                        if method == "session/request_permission" {
                            self.record_cancelled(&message);
                        }
                    }
                    continue;
                }
                if message.get("id").and_then(Value::as_u64) != Some(id) { continue; }
                if let Some(error) = message.get("error") {
                    let code = error.get("code").and_then(Value::as_i64).unwrap_or(-32603);
                    return Err(AcpError { id, code }.into());
                }
                return message.get("result").cloned().ok_or_else(|| anyhow!("invalid ACP response"));
            }
        }).await.map_err(|_| anyhow!("ACP request timed out"));
        result?
    }

    pub(super) async fn stop(&mut self) -> Result<()> {
        self.stop_inner(false).await
    }

    pub(super) async fn stop_immediately(&mut self) -> Result<()> {
        self.stop_inner(true).await
    }

    fn untrack(&mut self) {
        if let Some(slot) = self.slot.take() {
            self.children.remove(slot, self.child_id);
        }
    }
    pub(super) fn abandon(mut self) {
        self.kill_group();
        self.untrack();
        kill_group_after_exit(self.child_id);
        let _ = self.child.wait();
    }

    async fn wait_reaped(&mut self, timeout: Duration) -> bool {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            let state = leader(self.child_id);
            if state == Leader::Exited {
                kill_exited_group_paced(self.child_id).await;
            }
            let done = if state == Leader::Running {
                false
            } else if let Some(slot) = self.slot {
                self.children
                    .poll(slot, self.child_id, || match self.child.try_wait() {
                        Ok(Some(_)) => true,
                        Err(error) if error.raw_os_error() == Some(libc::ECHILD) => true,
                        _ => false,
                    })
            } else {
                matches!(self.child.try_wait(), Ok(Some(_)))
            };
            if done {
                self.slot = None;
                self.pgid = None;
                return true;
            }
            if tokio::time::Instant::now() >= deadline {
                return false;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    pub(super) async fn reap(&mut self) {
        loop {
            let _ = self.child.kill();
            if self.wait_reaped(Duration::from_secs(2)).await {
                return;
            }
        }
    }

    async fn stop_inner(&mut self, immediate: bool) -> Result<()> {
        self.stdin.take();
        if !immediate {
            let deadline = tokio::time::Instant::now() + Duration::from_secs(1);
            let _ = tokio::time::timeout_at(deadline, self.stdout.drain()).await;
            tokio::time::sleep_until(deadline).await;
        }
        self.kill_and_reap().await
    }

    async fn kill_and_reap(&mut self) -> Result<()> {
        if let Some(pgid) = self.pgid {
            kill_group_paced(pgid).await;
            self.pgid = None;
            let _ = self.child.kill();
        }
        #[cfg(test)]
        {
            let gate = REAP_GATE.lock().unwrap().take();
            if let Some((entered, release)) = gate {
                let _ = entered.send(());
                let _ = release.await;
            }
        }
        for _ in 0..2 {
            if self.wait_reaped(Duration::from_secs(2)).await {
                return Ok(());
            }
            let _ = self.child.kill();
        }
        bail!("agy process cleanup could not be confirmed; restart the service")
    }

    fn kill_group(&mut self) {
        if let Some(pgid) = self.pgid.take() {
            kill_groups(&[pgid]);
            let _ = self.child.kill();
        }
    }
}

fn validate_envelope(message: &Value) -> Result<()> {
    let object = message
        .as_object()
        .ok_or_else(|| anyhow!("invalid ACP envelope"))?;
    if object.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        bail!("invalid ACP envelope");
    }
    if let Some(id) = object.get("id")
        && !(id.is_string() || id.is_i64() || id.is_u64())
    {
        bail!("invalid ACP envelope");
    }
    if let Some(method) = object.get("method") {
        if !method.is_string() || object.contains_key("result") || object.contains_key("error") {
            bail!("invalid ACP envelope");
        }
    } else {
        if !object.contains_key("id")
            || object.contains_key("result") == object.contains_key("error")
        {
            bail!("invalid ACP envelope");
        }
        if let Some(error) = object.get("error")
            && (error.get("code").and_then(Value::as_i64).is_none()
                || error.get("message").and_then(Value::as_str).is_none())
        {
            bail!("invalid ACP envelope");
        }
    }
    Ok(())
}

impl Drop for Client {
    fn drop(&mut self) {
        self.kill_group();
        let review = std::sync::Arc::new(std::sync::Mutex::new(self.review.take()));
        if let Some(slot) = self.slot.take() {
            let children = self.children.clone();
            let id = self.child_id;
            let permit = self.permit.take();
            let worker_permit = permit.clone();
            let worker_review = review.clone();
            children.remove(slot, id);
            let wait = move || {
                kill_group_after_exit(id);
                let mut status = 0;
                loop {
                    let result = unsafe { libc::waitpid(id as libc::pid_t, &mut status, 0) };
                    if result >= 0
                        || std::io::Error::last_os_error().raw_os_error() != Some(libc::EINTR)
                    {
                        break;
                    }
                }
            };
            if std::thread::Builder::new()
                .spawn(move || {
                    let _permit = worker_permit;
                    wait();
                    drop(
                        worker_review
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .take(),
                    );
                })
                .is_err()
            {
                wait();
                drop(review.lock().unwrap_or_else(|e| e.into_inner()).take());
            }
            drop(permit);
        } else {
            drop(review.lock().unwrap_or_else(|e| e.into_inner()).take());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn bypass_adds_skip_permissions_argument() {
        assert_eq!(
            Launch::Bypass.arguments().unwrap(),
            ["acp", "--sandbox", "--dangerously-skip-permissions"]
        );
        assert_eq!(
            Launch::Interactive.arguments().unwrap(),
            ["acp", "--sandbox"]
        );
    }

    #[tokio::test]
    async fn child_exit_is_reaped_and_stop_reaps_running_child() {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("agy");
        std::fs::write(&program, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
        let mut client = Client::start(&program, &File::open(dir.path()).unwrap(), true).unwrap();
        assert!(client.wait_reaped(Duration::from_secs(30)).await);
        std::fs::write(&program, "#!/bin/sh\nexec /bin/sleep 20\n").unwrap();
        let mut client = Client::start(&program, &File::open(dir.path()).unwrap(), true).unwrap();
        let pid = client.child.id();
        client.stop().await.unwrap();
        assert_ne!(unsafe { libc::kill(pid as libc::pid_t, 0) }, 0);
    }

    #[tokio::test]
    async fn stop_drains_output_during_grace() {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("agy");
        std::fs::write(
            &program,
            r##"#!/usr/bin/python3
import os
os.set_blocking(1, False)
chunk = b'x' * 4096
while True:
    try:
        os.write(1, chunk)
    except BlockingIOError:
        if len(chunk) == 1:
            break
        chunk = b'x'
with open('ready', 'w') as marker:
    marker.write('ready')
os.set_blocking(1, True)
os.write(1, b'x')
with open('finished', 'w') as marker:
    marker.write('done')
"##,
        )
        .unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
        let mut client = Client::start(&program, &File::open(dir.path()).unwrap(), true).unwrap();
        tokio::time::timeout(crate::test_watchdog::TEST_WATCHDOG, async {
            while !dir.path().join("ready").exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        client.stop().await.unwrap();
        assert!(dir.path().join("finished").exists());
    }

    #[tokio::test]
    async fn cancelled_send_invalidates_connection() {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("agy");
        std::fs::write(&program, "#!/bin/sh\nexec /bin/sleep 20\n").unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
        let mut client = Client::start(&program, &File::open(dir.path()).unwrap(), true).unwrap();
        {
            let payload = json!("x".repeat(512 * 1024));
            let mut send = std::pin::pin!(client.send(&payload));
            let ready = std::future::poll_fn(|cx| {
                std::task::Poll::Ready(std::future::Future::poll(send.as_mut(), cx).is_ready())
            })
            .await;
            assert!(!ready);
        }
        let error = client.send(&json!({})).await.unwrap_err();
        assert_eq!(error.to_string(), "agy stdin closed");
        client.stop().await.unwrap();
    }

    #[tokio::test]
    async fn call_rejects_invalid_envelope() {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("agy");
        std::fs::write(
            &program,
            "#!/bin/sh\nread line\nprintf '%s\\n' '{\"id\":1,\"result\":{}}'\n",
        )
        .unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
        let mut client = Client::start(&program, &File::open(dir.path()).unwrap(), true).unwrap();
        assert!(client.call("initialize", json!({})).await.is_err());
        client.stop().await.unwrap();
    }

    #[tokio::test]
    async fn send_times_out_when_child_does_not_read() {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("agy");
        std::fs::write(&program, "#!/bin/sh\nexec /bin/sleep 20\n").unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
        let mut client = Client::start(&program, &File::open(dir.path()).unwrap(), true).unwrap();
        let outcome = tokio::time::timeout(
            crate::test_watchdog::TEST_WATCHDOG,
            client.send(&json!("x".repeat(512 * 1024))),
        )
        .await;
        assert!(outcome.is_ok());
        assert!(outcome.unwrap().is_err());
        client.stop().await.unwrap();
    }

    #[tokio::test]
    async fn lifecycle_cancels_permission_even_in_bypass() {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("agy");
        std::fs::write(&program, r##"#!/bin/sh
read line
printf '%s\n' '{"jsonrpc":"2.0","id":42,"method":"session/request_permission","params":{"options":[{"kind":"allow_once","optionId":"yes"}]}}'
read answer
case "$answer" in *cancelled*) result=true;; *) result=false;; esac
printf '{"jsonrpc":"2.0","id":1,"result":{"cancelled":%s}}\n' "$result"
"##).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
        for review in [false, true] {
            let mut client =
                Client::start(&program, &File::open(dir.path()).unwrap(), review).unwrap();
            assert_eq!(
                client.call("session/close", json!({})).await.unwrap()["cancelled"],
                true
            );
            client.stop().await.unwrap();
        }
    }

    #[tokio::test]
    async fn dropping_a_session_load_call_stops_replay_suppression() {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("agy");
        std::fs::write(&program, "#!/bin/sh\nexec /bin/sleep 20\n").unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
        let mut client = Client::start(&program, &File::open(dir.path()).unwrap(), true).unwrap();
        let outcome = tokio::time::timeout(
            Duration::from_millis(200),
            client.call("session/load", json!({})),
        )
        .await;
        assert!(outcome.is_err());
        assert!(!client.replaying.load(std::sync::atomic::Ordering::SeqCst));
        client.stop_immediately().await.unwrap();
    }

    #[tokio::test]
    async fn call_handles_interleaved_requests_and_updates() {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("agy");
        std::fs::write(&program, "#!/bin/sh\nread line\nprintf '%s\\n' '{\"jsonrpc\":\"2.0\",\"method\":\"session/update\",\"params\":{}}' '{\"jsonrpc\":\"2.0\",\"id\":42,\"method\":\"session/request_permission\",\"params\":{}}'\nread answer\nprintf '%s\\n' '{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"ok\":true}}'\n").unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
        let mut client = Client::start(&program, &File::open(dir.path()).unwrap(), true).unwrap();
        assert_eq!(
            client.call("initialize", json!({})).await.unwrap(),
            json!({"ok":true})
        );
        client.stop().await.unwrap();
    }
}
