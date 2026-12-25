use super::commands::account_lock;
use super::failure::{LoginBusy, SelectionFailure};
use super::login_file::{self, ReadError};
use super::store::{self, Checked, Store};
use super::{login_path, override_login, unselected_login};
use crate::account_store::store as private;
use crate::logging::create_logger;
use crate::paths;
use crate::providers::codex::auth::token_store::{StoredAuth, auth_from_document};
use crate::providers::codex::translate::model_catalog::{Slot, Snapshot};
use anyhow::anyhow;
use serde_json::{Map, Value, json};
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Instant, SystemTime};

static HOMES: Mutex<Vec<Arc<Home>>> = Mutex::new(Vec::new());

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct HomeIdentity {
    path: PathBuf,
    device: u64,
    inode: u64,
    birth: Option<SystemTime>,
}

pub(crate) struct Home {
    identity: HomeIdentity,
    dir: File,
    refresh: Arc<tokio::sync::Mutex<()>>,
    catalog: Slot,
}

impl Home {
    fn shared(dir: File, path: PathBuf) -> io::Result<Arc<Self>> {
        use std::os::unix::fs::MetadataExt;
        let stat = dir.metadata()?;
        let identity = HomeIdentity {
            path,
            device: stat.dev(),
            inode: stat.ino(),
            birth: stat.created().ok(),
        };
        let mut homes = held(&HOMES);
        homes.retain(|home| home.identity == identity || Arc::strong_count(home) > 1);
        if let Some(home) = homes.iter().find(|home| home.identity == identity) {
            return Ok(home.clone());
        }
        let home = Arc::new(Self {
            identity,
            dir,
            refresh: Arc::default(),
            catalog: Slot::default(),
        });
        homes.push(home.clone());
        Ok(home)
    }

    fn open(path: &Path) -> io::Result<Arc<Self>> {
        let path = std::fs::canonicalize(path)?;
        Self::shared(login_file::open_dir(&path)?, path)
    }
}

fn held<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

enum Login {
    Named {
        name: String,
        store: File,
        home: Arc<Home>,
        token: Mutex<Option<StoredAuth>>,
    },
    File {
        home: Option<Arc<Home>>,
        dir: Option<File>,
        target: PathBuf,
        name: OsString,
    },
    Missing,
    Unreadable(String),
}

pub(crate) struct Binding {
    path: PathBuf,
    login: Login,
}

pub(crate) async fn bind() -> Result<Arc<Binding>, SelectionFailure> {
    tokio::task::spawn_blocking(Binding::resolve)
        .await
        .unwrap_or_else(|error| Err(SelectionFailure::new(&error.to_string())))
}

impl Binding {
    pub(crate) fn resolve() -> Result<Arc<Self>, SelectionFailure> {
        Self::resolve_unlogged().map_err(|cause| SelectionFailure::new(&cause))
    }

    pub(crate) fn resolve_unlogged() -> Result<Arc<Self>, String> {
        if override_login().is_some() {
            return Ok(Self::unselected());
        }
        match Self::named(&paths::config_dir(), || {}) {
            Ok(Some(binding)) => Ok(Arc::new(binding)),
            Ok(None) => Ok(Self::unselected()),
            Err(cause) => Err(cause),
        }
    }

    pub(crate) fn unselected() -> Arc<Self> {
        Arc::new(match unselected_login() {
            Some(path) => Self::file(path),
            None => Self {
                path: login_path(),
                login: Login::Missing,
            },
        })
    }

    fn named(config: &Path, mut selected: impl FnMut()) -> Checked<Option<Self>> {
        let mut restarted = false;
        loop {
            let Some(accounts) = Store::open_in(config)? else {
                return Ok(None);
            };
            let Some(name) = accounts.saved()?.filter(|name| name != "default") else {
                return Ok(None);
            };
            selected();
            match accounts.registered(&name) {
                Ok(home) => {
                    let path = home.auth_path;
                    let directory = path.parent().unwrap_or(&path).to_owned();
                    let shared = Home::shared(home.dir, directory)
                        .map_err(|error| format!("cannot use {path:?}: {error}"))?;
                    return Ok(Some(Self {
                        path,
                        login: Login::Named {
                            name,
                            store: accounts.dir,
                            home: shared,
                            token: Mutex::new(home.auth.map(|auth| auth.stored)),
                        },
                    }));
                }
                Err(cause) => {
                    let unchanged = accounts
                        .saved()
                        .is_ok_and(|saved| saved.as_deref() == Some(&name));
                    if restarted || unchanged {
                        return Err(cause);
                    }
                    restarted = true;
                }
            }
        }
    }

