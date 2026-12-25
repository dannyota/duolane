use std::fs::{File, OpenOptions, TryLockError};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use super::identity::TokenSet;
use super::jwt::token_exp_ms;
use crate::auth::AuthStorage;
use crate::codex_accounts::HomeIdentity;

const REFRESH_LOCK_TIMEOUT: Duration = Duration::from_secs(10);
const REFRESH_LOCK_POLL: Duration = Duration::from_millis(50);
static TEMP_FILE_SEQUENCE: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StoredAuth {
    pub access: String,
    pub refresh: String,
    pub expires: u64,
    #[serde(
        default,
        rename = "accountId",
        alias = "account_id",
        skip_serializing_if = "Option::is_none"
    )]
    pub account_id: Option<String>,
}

pub struct CodexTokenStore<S: AuthStorage<StoredAuth>> {
    store: S,
}

impl<S: AuthStorage<StoredAuth>> CodexTokenStore<S> {
    pub fn new(store: S) -> Self {
        Self { store }
    }

    pub fn load_auth(&self) -> Result<Option<StoredAuth>, anyhow::Error> {
        self.store.load()
    }

    pub(crate) fn load_tokens(&self) -> Result<Option<TokenSet>, anyhow::Error> {
        Ok(self.store.load_with_id_token()?.map(token_set))
    }

    pub(crate) fn reload_tokens(&self) -> Result<Option<TokenSet>, anyhow::Error> {
        Ok(self.store.reload_with_id_token()?.map(token_set))
    }

    pub(crate) fn save_tokens(&self, value: TokenSet) -> Result<(), anyhow::Error> {
        self.store.save_with_id_token(value.auth, value.id_token)
    }

    pub fn missing_login(&self) -> Option<String> {
        self.store.missing_login()
    }

    pub fn login_command(&self) -> String {
        self.store.login_command()
    }

    pub fn save_auth(&self, value: StoredAuth) -> Result<(), anyhow::Error> {
        self.store.save(value)
    }

    pub fn clear_auth(&self) -> Result<(), anyhow::Error> {
        self.store.clear()
    }

    pub fn auth_path(&self) -> String {
        self.store.path()
    }

    pub fn lock_for_refresh(&self) -> Result<Option<File>, anyhow::Error> {
        self.store.lock_for_refresh()
    }
}

fn token_set((auth, id_token): (StoredAuth, Option<String>)) -> TokenSet {
    TokenSet { auth, id_token }
}

pub(crate) trait LockClock: Send + Sync {
    fn now(&self) -> Duration;
    fn sleep(&self, period: Duration);
}

struct SystemLockClock(Instant);

impl LockClock for SystemLockClock {
    fn now(&self) -> Duration {
        self.0.elapsed()
    }

    fn sleep(&self, period: Duration) {
        std::thread::sleep(period);
    }
}

enum Location {
    Unbound,
    Path(PathBuf),
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    Bound(Arc<crate::codex_accounts::Binding>),
}

pub struct CodexCliAuthStore {
    location: Location,
    lock_timeout: Duration,
    lock_clock: Arc<dyn LockClock>,
}

impl CodexCliAuthStore {
    pub fn new(path: PathBuf) -> Self {
        Self::at(Location::Path(path))
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(crate) fn bound(binding: Arc<crate::codex_accounts::Binding>) -> Self {
        Self::at(Location::Bound(binding))
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    pub(crate) fn bound(binding: Arc<crate::codex_accounts::Binding>) -> Self {
        Self::new(binding.path().to_owned())
    }

    fn at(location: Location) -> Self {
        Self {
            location,
            lock_timeout: REFRESH_LOCK_TIMEOUT,
            lock_clock: Arc::new(SystemLockClock(Instant::now())),
        }
    }

    #[cfg(test)]
    pub(crate) fn with_lock_timeout(mut self, lock_timeout: Duration) -> Self {
        self.lock_timeout = lock_timeout;
        self
    }

    #[cfg(test)]
    pub(crate) fn with_lock_clock(mut self, lock_clock: Arc<dyn LockClock>) -> Self {
        self.lock_clock = lock_clock;
        self
    }

    pub(crate) fn is_bound(&self) -> bool {
        !matches!(self.location, Location::Unbound)
    }

    fn home_identity(&self) -> Option<HomeIdentity> {
        match &self.location {
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            Location::Bound(binding) => binding.home_identity(),
            _ => None,
        }
    }

    fn wait_for_lock(
        &self,
        file: File,
        lock_path: &Path,
        while_busy: impl Fn() -> Result<(), anyhow::Error>,
    ) -> Result<File, anyhow::Error> {
        let deadline = self.lock_clock.now() + self.lock_timeout;
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(file),
                Err(TryLockError::WouldBlock) if self.lock_clock.now() < deadline => {
                    while_busy()?;
                    self.lock_clock.sleep(REFRESH_LOCK_POLL);
                }
                Err(TryLockError::WouldBlock) => {
                    anyhow::bail!(
                        "timed out after {:?} waiting for {}, held by another duolane process refreshing the Codex login",
                        self.lock_timeout,
                        lock_path.display()
                    );
                }
                Err(TryLockError::Error(err)) => {
                    anyhow::bail!("failed to lock {}: {err}", lock_path.display());
                }
            }
        }
    }
}

