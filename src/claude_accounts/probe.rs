use super::live_usage::LiveFailure;
use std::io::Read;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const LIFETIME: Duration = Duration::from_secs(60);
const OUTPUT_LIMIT: usize = 64 * 1024;

pub(super) struct ProbeDir(PathBuf);

impl ProbeDir {
    pub(super) fn new() -> Result<Self, LiveFailure> {
        let path = std::env::temp_dir().join(format!("duolane-usage-{}", uuid::Uuid::new_v4()));
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&path)
            .map_err(|_| LiveFailure::NotAvailable)?;
        let mut dir = Self(path);
        dir.0 = std::fs::canonicalize(&dir.0).map_err(|_| LiveFailure::NotAvailable)?;
        Ok(dir)
    }

    pub(super) fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for ProbeDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Output {
    Captured,
    Discarded,
}

pub(super) struct Finished {
    pub(super) success: bool,
    pub(super) output: Vec<u8>,
}

pub(super) struct Probe<'a> {
    pub(super) config: Option<&'a Path>,
    pub(super) output: Output,
    pub(super) cancel: &'a AtomicBool,
    pub(super) started: &'a dyn Fn(),
}

impl Probe<'_> {
    pub(super) fn run(
        &self,
        dir: &ProbeDir,
        mut command: Command,
        mut now: impl FnMut() -> Instant,
        mut wait: impl FnMut(bool, u32),
    ) -> Result<Finished, LiveFailure> {
        let deadline = now() + LIFETIME;
        command
            .current_dir(dir.path())
            .stdin(Stdio::null())
            .stdout(match self.output {
                Output::Captured => Stdio::piped(),
                Output::Discarded => Stdio::null(),
            })
            .stderr(Stdio::null());
        if self.cancel.load(Ordering::Relaxed) {
            return Err(LiveFailure::NotAvailable);
        }
        let mut child = crate::process_group::Children::of_process()
            .spawn(&mut command)
            .map_err(|_| LiveFailure::NotAvailable)?;
        (self.started)();
        let pid = rustix::process::Pid::from_raw(child.id() as i32);
        let mut check = || {
            if self.cancel.load(Ordering::Relaxed) {
                return Err(LiveFailure::NotAvailable);
            }
            if now() >= deadline {
                return Err(LiveFailure::TimedOut);
            }
            Ok(())
        };
        let result = (|| {
            let mut bytes = Vec::new();
            if self.output == Output::Captured {
                let mut stdout = child.stdout().ok_or(LiveFailure::NotAvailable)?;
                rustix::fs::fcntl_setfl(&stdout, rustix::fs::OFlags::NONBLOCK)
                    .map_err(|_| LiveFailure::NotAvailable)?;
                let mut buffer = [0; 4096];
                loop {
                    check()?;
                    match stdout.read(&mut buffer) {
                        Ok(0) => break,
                        Ok(n) => {
                            if bytes.len() + n > OUTPUT_LIMIT {
                                return Err(LiveFailure::NotAvailable);
                            }
                            bytes.extend_from_slice(&buffer[..n]);
                        }
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                            wait(false, child.id())
                        }
                        Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                        Err(_) => return Err(LiveFailure::NotAvailable),
                    }
                }
            }
            loop {
                check()?;
                let pid = pid.ok_or(LiveFailure::NotAvailable)?;
                match rustix::process::waitid(
                    rustix::process::WaitId::Pid(pid),
                    rustix::process::WaitIdOptions::EXITED
                        | rustix::process::WaitIdOptions::NOHANG
                        | rustix::process::WaitIdOptions::NOWAIT,
                ) {
                    Ok(Some(status)) => {
                        return Ok(Finished {
                            success: status.exit_status() == Some(0),
                            output: bytes,
                        });
                    }
                    Ok(None) => wait(true, child.id()),
                    Err(_) => return Err(LiveFailure::NotAvailable),
                }
            }
        })();
        drop(child);
        if let Some(home) = std::env::var_os("HOME") {
            super::live_usage::remove_probe_project(Path::new(&home), self.config, dir.path());
        }
        result
    }
}