    fn file(path: PathBuf) -> Self {
        let login = match Self::locate(&path) {
            Ok(login) => login,
            Err(error) if error.kind() == io::ErrorKind::NotFound => Login::Missing,
            Err(error) => Login::Unreadable(format!("failed to read {}: {error}", path.display())),
        };
        Self { path, login }
    }

    fn locate(path: &Path) -> io::Result<Login> {
        let target = std::fs::canonicalize(path)?;
        let (Some(parent), Some(name)) = (target.parent(), target.file_name()) else {
            return Ok(Login::Missing);
        };
        let name = name.to_owned();
        let directory = match path.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => parent,
            _ => Path::new("."),
        };
        let home = Home::open(directory).ok();
        let dir = match &home {
            Some(home) if home.identity.path == parent => None,
            _ => Some(login_file::open_dir(parent)?),
        };
        Ok(Login::File {
            home,
            dir,
            target,
            name,
        })
    }

    pub(crate) fn account(&self) -> Option<&str> {
        match &self.login {
            Login::Named { name, .. } => Some(name),
            _ => None,
        }
    }

    pub(crate) fn missing_login(&self) -> Option<String> {
        self.account().map(store::not_signed_in)
    }

    pub(crate) fn login_command(&self) -> String {
        match self.account() {
            Some(name) => format!("duolane codex accounts login {name}"),
            None => "codex login".to_owned(),
        }
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn refresh_lock(&self) -> Option<Arc<tokio::sync::Mutex<()>>> {
        match &self.login {
            Login::Named { home, .. } => Some(home.refresh.clone()),
            Login::File { home, .. } => home.as_ref().map(|home| home.refresh.clone()),
            Login::Missing | Login::Unreadable(_) => None,
        }
    }

    pub(crate) fn catalog(&self, now: Instant) -> (Option<HomeIdentity>, Snapshot) {
        let (home, named) = match &self.login {
            Login::Named { home, .. } => (Some(home.clone()), true),
            Login::File { home, .. } => (home.clone(), false),
            Login::Missing | Login::Unreadable(_) => (None, false),
        };
        let home = home.or_else(|| {
            let parent = self.path.parent().filter(|_| !self.path.starts_with("~"))?;
            let parent = if parent.as_os_str().is_empty() {
                Path::new(".")
            } else {
                parent
            };
            Home::open(parent).ok()
        });
        let Some(home) = home else {
            return (None, Snapshot::default());
        };
        let models = home
            .catalog
            .load(|| super::catalog_file::open(&home.dir, named), now);
        (Some(home.identity.clone()), models)
    }

    pub(crate) fn load(&self) -> anyhow::Result<Option<StoredAuth>> {
        self.read(true)
    }

    pub(crate) fn reload(&self) -> anyhow::Result<Option<StoredAuth>> {
        self.read(false)
    }

    fn read(&self, keep_token: bool) -> anyhow::Result<Option<StoredAuth>> {
        match &self.login {
            Login::Named {
                name,
                store,
                home,
                token,
            } => {
                let known = held(token).clone();
                let read = self.stored(home);
                if matches!(read, Ok(None)) && (keep_token || known.is_none()) {
                    return Ok(known);
                }
                let gone = format!("{:?} holds no login", self.path);
                let stored = checked(read, name, store, &gone, || self.stored(home))?;
                *held(token) = Some(stored.clone());
                Ok(Some(stored))
            }
            Login::File { .. } => {
                let (dir, name) = self.target()?;
                match login_file::read(dir, name) {
                    Ok(None) => Ok(None),
                    Ok(Some(bytes)) => {
                        let document = serde_json::from_slice(&bytes)
                            .map_err(|error| self.not_json(&error))?;
                        Ok(auth_from_document(&document))
                    }
                    Err(ReadError::Unusable(cause)) => {
                        self.warn("codex_login_unusable", cause);
                        Ok(None)
                    }
                    Err(ReadError::Io(error)) => Err(self.unreadable(&error)),
                }
            }
            Login::Missing => Ok(None),
            Login::Unreadable(cause) => Err(anyhow!(cause.clone())),
        }
    }

    fn stored(&self, home: &Home) -> Checked<Option<StoredAuth>> {
        let bytes = private::private_read(&home.dir, store::AUTH, store::AUTH_LIMIT)
            .map_err(|error| store::explain_file(error, &self.path))?;
        let Some(bytes) = bytes else {
            return Ok(None);
        };
        store::parse_auth(&bytes)
            .map(|auth| auth.map(|auth| auth.stored))
            .map_err(|_| format!("{:?} is not valid JSON", self.path))
    }

    pub(crate) fn document(&self) -> anyhow::Result<Option<Value>> {
        let (dir, name) = self.target()?;
        let bytes = if self.account().is_some() {
            private::private_read(dir, store::AUTH, store::AUTH_LIMIT)
                .map_err(|error| anyhow!(store::explain_file(error, &self.path)))?
        } else {
            login_file::read(dir, name).map_err(|error| match error {
                ReadError::Io(error) => self.unreadable(&error),
                ReadError::Unusable(cause) => anyhow!("{} is {cause}", self.path.display()),
            })?
        };
        bytes
            .map(|bytes| serde_json::from_slice(&bytes).map_err(|error| self.not_json(&error)))
            .transpose()
    }

    pub(crate) fn replace(&self, bytes: &[u8]) -> anyhow::Result<()> {
        let (dir, name) = self.target()?;
        login_file::replace(dir, name, bytes)
            .map_err(|error| anyhow!("failed to persist {}: {error}", self.path.display()))?;
        if let Err(error) = dir.sync_all() {
            self.warn("directory_sync_failed", &error.to_string());
        }
        Ok(())
    }

    pub(crate) fn open_refresh_lock(&self) -> anyhow::Result<Option<(File, PathBuf)>> {
        match &self.login {
            Login::Named {
                name, store, home, ..
            } => {
                let path = self.path.with_file_name(store::FILE_LOCK);
                let open = || {
                    private::open_existing_private_readonly(&home.dir, store::FILE_LOCK)
                        .map_err(|error| store::explain_file(error, &path))
                };
                let file = checked(open(), name, store, &format!("{path:?} is missing"), open)?;
                Ok(Some((file, path)))
            }
            Login::File { target, .. } => {
                let (dir, name) = self.target()?;
                let lock = login_file::lock_name(name);
                let path = target.with_file_name(&lock);
                let file = login_file::create_lock(dir, &lock)
                    .map_err(|error| anyhow!("failed to open {}: {error}", path.display()))?;
                Ok(file.map(|file| (file, path)))
            }
            Login::Missing | Login::Unreadable(_) => Ok(None),
        }
    }

    pub(crate) fn remove_stale_temp_files(&self) {
        if let Ok((dir, name)) = self.target() {
            login_file::remove_stale_temp_files(dir, name);
        }
    }

    fn target(&self) -> anyhow::Result<(&File, &OsStr)> {
        match &self.login {
            Login::Named { home, .. } => Ok((&home.dir, OsStr::new(store::AUTH))),
            Login::File {
                home, dir, name, ..
            } => dir
                .as_ref()
                .or(home.as_ref().map(|home| &home.dir))
                .map(|dir| (dir, name.as_os_str()))
                .ok_or_else(|| anyhow!("{} has no open directory", self.path.display())),
            Login::Missing => Err(anyhow!("{} does not exist", self.path.display())),
            Login::Unreadable(cause) => Err(anyhow!(cause.clone())),
        }
    }

    fn unreadable(&self, error: &io::Error) -> anyhow::Error {
        anyhow!("failed to read {}: {error}", self.path.display())
    }

    fn not_json(&self, error: &serde_json::Error) -> anyhow::Error {
        anyhow!("{} is not valid JSON: {error}", self.path.display())
    }

    fn warn(&self, event: &str, cause: &str) {
        create_logger("codex").warn(
            event,
            Some(Map::from_iter([
                ("path".to_owned(), json!(self.path.display().to_string())),
                ("error".to_owned(), json!(cause)),
            ])),
        );
    }
}