impl AuthStorage<StoredAuth> for CodexCliAuthStore {
    fn load(&self) -> Result<Option<StoredAuth>, anyhow::Error> {
        Ok(self.load_with_id_token()?.map(|(auth, _)| auth))
    }

    fn load_with_id_token(&self) -> Result<Option<(StoredAuth, Option<String>)>, anyhow::Error> {
        let tokens = match &self.location {
            Location::Unbound => Err(unbound()),
            Location::Path(path) => {
                Ok(read_document(path)?.and_then(|doc| tokens_from_document(&doc)))
            }
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            Location::Bound(binding) => binding.load(),
        };
        Ok(tokens?.map(|tokens| (tokens.auth, tokens.id_token)))
    }

    fn reload_with_id_token(&self) -> Result<Option<(StoredAuth, Option<String>)>, anyhow::Error> {
        match &self.location {
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            Location::Bound(binding) => Ok(binding
                .reload()?
                .map(|tokens| (tokens.auth, tokens.id_token))),
            _ => self.load_with_id_token(),
        }
    }

    fn save(&self, value: StoredAuth) -> Result<(), anyhow::Error> {
        self.save_with_id_token(value, None)
    }

    fn save_with_id_token(
        &self,
        auth: StoredAuth,
        id_token: Option<String>,
    ) -> Result<(), anyhow::Error> {
        let value = TokenSet { auth, id_token };
        match &self.location {
            Location::Unbound => Err(unbound()),
            Location::Path(path) => {
                let path = target_path(path);
                let bytes = with_tokens(read_document(&path)?, &value)?;
                write_atomic(&path, &bytes)
            }
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            Location::Bound(binding) => {
                let bytes = with_tokens(binding.document()?, &value)?;
                binding.replace(&bytes, value)
            }
        }
    }

    fn clear(&self) -> Result<(), anyhow::Error> {
        Ok(())
    }

    fn path(&self) -> String {
        match &self.location {
            Location::Unbound => codex_auth_file().to_string_lossy().into_owned(),
            Location::Path(path) => path.to_string_lossy().into_owned(),
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            Location::Bound(binding) => binding.path().to_string_lossy().into_owned(),
        }
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn missing_login(&self) -> Option<String> {
        match &self.location {
            Location::Bound(binding) => binding.missing_login(),
            _ => None,
        }
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn login_command(&self) -> String {
        match &self.location {
            Location::Bound(binding) => binding.login_command(),
            _ => "codex login".to_owned(),
        }
    }

    fn lock_for_refresh(&self) -> Result<Option<File>, anyhow::Error> {
        match &self.location {
            Location::Unbound => Err(unbound()),
            Location::Path(path) => {
                let path = target_path(path);
                let Some((file, lock_path)) = create_lock_file(&path)? else {
                    return Ok(None);
                };
                let file = self.wait_for_lock(file, &lock_path, || Ok(()))?;
                remove_stale_temp_files(&path);
                Ok(Some(file))
            }
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            Location::Bound(binding) => {
                let Some((file, lock_path)) = binding.open_refresh_lock()? else {
                    return Ok(None);
                };
                let file = self.wait_for_lock(file, &lock_path, || binding.registered())?;
                binding.remove_stale_temp_files();
                Ok(Some(file))
            }
        }
    }
}

fn unbound() -> anyhow::Error {
    anyhow::anyhow!("the request has no bound Codex login")
}

fn target_path(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_owned())
}

fn read_document(path: &Path) -> Result<Option<serde_json::Value>, anyhow::Error> {
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|e| anyhow::anyhow!("{} is not valid JSON: {e}", path.display())),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(anyhow::anyhow!("failed to read {}: {err}", path.display())),
    }
}

