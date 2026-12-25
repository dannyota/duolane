use crate::account_store::store;
use serde::Deserialize;
use serde_json::value::RawValue;
use std::io::Read;
use std::os::unix::fs::MetadataExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use zeroize::Zeroize;

const LIMIT: usize = 64 * 1024;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum LookupError {
    Fallback,
    Failure,
}

struct SecretBytes(Vec<u8>);

impl Zeroize for SecretBytes {
    fn zeroize(&mut self) {
        self.0.zeroize();
    }
}

impl Drop for SecretBytes {
    fn drop(&mut self) {
        self.zeroize();
    }
}

struct Token(SecretBytes);

impl Token {
    fn access_token(&self) -> &str {
        std::str::from_utf8(&self.0.0).unwrap_or("")
    }
}

#[derive(Deserialize)]
struct Envelope<'a> {
    #[serde(rename = "claudeAiOauth", borrow)]
    oauth: Option<&'a RawValue>,
}

#[derive(Deserialize)]
struct OAuth<'a> {
    #[serde(rename = "accessToken", borrow)]
    access_token: Option<&'a RawValue>,
    #[serde(rename = "expiresAt", borrow)]
    expires_at: Option<&'a RawValue>,
    #[serde(borrow)]
    scopes: Option<&'a RawValue>,
}

fn selected<'a, T: Deserialize<'a>>(raw: &'a str) -> Result<T, LookupError> {
    serde_json::from_str(raw).map_err(|error| {
        if error.to_string().starts_with("duplicate field ") {
            LookupError::Failure
        } else {
            LookupError::Fallback
        }
    })
}

fn parse(bytes: Vec<u8>, now_ms: u64) -> Result<Token, LookupError> {
    let bytes = SecretBytes(bytes);
    if bytes.0.len() > LIMIT {
        return Err(LookupError::Failure);
    }
    let raw: &RawValue = serde_json::from_slice(&bytes.0).map_err(|_| LookupError::Failure)?;
    let envelope: Envelope<'_> = selected(raw.get())?;
    let oauth: OAuth<'_> = selected(envelope.oauth.ok_or(LookupError::Fallback)?.get())?;
    let expiry: u64 = selected(oauth.expires_at.ok_or(LookupError::Fallback)?.get())?;
    let scopes: Vec<String> = selected(oauth.scopes.ok_or(LookupError::Fallback)?.get())?;
    if expiry <= now_ms || !scopes.iter().any(|scope| scope == "user:profile") {
        return Err(LookupError::Fallback);
    }
    let token: String = selected(oauth.access_token.ok_or(LookupError::Fallback)?.get())?;
    if token.is_empty() {
        return Err(LookupError::Fallback);
    }
    Ok(Token(SecretBytes(token.into_bytes())))
}

fn service(path: &Path, default: bool) -> Option<String> {
    let path = path.to_str()?;
    if !path.is_ascii() || !Path::new(path).is_absolute() {
        return None;
    }
    let mut result = String::from("Claude Code-credentials");
    if !default {
        let hash = ring::digest::digest(&ring::digest::SHA256, path.as_bytes());
        for byte in &hash.as_ref()[..4] {
            use std::fmt::Write;
            write!(result, "{byte:02x}").ok()?;
        }
        result.insert("Claude Code-credentials".len(), '-');
    }
    Some(result)
}

fn sanitize_account(account: Option<&str>) -> String {
    account
        .filter(|s| {
            !s.is_empty()
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        })
        .unwrap_or("claude-code-user")
        .to_owned()
}

fn account() -> String {
    let user = std::env::var_os("USER").filter(|s| !s.is_empty());
    if let Some(user) = user {
        return sanitize_account(user.to_str());
    }
    let mut pwd = std::mem::MaybeUninit::<libc::passwd>::uninit();
    let mut buffer = vec![0u8; 16384];
    let mut result = std::ptr::null_mut();
    let status = unsafe {
        libc::getpwuid_r(
            libc::getuid(),
            pwd.as_mut_ptr(),
            buffer.as_mut_ptr().cast(),
            buffer.len(),
            &mut result,
        )
    };
    if status != 0 || result.is_null() || unsafe { (*result).pw_name.is_null() } {
        return sanitize_account(None);
    }
    let name = unsafe { std::ffi::CStr::from_ptr((*result).pw_name) }
        .to_str()
        .ok();
    sanitize_account(name)
}

fn same_file(a: &std::fs::Metadata, b: &std::fs::Metadata) -> bool {
    a.dev() == b.dev()
        && a.ino() == b.ino()
        && a.mode() == b.mode()
        && a.uid() == b.uid()
        && a.nlink() == b.nlink()
        && a.size() == b.size()
        && a.mtime() == b.mtime()
        && a.mtime_nsec() == b.mtime_nsec()
        && a.ctime() == b.ctime()
        && a.ctime_nsec() == b.ctime_nsec()
}

