use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, anyhow, ensure};
use serde::Deserialize;
#[cfg(any(target_os = "macos", target_os = "linux"))]
use zeroize::Zeroize;

pub const MAX_LOGIN_FILE_BYTES: u64 = 64 * 1024;
pub const EXPIRY_MARGIN: Duration = Duration::from_secs(120);
const RENEWAL_FLOOR: Duration = Duration::from_secs(60);
const UNIFIED_FILE: &str = "antigravity-oauth-token-unified";
const LEGACY_FILE: &str = "antigravity-oauth-token";

pub const LOGIN_REQUIRED: &str = "Run duolane gemini auth login, then retry.";

pub struct GeminiLogin {
    access_token: String,
    expires_at: SystemTime,
}

impl GeminiLogin {
    pub fn access_token(&self) -> &str {
        &self.access_token
    }

    pub fn expires_at(&self) -> SystemTime {
        self.expires_at
    }

    pub fn expires_within(&self, margin: Duration) -> bool {
        let deadline = SystemTime::now()
            .checked_add(margin)
            .unwrap_or(SystemTime::UNIX_EPOCH);
        self.expires_at <= deadline
    }
}

impl Clone for GeminiLogin {
    fn clone(&self) -> Self {
        Self {
            access_token: self.access_token.clone(),
            expires_at: self.expires_at,
        }
    }
}

impl std::fmt::Debug for GeminiLogin {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("GeminiLogin([REDACTED])")
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
impl Drop for GeminiLogin {
    fn drop(&mut self) {
        self.access_token.zeroize();
    }
}

#[derive(Default, Deserialize)]
struct LoginFile {
    #[serde(default)]
    token: Option<LoginToken>,
    #[serde(default)]
    access_token: Option<String>,
    #[serde(default, alias = "expiresAt", alias = "expires_at")]
    expiry: Option<serde_json::Value>,
}

#[derive(Default, Deserialize)]
struct LoginToken {
    #[serde(default)]
    access_token: Option<String>,
    #[serde(default, alias = "expiresAt", alias = "expires_at")]
    expiry: Option<serde_json::Value>,
}

pub fn login_dir() -> Result<PathBuf> {
    Ok(crate::paths::home_dir()?
        .join(".gemini")
        .join("antigravity-cli"))
}

pub fn login_file_path() -> Result<PathBuf> {
    let dir = login_dir()?;
    let candidates = candidate_paths(&dir);
    for path in &candidates {
        if std::fs::symlink_metadata(path).is_ok() {
            return Ok(path.clone());
        }
    }
    Ok(candidates
        .into_iter()
        .next()
        .unwrap_or_else(|| dir.join(LEGACY_FILE)))
}

pub fn load_login() -> Result<Option<GeminiLogin>> {
    load_login_in(&login_dir()?)
}

fn load_login_in(dir: &Path) -> Result<Option<GeminiLogin>> {
    for path in candidate_paths(dir) {
        if let Some(login) = read_login_at(&path)? {
            return Ok(Some(login));
        }
    }
    Ok(None)
}

fn unified_login_disabled() -> bool {
    std::env::var("AGY_UNIFIED_LOGIN")
        .ok()
        .is_some_and(|value| {
            matches!(
                value.trim().to_ascii_lowercase().as_str(),
                "0" | "false" | "no" | "off"
            )
        })
}

fn candidate_paths(dir: &Path) -> Vec<PathBuf> {
    let names = if unified_login_disabled() {
        [LEGACY_FILE, UNIFIED_FILE]
    } else {
        [UNIFIED_FILE, LEGACY_FILE]
    };
    names.into_iter().map(|name| dir.join(name)).collect()
}

pub fn read_login_at(path: &Path) -> Result<Option<GeminiLogin>> {
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = path;
        return Ok(None);
    }
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        let parent = path.parent().context("login path has no parent")?;
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .context("login path has no file name")?;
        let dir = crate::account_store::store::checked_dir(parent, false)
            .context("check login directory ownership, permissions and symlinks")?;
        let Some(dir) = dir else {
            return Ok(None);
        };
        let file = crate::account_store::store::open_existing_private_readonly(&dir, name)
            .context("check login file ownership, permissions and type")?;
        let Some(file) = file else {
            return Ok(None);
        };
        let mut bytes = Vec::new();
        let parsed = (|| -> Result<Option<GeminiLogin>> {
            file.take(MAX_LOGIN_FILE_BYTES + 1)
                .read_to_end(&mut bytes)
                .context("read login file")?;
            ensure!(
                bytes.len() as u64 <= MAX_LOGIN_FILE_BYTES,
                "login file exceeds size limit"
            );
            parse_login(&bytes).map(Some)
        })();
        bytes.zeroize();
        parsed
    }
}