fn with_tokens(
    document: Option<serde_json::Value>,
    value: &TokenSet,
) -> Result<Vec<u8>, anyhow::Error> {
    let TokenSet { auth, id_token } = value;
    let spent = document.as_ref().and_then(saved_tokens);
    let kept = spent.as_ref().and_then(|spent| spent.id_token.clone());
    let next = TokenSet {
        auth: auth.clone(),
        id_token: id_token.clone().or(kept),
    };
    let mut doc = document
        .filter(serde_json::Value::is_object)
        .unwrap_or_else(|| serde_json::json!({}));
    let obj = doc.as_object_mut().expect("doc is a json object");
    let tokens = obj.entry("tokens").or_insert_with(|| serde_json::json!({}));
    if !tokens.is_object() {
        *tokens = serde_json::json!({});
    }
    let tokens = tokens.as_object_mut().expect("tokens is a json object");
    tokens.insert("access_token".into(), auth.access.as_str().into());
    tokens.insert("refresh_token".into(), auth.refresh.as_str().into());
    if let Some(account_id) = next.known_account() {
        tokens.insert("account_id".into(), account_id.into());
    } else if spent.is_some_and(|spent| spent.has_organization_id()) {
        tokens.insert("account_id".into(), serde_json::Value::Null);
    }
    if let Some(id_token) = id_token.as_deref() {
        tokens.insert("id_token".into(), id_token.into());
    }
    obj.insert(
        "last_refresh".into(),
        serde_json::Value::String(now_rfc3339()),
    );
    Ok(serde_json::to_vec_pretty(&doc)?)
}

fn create_lock_file(path: &Path) -> Result<Option<(File, PathBuf)>, anyhow::Error> {
    let name = path
        .file_name()
        .ok_or_else(|| anyhow::anyhow!("auth path has no file name"))?;
    let mut lock_name = name.to_os_string();
    lock_name.push(".duolane.lock");
    let lock_path = path.with_file_name(lock_name);
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    match options.open(&lock_path) {
        Ok(file) => Ok(Some((file, lock_path))),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(anyhow::anyhow!(
            "failed to open {}: {err}",
            lock_path.display()
        )),
    }
}

pub(crate) fn tokens_from_document(doc: &serde_json::Value) -> Option<TokenSet> {
    saved_tokens(doc).map(TokenSet::with_derived_account_id)
}

fn saved_tokens(doc: &serde_json::Value) -> Option<TokenSet> {
    let tokens = doc.get("tokens")?;
    let access = tokens
        .get("access_token")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string();
    if access.is_empty() {
        return None;
    }
    let refresh = tokens
        .get("refresh_token")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string();
    let id_token = tokens
        .get("id_token")
        .and_then(|v| v.as_str())
        .filter(|token| !token.trim().is_empty())
        .map(str::to_string);
    let account_id = tokens
        .get("account_id")
        .and_then(|v| v.as_str())
        .map(str::to_string);
    let expires = token_exp_ms(&access).unwrap_or_else(|| now_ms() + 3_600_000);
    Some(TokenSet {
        auth: StoredAuth {
            access,
            refresh,
            expires,
            account_id,
        },
        id_token,
    })
}

pub type DefaultCodexAuthStore = CodexCliAuthStore;

pub fn codex_auth_file() -> PathBuf {
    crate::codex_accounts::unselected_login()
        .unwrap_or_else(|| PathBuf::from(".codex").join("auth.json"))
}

#[cfg(test)]
pub(crate) fn file_store() -> CodexTokenStore<DefaultCodexAuthStore> {
    CodexTokenStore::new(CodexCliAuthStore::new(codex_auth_file()))
}

pub(crate) fn unbound_store() -> CodexTokenStore<DefaultCodexAuthStore> {
    CodexTokenStore::new(CodexCliAuthStore::at(Location::Unbound))
}

impl CodexTokenStore<DefaultCodexAuthStore> {
    pub(crate) fn is_bound(&self) -> bool {
        self.store.is_bound()
    }

    pub(crate) fn home_identity(&self) -> Option<HomeIdentity> {
        self.store.home_identity()
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn now_rfc3339() -> String {
    time::OffsetDateTime::now_utc()
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_default()
}

fn remove_stale_temp_files(path: &Path) {
    let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else {
        return;
    };
    let prefix = format!(".{}.duolane-tmp.", name.to_string_lossy());
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if entry.file_name().to_string_lossy().starts_with(&prefix) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), anyhow::Error> {
    let name = path
        .file_name()
        .ok_or_else(|| anyhow::anyhow!("{} has no file name", path.display()))?
        .to_string_lossy();
    let dir = match path.parent() {
        Some(dir) if !dir.as_os_str().is_empty() => dir,
        _ => Path::new("."),
    };
    std::fs::create_dir_all(dir).ok();
    let tmp = dir.join(format!(
        ".{name}.duolane-tmp.{}.{}",
        std::process::id(),
        TEMP_FILE_SEQUENCE.fetch_add(1, Ordering::Relaxed)
    ));
    let persisted = write_private_file(&tmp, bytes).and_then(|()| std::fs::rename(&tmp, path));
    if let Err(err) = persisted {
        let _ = std::fs::remove_file(&tmp);
        anyhow::bail!("failed to persist {}: {err}", path.display());
    }
    if let Err(err) = sync_directory(dir) {
        crate::logging::create_logger("files").warn(
            "directory_sync_failed",
            Some(serde_json::Map::from_iter([
                (
                    "dir".to_string(),
                    serde_json::json!(dir.display().to_string()),
                ),
                ("error".to_string(), serde_json::json!(err.to_string())),
            ])),
        );
    }
    Ok(())
}

fn write_private_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(path)?;
    #[cfg(unix)]
    file.set_permissions(std::os::unix::fs::PermissionsExt::from_mode(0o600))?;
    file.write_all(bytes)?;
    file.flush()?;
    file.sync_all()
}

#[cfg(unix)]
fn sync_directory(dir: &Path) -> std::io::Result<()> {
    File::open(dir)?.sync_all()
}

#[cfg(not(unix))]
fn sync_directory(_dir: &Path) -> std::io::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::InMemoryAuthStore;
    use serde_json::json;