fn checked<T>(
    first: Checked<Option<T>>,
    name: &str,
    store: &File,
    gone: &str,
    read: impl Fn() -> Checked<Option<T>>,
) -> anyhow::Result<T> {
    let cause = match first {
        Ok(Some(value)) => return Ok(value),
        Ok(None) => gone.to_owned(),
        Err(cause) => cause,
    };
    let _account = match private::try_lock_shared(store, &account_lock(name)) {
        Ok(Some(lock)) => lock,
        Ok(None) => return Err(LoginBusy { cause }.into()),
        Err(error) => return Err(SelectionFailure::new(&format!("{error:#}")).into()),
    };
    match read() {
        Ok(Some(value)) => Ok(value),
        Ok(None) => Err(SelectionFailure::new(gone).into()),
        Err(cause) => Err(SelectionFailure::new(&cause).into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::AuthStorage;
    use crate::providers::codex::auth::token_store::CodexCliAuthStore;
    use std::fs::Permissions;
    use std::os::unix::fs::{PermissionsExt, symlink};

    fn write(path: &Path, bytes: &[u8]) {
        std::fs::write(path, bytes).unwrap();
        std::fs::set_permissions(path, Permissions::from_mode(0o600)).unwrap();
    }

    fn directory(path: &Path) {
        std::fs::create_dir_all(path).unwrap();
        std::fs::set_permissions(path, Permissions::from_mode(0o700)).unwrap();
    }

    fn login(label: &str) -> Vec<u8> {
        format!(r#"{{"kept":1,"tokens":{{"access_token":"{label}","refresh_token":"toy"}}}}"#)
            .into_bytes()
    }

    fn account(config: &Path, name: &str) -> PathBuf {
        let home = config.join("codex-accounts").join(name);
        for dir in [config, home.parent().unwrap(), &home] {
            directory(dir);
        }
        write(&home.join(".duolane-ready"), b"ready\n");
        write(&home.join("auth.json.duolane.lock"), b"");
        write(&home.join("auth.json"), &login(name));
        home
    }

    fn select(config: &Path, name: &str) {
        write(
            &config.join("codex-accounts/.selected"),
            format!("{name}\n").as_bytes(),
        );
    }

    fn named(config: &Path) -> Binding {
        Binding::named(config, || {}).unwrap().unwrap()
    }

    fn home(binding: &Binding) -> &Arc<Home> {
        match &binding.login {
            Login::Named { home, .. } => home,
            Login::File { home, .. } => home.as_ref().unwrap(),
            Login::Missing | Login::Unreadable(_) => panic!("the login has no home"),
        }
    }

    fn has_token(read: anyhow::Result<Option<StoredAuth>>, label: &str) -> bool {
        read.is_ok_and(|auth| auth.is_some_and(|auth| auth.access == label))
    }

    #[test]
    fn the_resolver_starts_over_once_when_the_selection_changes() {
        let root = tempfile::tempdir().unwrap();
        account(root.path(), "two");
        select(root.path(), "one");
        let mut reads = 0;
        let binding = Binding::named(root.path(), || {
            reads += 1;
            select(root.path(), "two");
        });
        assert!(binding.is_ok_and(|bound| bound.unwrap().account() == Some("two")));
        assert_eq!(reads, 2);

        for (names, expected) in [(["gone", "gone"], 1), (["gone", "lost"], 2)] {
            select(root.path(), names[0]);
            let mut reads = 0;
            let binding = Binding::named(root.path(), || {
                reads += 1;
                select(root.path(), names[reads % 2]);
            });
            assert!(binding.is_err());
            assert_eq!(reads, expected);
        }
    }

    #[test]
    fn a_recreated_home_is_a_new_identity() {
        let root = tempfile::tempdir().unwrap();
        let path = account(root.path(), "work");
        select(root.path(), "work");
        let first = named(root.path());
        let second = named(root.path());
        assert!(Arc::ptr_eq(home(&first), home(&second)));
        let path_binding = Binding::file(path.join("auth.json"));
        assert!(Arc::ptr_eq(home(&first), home(&path_binding)));
        assert!(Arc::ptr_eq(
            &first.refresh_lock().unwrap(),
            &second.refresh_lock().unwrap()
        ));

        std::fs::remove_dir_all(&path).unwrap();
        account(root.path(), "work");
        write(&path.join("auth.json"), &login("recreated"));
        let recreated = named(root.path());
        assert!(!Arc::ptr_eq(home(&first), home(&recreated)));
        assert!(has_token(first.load(), "work"));
        assert!(
            first
                .reload()
                .is_err_and(|error| error.is::<SelectionFailure>())
        );
        assert!(has_token(recreated.reload(), "recreated"));

        let dropped = Arc::downgrade(home(&first));
        drop((first, second, path_binding));
        assert!(dropped.upgrade().is_some());
        let _other = named(root.path());
        assert!(dropped.upgrade().is_none());
    }

    #[test]
    fn a_failed_later_read_waits_only_for_a_command() {
        let root = tempfile::tempdir().unwrap();
        let path = account(root.path(), "work").join("auth.json");
        select(root.path(), "work");
        let binding = named(root.path());
        let lock = root.path().join("codex-accounts/.account-work.lock");
        let final_failure = |binding: &Binding| {
            binding
                .load()
                .is_err_and(|error| error.is::<SelectionFailure>())
        };
        for broken in ["parse", "mode"] {
            write(&path, if broken == "parse" { b"{" } else { b"{}" });
            if broken == "mode" {
                std::fs::set_permissions(&path, Permissions::from_mode(0o644)).unwrap();
            }
            assert!(final_failure(&binding), "{broken}");
            let command = File::open(&lock).unwrap();
            command.try_lock().unwrap();
            assert!(
                binding.load().is_err_and(|error| error.is::<LoginBusy>()),
                "{broken}"
            );
            drop(command);
            assert!(final_failure(&binding), "{broken}");
            write(&path, &login("renewed"));
            assert!(has_token(binding.load(), "renewed"), "{broken}");
        }
    }

    #[test]
    fn a_linked_login_is_saved_and_locked_beside_its_target() {
        let root = tempfile::tempdir().unwrap();
        let (home_dir, target) = (root.path().join("home"), root.path().join("target"));
        for dir in [&home_dir, &target] {
            std::fs::create_dir(dir).unwrap();
        }
        std::fs::write(target.join("login.json"), login("old")).unwrap();
        std::fs::write(target.join(".login.json.duolane-tmp.1.1"), b"").unwrap();
        let link = home_dir.join("auth.json");
        symlink("../target/login.json", &link).unwrap();
        let bound = Arc::new(Binding::file(link.clone()));
        let canonical = home_dir.canonicalize().unwrap();
        assert!(home(&bound).identity.path == canonical);
        let store = CodexCliAuthStore::bound(bound);

        std::fs::remove_file(&link).unwrap();
        std::fs::set_permissions(&target, Permissions::from_mode(0o300)).unwrap();
        let searchable = Arc::new(Binding::file(target.join("login.json")));
        assert!(has_token(searchable.load(), "old"));
        std::fs::set_permissions(&target, Permissions::from_mode(0o700)).unwrap();

        let lock = store.lock_for_refresh().unwrap();
        assert!(lock.is_some() && target.join("login.json.duolane.lock").exists());
        store
            .save(StoredAuth {
                access: "new".into(),
                refresh: "toy".into(),
                expires: 0,
                account_id: None,
            })
            .unwrap();
        assert!(has_token(store.load(), "new"));
        let saved = target.join("login.json");
        assert!(saved.metadata().unwrap().permissions().mode() & 0o7777 == 0o600);
        let document: Value = serde_json::from_slice(&std::fs::read(&saved).unwrap()).unwrap();
        assert!(document["kept"] == 1);
        assert!(std::fs::read_dir(&target).unwrap().count() == 2);
        assert!(std::fs::read_dir(&home_dir).unwrap().count() == 0);
    }

    #[test]
    fn an_absent_login_is_missing_and_creates_nothing() {
        let root = tempfile::tempdir().unwrap();
        symlink("nowhere", root.path().join("dangling")).unwrap();
        for path in ["absent/auth.json", "auth.json", "dangling"] {
            let store = CodexCliAuthStore::bound(Arc::new(Binding::file(root.path().join(path))));
            assert!(matches!(store.load(), Ok(None)), "{path}");
            assert!(matches!(store.lock_for_refresh(), Ok(None)), "{path}");
        }
        assert!(std::fs::read_dir(root.path()).unwrap().count() == 1);
    }

    #[test]
    fn a_login_that_is_not_a_regular_file_is_missing() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("auth.json");
        let fifo = std::ffi::CString::new(path.to_str().unwrap()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        assert!(matches!(Binding::file(path).load(), Ok(None)));
    }
}