fn parse_login(bytes: &[u8]) -> Result<GeminiLogin> {
    let file: LoginFile =
        serde_json::from_slice(bytes).map_err(|_| anyhow!("invalid login file"))?;
    let (access_token, expiry) = match file.token {
        Some(token) => (token.access_token, token.expiry),
        None => (file.access_token, file.expiry),
    };
    let access_token = access_token.context("login file has no access token")?;
    ensure!(!access_token.is_empty(), "login file has no access token");
    ensure!(
        !access_token.chars().any(char::is_control),
        "invalid login file"
    );
    let expiry = expiry
        .as_ref()
        .and_then(parse_expiry)
        .context("login file has no valid expiry")?;
    Ok(GeminiLogin {
        access_token,
        expires_at: expiry,
    })
}

fn parse_expiry(value: &serde_json::Value) -> Option<SystemTime> {
    match value {
        serde_json::Value::Number(number) => {
            let raw = number.as_u64()?;
            let millis = if raw >= 100_000_000_000 {
                raw
            } else {
                raw.checked_mul(1000)?
            };
            UNIX_EPOCH.checked_add(Duration::from_millis(millis))
        }
        serde_json::Value::String(text) => {
            let parsed =
                time::OffsetDateTime::parse(text, &time::format_description::well_known::Rfc3339)
                    .ok()?;
            let delta = parsed - time::OffsetDateTime::UNIX_EPOCH;
            if delta.is_negative() {
                UNIX_EPOCH.checked_sub(delta.unsigned_abs())
            } else {
                UNIX_EPOCH.checked_add(delta.unsigned_abs())
            }
        }
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoginError {
    Required,
    Unavailable,
}

impl LoginError {
    pub fn message(self) -> &'static str {
        match self {
            Self::Required => LOGIN_REQUIRED,
            Self::Unavailable => "Gemini login file could not be read",
        }
    }
}

#[derive(Default)]
struct AuthState {
    last_renewal: Option<Instant>,
}

#[derive(Clone)]
pub struct AuthManager {
    dir: PathBuf,
    program: Option<PathBuf>,
    state: Arc<Mutex<AuthState>>,
    renewal: Arc<tokio::sync::Mutex<()>>,
}

impl AuthManager {
    pub fn from_environment() -> Self {
        let dir = login_dir().unwrap_or_else(|_| PathBuf::from(LEGACY_FILE));
        #[cfg(unix)]
        let program = crate::agy::find_program();
        #[cfg(not(unix))]
        let program = None;
        Self {
            dir,
            program,
            state: Arc::new(Mutex::new(AuthState::default())),
            renewal: Arc::new(tokio::sync::Mutex::new(())),
        }
    }

    #[cfg(test)]
    pub(crate) fn with_dir(dir: PathBuf, program: Option<PathBuf>) -> Self {
        Self {
            dir,
            program,
            state: Arc::new(Mutex::new(AuthState::default())),
            renewal: Arc::new(tokio::sync::Mutex::new(())),
        }
    }

    fn load_stamp(&self) -> Result<Option<GeminiLogin>, LoginError> {
        load_login_in(&self.dir).map_err(|_| LoginError::Unavailable)
    }

    pub fn has_login(&self) -> bool {
        load_login_in(&self.dir).is_ok_and(|login| login.is_some())
    }

    pub async fn login(&self) -> Result<GeminiLogin, LoginError> {
        let Some(login) = self.load_stamp()? else {
            return Err(LoginError::Required);
        };
        if !login.expires_within(EXPIRY_MARGIN) {
            return Ok(login);
        }
        self.renew(None).await
    }

    pub async fn renew_after_unauthorized(
        &self,
        rejected_token: &str,
    ) -> Result<Option<GeminiLogin>, LoginError> {
        if let Some(login) = self.load_stamp()?
            && login.access_token() != rejected_token
        {
            return Ok(Some(login));
        }
        match self.renew(Some(rejected_token)).await {
            Ok(login) if login.access_token() != rejected_token => Ok(Some(login)),
            Ok(_) => Ok(None),
            Err(LoginError::Required) => Ok(None),
            Err(error) => Err(error),
        }
    }

    async fn renew(&self, rejected: Option<&str>) -> Result<GeminiLogin, LoginError> {
        let _guard = self.renewal.lock().await;
        let Some(login) = self.load_stamp()? else {
            return Err(LoginError::Required);
        };
        let fresh = rejected.map_or_else(
            || !login.expires_within(EXPIRY_MARGIN),
            |token| login.access_token() != token,
        );
        if fresh {
            return Ok(login);
        }
        let Some(program) = self.program.clone() else {
            return Err(LoginError::Required);
        };
        let allowed = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let now = Instant::now();
            if state
                .last_renewal
                .is_some_and(|last| now.saturating_duration_since(last) < RENEWAL_FLOOR)
            {
                false
            } else {
                state.last_renewal = Some(now);
                true
            }
        };
        if !allowed {
            return Err(LoginError::Required);
        }
        #[cfg(unix)]
        {
            let _ = tokio::task::spawn_blocking(move || {
                crate::agy::live_usage::run_usage_standalone(&program)
            })
            .await;
        }
        #[cfg(not(unix))]
        {
            let _ = program;
        }
        let Some(login) = self.load_stamp()? else {
            return Err(LoginError::Required);
        };
        let usable = rejected.map_or_else(
            || !login.expires_within(EXPIRY_MARGIN),
            |token| login.access_token() != token,
        );
        if usable {
            Ok(login)
        } else {
            Err(LoginError::Required)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};

    fn write_login(dir: &Path, name: &str, body: &[u8], mode: u32) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, body).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
        path
    }

    fn private_dir() -> tempfile::TempDir {
        let dir = tempfile::TempDir::new().unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        dir
    }

    fn expiry_secs(offset: i64) -> i64 {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        now + offset
    }

    fn wrapped(access: &str, expiry: i64) -> String {
        serde_json::json!({
            "token": {
                "access_token": access,
                "token_type": "Bearer",
                "refresh_token": "toy-refresh-secret",
                "expiry": expiry,
                "expires_in": 3599
            },
            "auth_method": "consumer",
            "id_token_email": "toy@example.test"
        })
        .to_string()
    }

    #[test]
    fn valid_wrapped_login_is_read_and_redacted() {
        let dir = private_dir();
        let expiry = expiry_secs(3600);
        let raw = serde_json::json!({
            "token": {
                "access_token": "toy-access",
                "token_type": "Bearer",
                "refresh_token": "toy-refresh-secret",
                "expiry": time::OffsetDateTime::from_unix_timestamp(expiry)
                    .unwrap()
                    .format(&time::format_description::well_known::Rfc3339)
                    .unwrap(),
                "expires_in": 3599
            },
            "auth_method": "consumer",
            "id_token_email": "toy@example.test"
        });
        let path = write_login(dir.path(), "token", raw.to_string().as_bytes(), 0o600);
        let login = read_login_at(&path).unwrap().unwrap();
        assert_eq!(login.access_token(), "toy-access");
        assert_eq!(
            login
                .expires_at()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_secs(),
            expiry as u64
        );
        let debug = format!("{login:?}");
        assert!(!debug.contains("toy-access"));
        assert!(!debug.contains("toy-refresh-secret"));
    }

    #[test]
    fn flat_legacy_login_and_rfc3339_fractional_expiry_are_accepted() {
        let dir = private_dir();
        let expiry = expiry_secs(3600);
        let raw = format!(
            r#"{{"access_token":"toy-flat","refresh_token":"toy-refresh-secret","expiry":"{}"}}"#,
            time::OffsetDateTime::from_unix_timestamp(expiry)
                .unwrap()
                .format(&time::format_description::well_known::Rfc3339)
                .unwrap()
        );
        let path = write_login(dir.path(), "token", raw.as_bytes(), 0o600);
        let login = read_login_at(&path).unwrap().unwrap();
        assert_eq!(login.access_token(), "toy-flat");
        assert_eq!(
            login
                .expires_at()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_secs(),
            expiry as u64
        );
    }

    #[test]
    fn nanosecond_and_offset_expiry_with_real_file_fields_are_accepted() {
        let dir = private_dir();
        let raw = r#"{
            "token": {
                "access_token": "toy-access",
                "token_type": "Bearer",
                "refresh_token": "toy-refresh-secret",
                "expiry": "2099-01-01T00:00:00.123456789Z",
                "expires_in": 3599
            },
            "auth_method": "consumer",
            "unified": true,
            "id_token_email": "toy@example.test"
        }"#;
        let path = write_login(dir.path(), "token", raw.as_bytes(), 0o600);
        let login = read_login_at(&path).unwrap().unwrap();
        assert_eq!(login.access_token(), "toy-access");
        let nanos = login
            .expires_at()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .subsec_nanos();
        assert_eq!(nanos, 123_456_789);

        let offset =
            r#"{"token":{"access_token":"toy-offset","expiry":"2099-01-01T08:00:00.5+08:00"}}"#;
        let path = write_login(dir.path(), "offset", offset.as_bytes(), 0o600);
        let login = read_login_at(&path).unwrap().unwrap();
        assert_eq!(login.access_token(), "toy-offset");
        let nanos = login
            .expires_at()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .subsec_nanos();
        assert_eq!(nanos, 500_000_000);
    }

    #[test]
    fn expires_in_alone_is_not_an_absolute_expiry() {
        let dir = private_dir();
        let raw = r#"{"access_token":"toy-access","expires_in":3599}"#;
        let path = write_login(dir.path(), "expires-in", raw.as_bytes(), 0o600);
        assert!(read_login_at(&path).is_err());
    }

    #[test]
    fn unified_file_is_preferred_and_legacy_is_the_fallback() {
        let dir = private_dir();
        let unified = serde_json::to_vec(&serde_json::json!({
            "token": {"access_token": "toy-unified", "expiry": expiry_secs(3600)}
        }))
        .unwrap();
        let legacy = serde_json::to_vec(&serde_json::json!({
            "token": {"access_token": "toy-legacy", "expiry": expiry_secs(3600)}
        }))
        .unwrap();
        let legacy_path = write_login(dir.path(), LEGACY_FILE, &legacy, 0o600);
        assert_eq!(
            load_login_in(dir.path()).unwrap().unwrap().access_token(),
            "toy-legacy"
        );
        write_login(dir.path(), UNIFIED_FILE, &unified, 0o600);
        assert_eq!(
            load_login_in(dir.path()).unwrap().unwrap().access_token(),
            "toy-unified"
        );
        assert_eq!(
            login_file_path_for_dir(dir.path()),
            dir.path().join(UNIFIED_FILE)
        );
        let _ = legacy_path;
    }

    fn login_file_path_for_dir(dir: &Path) -> PathBuf {
        let candidates = candidate_paths(dir);
        candidates
            .iter()
            .find(|path| std::fs::symlink_metadata(path).is_ok())
            .cloned()
            .unwrap()
    }

    #[test]
    fn missing_login_file_is_none() {
        let dir = private_dir();
        assert!(
            read_login_at(&dir.path().join("missing"))
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn hostile_login_files_are_refused() {
        let dir = private_dir();
        let valid = br#"{"access_token":"toy-access","expires_at":4102444800}"#;
        let wrong_mode = write_login(dir.path(), "group", valid, 0o640);
        assert!(read_login_at(&wrong_mode).is_err());

        let real = write_login(dir.path(), "real", valid, 0o600);
        let link = dir.path().join("link");
        symlink(&real, &link).unwrap();
        assert!(read_login_at(&link).is_err());

        let oversized = format!(
            r#"{{"access_token":"toy-access","expires_at":4102444800,"pad":"{}"}}"#,
            "a".repeat(MAX_LOGIN_FILE_BYTES as usize)
        );
        let big = write_login(dir.path(), "big", oversized.as_bytes(), 0o600);
        assert!(read_login_at(&big).is_err());

        let no_expiry = write_login(
            dir.path(),
            "no-expiry",
            br#"{"access_token":"toy-access"}"#,
            0o600,
        );
        assert!(read_login_at(&no_expiry).is_err());
    }

    #[test]
    fn invalid_login_errors_do_not_expose_refresh_token() {
        let dir = private_dir();
        let bad = write_login(
            dir.path(),
            "bad",
            br#"{"access_token":"toy-access","refresh_token":"toy-refresh-secret","expires_at":"not-a-time"}"#,
            0o600,
        );
        let error = read_login_at(&bad).unwrap_err().to_string();
        assert!(!error.contains("toy-refresh-secret"));
        let parse_error =
            parse_login(br#"{"access_token":"toy-access","refresh_token":"toy-refresh-secret"}"#)
                .unwrap_err()
                .to_string();
        assert!(!parse_error.contains("toy-refresh-secret"));
    }

    #[cfg(unix)]
    fn shell_quote(value: &str) -> String {
        format!("'{}'", value.replace('\'', "'\\''"))
    }

    #[cfg(unix)]
    fn fake_agy(dir: &Path, login_path: &Path, token: &str) -> PathBuf {
        let program = dir.join("agy");
        let token = serde_json::json!({
            "token": {"access_token": token, "expiry": expiry_secs(3600)}
        })
        .to_string();
        let body = format!(
            "#!/bin/sh\nprintf '%s' {} > {}\nprintf '%s' '{{\"status\":\"SUCCESS\",\"num_turns\":0,\"command\":{{\"name\":\"usage\",\"data\":{{\"groups\":[{{\"name\":\"Gemini Models\",\"buckets\":[]}}]}}}}}}'\nexit 0\n",
            shell_quote(&token),
            shell_quote(&login_path.to_string_lossy())
        );
        std::fs::write(&program, body).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
        program
    }

    #[tokio::test]
    async fn expired_login_is_renewed_by_native_agy_child_once() {
        let dir = private_dir();
        let login_path = dir.path().join(UNIFIED_FILE);
        let expired = wrapped("toy-old", expiry_secs(-10));
        write_login(dir.path(), UNIFIED_FILE, expired.as_bytes(), 0o600);
        let program = fake_agy(dir.path(), &login_path, "toy-new");
        let manager = AuthManager::with_dir(dir.path().to_path_buf(), Some(program));
        let login = manager.login().await.unwrap();
        assert_eq!(login.access_token(), "toy-new");
        let reread = read_login_at(&login_path).unwrap().unwrap();
        assert_eq!(reread.access_token(), "toy-new");
    }

    #[tokio::test]
    async fn renewal_floor_blocks_a_second_child_within_one_minute() {
        let dir = private_dir();
        let login_path = dir.path().join(UNIFIED_FILE);
        let expired = wrapped("toy-old", expiry_secs(-10));
        write_login(dir.path(), UNIFIED_FILE, expired.as_bytes(), 0o600);
        let program = fake_agy(dir.path(), &login_path, "toy-new");
        let manager = AuthManager::with_dir(dir.path().to_path_buf(), Some(program));
        assert!(manager.login().await.is_ok());
        std::fs::write(&login_path, wrapped("toy-older", expiry_secs(-20))).unwrap();
        std::fs::set_permissions(&login_path, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert!(matches!(manager.login().await, Err(LoginError::Required)));
    }

    #[tokio::test]
    async fn unauthorized_rereads_a_changed_login_before_renewal() {
        let dir = private_dir();
        let login_path = dir.path().join(UNIFIED_FILE);
        write_login(
            dir.path(),
            UNIFIED_FILE,
            wrapped("toy-new", expiry_secs(3600)).as_bytes(),
            0o600,
        );
        let manager = AuthManager::with_dir(dir.path().to_path_buf(), None);
        let login = manager
            .renew_after_unauthorized("toy-old")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(login.access_token(), "toy-new");
        let reread = read_login_at(&login_path).unwrap().unwrap();
        assert_eq!(reread.access_token(), "toy-new");
    }
}