    #[test]
    fn stored_auth_reads_account_id_alias() {
        let auth: StoredAuth = serde_json::from_value(json!({
            "access": "a",
            "refresh": "r",
            "expires": 123,
            "accountId": "acct"
        }))
        .unwrap();
        assert_eq!(auth.account_id.as_deref(), Some("acct"));
    }

    #[test]
    fn stored_auth_roundtrip() {
        let store = CodexTokenStore::new(InMemoryAuthStore::new());
        let auth = StoredAuth {
            access: "token".into(),
            refresh: "refresh".into(),
            expires: 9999999999999,
            account_id: Some("acct_1".into()),
        };
        store.save_auth(auth.clone()).unwrap();
        let loaded = store.load_auth().unwrap().unwrap();
        assert_eq!(loaded.access, "token");
        assert_eq!(loaded.account_id.as_deref(), Some("acct_1"));
    }

    fn write_auth_json(dir: &std::path::Path, access: &str) -> PathBuf {
        let path = dir.join("auth.json");
        let doc = json!({
            "auth_mode": "chatgpt",
            "OPENAI_API_KEY": null,
            "tokens": {
                "id_token": "id.tok.sig",
                "access_token": access,
                "refresh_token": "refresh-abc",
                "account_id": "acct_file"
            },
            "last_refresh": "2026-07-13T08:00:00Z"
        });
        std::fs::write(&path, serde_json::to_vec_pretty(&doc).unwrap()).unwrap();
        path
    }

    const ACCESS_JWT_2100: &str = "eyJhbGciOiJub25lIn0.eyJleHAiOjQxMDI0NDQ4MDB9.sig";

    #[test]
    fn load_missing_file_returns_none() {
        let dir = tempfile::TempDir::new().unwrap();
        let store = CodexCliAuthStore::new(dir.path().join("auth.json"));
        assert!(store.load().unwrap().is_none());
    }

    #[test]
    fn load_maps_tokens_and_account_id_from_file() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = write_auth_json(dir.path(), ACCESS_JWT_2100);
        let store = CodexCliAuthStore::new(path);
        let auth = store.load().unwrap().unwrap();
        assert_eq!(auth.access, ACCESS_JWT_2100);
        assert_eq!(auth.refresh, "refresh-abc");
        assert_eq!(auth.account_id.as_deref(), Some("acct_file"));
        assert_eq!(auth.expires, 4102444800 * 1000);
    }

    #[test]
    fn save_preserves_unowned_fields_and_updates_tokens() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = write_auth_json(dir.path(), ACCESS_JWT_2100);
        let store = CodexCliAuthStore::new(path.clone());
        store
            .save(StoredAuth {
                access: "new-access".into(),
                refresh: "new-refresh".into(),
                expires: 0,
                account_id: Some("acct_new".into()),
            })
            .unwrap();
        let doc: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(doc["tokens"]["access_token"], "new-access");
        assert_eq!(doc["tokens"]["refresh_token"], "new-refresh");
        assert_eq!(doc["tokens"]["account_id"], "acct_new");
        assert_eq!(doc["auth_mode"], "chatgpt");
        assert!(doc.as_object().unwrap().contains_key("OPENAI_API_KEY"));
        assert_eq!(doc["tokens"]["id_token"], "id.tok.sig");
        assert_ne!(doc["last_refresh"], "2026-07-13T08:00:00Z");
    }

    #[test]
    fn save_sets_0600_permissions() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = write_auth_json(dir.path(), ACCESS_JWT_2100);
        let store = CodexCliAuthStore::new(path.clone());
        store
            .save(StoredAuth {
                access: "a".into(),
                refresh: "r".into(),
                expires: 0,
                account_id: None,
            })
            .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
    }

    #[test]
    fn clear_is_noop_and_keeps_file() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = write_auth_json(dir.path(), ACCESS_JWT_2100);
        let store = CodexCliAuthStore::new(path.clone());
        store.clear().unwrap();
        assert!(path.exists(), "clear must not delete the Codex CLI file");
    }
}
