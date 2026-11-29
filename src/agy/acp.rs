use super::wire;
use anyhow::{Result, anyhow, bail};
use serde_json::{Value, json};
use std::{
    fs::File,
    os::unix::process::CommandExt,
    path::Path,
    process::{Child, Command, Stdio},
    time::Duration,
};
use tokio::process::{ChildStdin, ChildStdout};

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
}

impl Client {
    pub(super) fn start(program: &Path, cwd: &File) -> Result<Self> {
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
        command
            .args(["acp", "--sandbox"])
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .process_group(0);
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
            std::env::join_paths(paths)
                .unwrap_or_else(|_| std::ffi::OsString::from("/usr/bin:/bin"))
        };
        command.env("PATH", path);
        let mut child = command
            .spawn()
            .map_err(|_| anyhow!("failed to start agy"))?;
        let pgid = Some(child.id());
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
                unsafe {
                    libc::kill(-(child.id() as libc::pid_t), libc::SIGKILL);
                }
                let _ = child.kill();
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
        })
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
        let message = self
            .stdout
            .next()
            .await?
            .ok_or_else(|| anyhow!("agy closed stdout"))?;
        validate_envelope(&message)?;
        Ok(message)
    }

    pub(super) async fn call(&mut self, method: &str, params: Value) -> Result<Value> {
        let id = self.next_id();
        tokio::time::timeout(Duration::from_secs(30), async {
            self.send(&json!({"jsonrpc":"2.0", "id":id, "method":method, "params":params})).await?;
            loop {
                let message = self.next().await?;
                if let Some(method) = message.get("method").and_then(Value::as_str) {
                    if let Some(request_id) = message.get("id") {
                        let response = if method == "session/request_permission" {
                            json!({"jsonrpc":"2.0", "id":request_id, "result":{"outcome":{"outcome":"cancelled"}}})
                        } else {
                            json!({"jsonrpc":"2.0", "id":request_id, "error":{"code":-32601,"message":"Method not found"}})
                        };
                        self.send(&response).await?;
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
        }).await.map_err(|_| anyhow!("ACP request timed out"))?
    }

    pub(super) async fn stop(&mut self) -> Result<()> {
        self.stop_inner(false).await
    }

    pub(super) async fn stop_immediately(&mut self) -> Result<()> {
        self.stop_inner(true).await
    }

    async fn wait_reaped(&mut self, timeout: Duration) -> bool {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            match self.child.try_wait() {
                Ok(Some(_)) => return true,
                Err(error) if error.raw_os_error() == Some(libc::ECHILD) => return true,
                _ => (),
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
        if self.kill_group().is_err() {
            let _ = self.child.kill();
        }
        for _ in 0..2 {
            if self.wait_reaped(Duration::from_secs(2)).await {
                return Ok(());
            }
            let _ = self.child.kill();
        }
        bail!("agy process cleanup could not be confirmed; restart the service")
    }

    fn kill_group(&mut self) -> std::io::Result<()> {
        if let Some(pgid) = self.pgid.take()
            && unsafe { libc::kill(-(pgid as libc::pid_t), libc::SIGKILL) } != 0
        {
            return Err(std::io::Error::last_os_error());
        }
        Ok(())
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
        if self.kill_group().is_err() {
            let _ = self.child.kill();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::os::unix::fs::PermissionsExt;

    #[tokio::test]
    async fn child_exit_is_reaped_and_stop_reaps_running_child() {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("agy");
        std::fs::write(&program, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
        let mut client = Client::start(&program, &File::open(dir.path()).unwrap()).unwrap();
        assert!(client.wait_reaped(Duration::from_secs(2)).await);
        std::fs::write(&program, "#!/bin/sh\nexec /bin/sleep 20\n").unwrap();
        let mut client = Client::start(&program, &File::open(dir.path()).unwrap()).unwrap();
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
            "#!/bin/sh\nread line\n/usr/bin/head -c 262144 /dev/zero\nprintf done > finished\n",
        )
        .unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
        let mut client = Client::start(&program, &File::open(dir.path()).unwrap()).unwrap();
        client.stop().await.unwrap();
        assert!(dir.path().join("finished").exists());
    }

    #[tokio::test]
    async fn cancelled_send_invalidates_connection() {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("agy");
        std::fs::write(&program, "#!/bin/sh\nexec /bin/sleep 20\n").unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
        let mut client = Client::start(&program, &File::open(dir.path()).unwrap()).unwrap();
        assert!(
            tokio::time::timeout(
                Duration::from_millis(100),
                client.send(&json!("x".repeat(512 * 1024)))
            )
            .await
            .is_err()
        );
        assert!(
            tokio::time::timeout(Duration::from_millis(100), client.send(&json!({})))
                .await
                .unwrap()
                .is_err()
        );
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
        let mut client = Client::start(&program, &File::open(dir.path()).unwrap()).unwrap();
        assert!(client.call("initialize", json!({})).await.is_err());
        client.stop().await.unwrap();
    }

    #[tokio::test]
    async fn send_times_out_when_child_does_not_read() {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("agy");
        std::fs::write(&program, "#!/bin/sh\nexec /bin/sleep 20\n").unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
        let mut client = Client::start(&program, &File::open(dir.path()).unwrap()).unwrap();
        let outcome = tokio::time::timeout(
            Duration::from_secs(4),
            client.send(&json!("x".repeat(512 * 1024))),
        )
        .await;
        assert!(outcome.is_ok());
        assert!(outcome.unwrap().is_err());
        client.stop().await.unwrap();
    }

    #[tokio::test]
    async fn call_handles_interleaved_requests_and_updates() {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("agy");
        std::fs::write(&program, "#!/bin/sh\nread line\nprintf '%s\\n' '{\"jsonrpc\":\"2.0\",\"method\":\"session/update\",\"params\":{}}' '{\"jsonrpc\":\"2.0\",\"id\":42,\"method\":\"session/request_permission\",\"params\":{}}'\nread answer\nprintf '%s\\n' '{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"ok\":true}}'\n").unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
        let mut client = Client::start(&program, &File::open(dir.path()).unwrap()).unwrap();
        assert_eq!(
            client.call("initialize", json!({})).await.unwrap(),
            json!({"ok":true})
        );
        client.stop().await.unwrap();
    }
}