fn file_error(error: anyhow::Error) -> LookupError {
    if error
        .downcast_ref::<rustix::io::Errno>()
        .is_some_and(|e| *e == rustix::io::Errno::ACCESS || *e == rustix::io::Errno::PERM)
        || error
            .downcast_ref::<std::io::Error>()
            .is_some_and(|e| e.kind() == std::io::ErrorKind::PermissionDenied)
    {
        LookupError::Fallback
    } else {
        LookupError::Failure
    }
}

fn read_file(path: &Path, cancelled: &AtomicBool) -> Result<SecretBytes, LookupError> {
    if cancelled.load(Ordering::Relaxed) {
        return Err(LookupError::Failure);
    }
    let dir = store::checked_dir(path, false)
        .map_err(file_error)?
        .ok_or(LookupError::Fallback)?;
    let before_dir = dir.metadata().map_err(|_| LookupError::Failure)?;
    let mut file = store::open_existing_private_readonly(&dir, ".credentials.json")
        .map_err(file_error)?
        .ok_or(LookupError::Fallback)?;
    let before = file.metadata().map_err(|_| LookupError::Failure)?;
    let mut bytes = SecretBytes(Vec::with_capacity(LIMIT + 1));
    let mut buffer = SecretBytes(vec![0; 4096]);
    loop {
        if cancelled.load(Ordering::Relaxed) {
            return Err(LookupError::Failure);
        }
        let remaining = LIMIT + 1 - bytes.0.len();
        let count = file
            .read(&mut buffer.0[..remaining.min(4096)])
            .map_err(|_| LookupError::Fallback)?;
        if count == 0 {
            break;
        }
        bytes.0.extend_from_slice(&buffer.0[..count]);
        buffer.0.as_mut_slice().zeroize();
        if bytes.0.len() > LIMIT {
            return Err(LookupError::Failure);
        }
    }
    let after = file.metadata().map_err(|_| LookupError::Failure)?;
    let current = store::open_existing_private_readonly(&dir, ".credentials.json")
        .map_err(|_| LookupError::Failure)?
        .ok_or(LookupError::Failure)?;
    let current_dir = store::checked_dir(path, false)
        .map_err(|_| LookupError::Failure)?
        .ok_or(LookupError::Failure)?;
    let after_dir = current_dir.metadata().map_err(|_| LookupError::Failure)?;
    if bytes.0.len() > LIMIT
        || cancelled.load(Ordering::Relaxed)
        || !same_file(&before, &after)
        || !same_file(
            &after,
            &current.metadata().map_err(|_| LookupError::Failure)?,
        )
        || before_dir.dev() != after_dir.dev()
        || before_dir.ino() != after_dir.ino()
    {
        return Err(LookupError::Failure);
    }
    Ok(bytes)
}

enum KeychainResult {
    Found(SecretBytes),
    Missing,
    Unavailable,
}

fn keychain(
    command: &Path,
    account: &str,
    service: &str,
    cancelled: &AtomicBool,
) -> Result<KeychainResult, LookupError> {
    keychain_with(
        command,
        account,
        service,
        cancelled,
        Instant::now,
        |_, _| {
            std::thread::sleep(Duration::from_millis(10));
        },
    )
}

fn keychain_with(
    command: &Path,
    account: &str,
    service: &str,
    cancelled: &AtomicBool,
    mut now: impl FnMut() -> Instant,
    mut wait: impl FnMut(bool, u32),
) -> Result<KeychainResult, LookupError> {
    if cancelled.load(Ordering::Relaxed) {
        return Err(LookupError::Failure);
    }
    let deadline = now() + Duration::from_secs(5);
    let mut child = Command::new(command)
        .args(["find-generic-password", "-a", account, "-w", "-s", service])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .map_err(|_| LookupError::Fallback)?;
    let pid = rustix::process::Pid::from_raw(child.id() as i32);
    let result = (|| {
        let mut stdout = child.stdout.take().ok_or(LookupError::Failure)?;
        rustix::fs::fcntl_setfl(&stdout, rustix::fs::OFlags::NONBLOCK)
            .map_err(|_| LookupError::Failure)?;
        let mut bytes = SecretBytes(Vec::with_capacity(LIMIT + 1));
        let mut buffer = SecretBytes(vec![0; 4096]);
        let mut eof = false;
        loop {
            if cancelled.load(Ordering::Relaxed) {
                return Err(LookupError::Failure);
            }
            if now() >= deadline {
                return Ok(KeychainResult::Unavailable);
            }
            if !eof {
                let remaining = LIMIT + 1 - bytes.0.len();
                match stdout.read(&mut buffer.0[..remaining.min(4096)]) {
                    Ok(0) => eof = true,
                    Ok(n) => {
                        bytes.0.extend_from_slice(&buffer.0[..n]);
                        buffer.0.as_mut_slice().zeroize();
                        if bytes.0.len() > LIMIT {
                            return Err(LookupError::Failure);
                        }
                    }
                    Err(e)
                        if e.kind() == std::io::ErrorKind::WouldBlock
                            || e.kind() == std::io::ErrorKind::Interrupted => {}
                    Err(_) => return Err(LookupError::Failure),
                }
            }
            if eof {
                let pid = pid.ok_or(LookupError::Failure)?;
                let status = rustix::process::waitid(
                    rustix::process::WaitId::Pid(pid),
                    rustix::process::WaitIdOptions::EXITED
                        | rustix::process::WaitIdOptions::NOHANG
                        | rustix::process::WaitIdOptions::NOWAIT,
                )
                .map_err(|_| LookupError::Failure)?;
                if let Some(status) = status {
                    return if status.exit_status() == Some(0) {
                        Ok(KeychainResult::Found(bytes))
                    } else if status.exit_status() == Some(44) {
                        Ok(KeychainResult::Missing)
                    } else {
                        Ok(KeychainResult::Unavailable)
                    };
                }
            }
            wait(eof, child.id());
        }
    })();
    if let Some(pid) = pid {
        let _ = rustix::process::kill_process_group(pid, rustix::process::Signal::KILL);
    }
    let _ = child.wait();
    result
}

#[derive(Clone)]
enum Source {
    File(PathBuf),
    Keychain { account: String, service: String },
}

pub(super) struct Credential {
    token: Token,
    source: Source,
}

impl Credential {
    pub(super) fn access_token(&self) -> &str {
        self.token.access_token()
    }
    pub(super) fn unchanged(&self, cancelled: &AtomicBool) -> Result<bool, LookupError> {
        let current = read_source(&self.source, cancelled)?;
        Ok(self.token.0.0 == current.0.0)
    }
}

fn read_source(source: &Source, cancelled: &AtomicBool) -> Result<Token, LookupError> {
    let mut bytes = match source {
        Source::File(path) => read_file(path, cancelled)?,
        Source::Keychain { account, service } => {
            match keychain(Path::new("/usr/bin/security"), account, service, cancelled)? {
                KeychainResult::Found(bytes) => bytes,
                _ => return Err(LookupError::Fallback),
            }
        }
    };
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| LookupError::Failure)?
        .as_millis();
    let now = u64::try_from(now).map_err(|_| LookupError::Failure)?;
    parse(std::mem::take(&mut bytes.0), now)
}

pub(super) fn lookup(
    path: &Path,
    default: bool,
    cancelled: &AtomicBool,
) -> Result<Credential, LookupError> {
    if cancelled.load(Ordering::Relaxed) {
        return Err(LookupError::Failure);
    }
    if default
        && crate::paths::home_dir()
            .ok()
            .map(|home| home.join(".claude"))
            .as_deref()
            != Some(path)
    {
        return Err(LookupError::Failure);
    }
    if [
        "CLAUDE_SECURESTORAGE_CONFIG_DIR",
        "CLAUDE_CODE_CUSTOM_OAUTH_URL",
        "CLAUDE_CODE_OAUTH_CLIENT_ID",
    ]
    .iter()
    .any(|name| std::env::var_os(name).is_some())
    {
        return Err(LookupError::Failure);
    }
    let service = service(path, default).ok_or(LookupError::Fallback)?;
    let source = if cfg!(target_os = "macos") {
        let account = account();
        match keychain(
            Path::new("/usr/bin/security"),
            &account,
            &service,
            cancelled,
        )? {
            KeychainResult::Found(mut bytes) => {
                let now = u64::try_from(
                    SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .map_err(|_| LookupError::Failure)?
                        .as_millis(),
                )
                .map_err(|_| LookupError::Failure)?;
                let token = parse(std::mem::take(&mut bytes.0), now)?;
                return Ok(Credential {
                    token,
                    source: Source::Keychain { account, service },
                });
            }
            KeychainResult::Missing => Source::File(path.to_owned()),
            KeychainResult::Unavailable => return Err(LookupError::Fallback),
        }
    } else if cfg!(target_os = "linux") {
        Source::File(path.to_owned())
    } else {
        return Err(LookupError::Fallback);
    };
    let token = read_source(&source, cancelled)?;
    Ok(Credential { token, source })
}

#[cfg(test)]
#[path = "usage_credentials_tests.rs"]
mod tests;
