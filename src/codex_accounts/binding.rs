use super::commands::home_lock;
use super::failure::{LoginBusy, SelectionFailure};
use super::login_file::{self, ReadError};
use super::store::{self, Checked, Store};
use super::{login_path, override_login, unselected_login};
use crate::account_store::store as private;
use crate::logging::create_logger;
use crate::paths;
use crate::providers::codex::auth::identity::{RefreshState, TokenSet};
use crate::providers::codex::auth::token_store::tokens_from_document;
use crate::providers::codex::translate::model_catalog::{Slot, Snapshot};
use anyhow::anyhow;
use serde_json::{Map, Value, json};
use std::ffi::{OsStr, OsString};
use std::fs::{File, Metadata};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Instant, SystemTime};

const MAX_IDLE_HOMES: usize = 4;

static HOMES: Mutex<Homes> = Mutex::new(Homes(Vec::new()));

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct HomeIdentity {
    path: PathBuf,
    device: u64,
    inode: u64,
    birth: Option<SystemTime>,
}

impl HomeIdentity {
    pub(super) fn new(path: PathBuf, stat: &Metadata) -> Self {
        use std::os::unix::fs::MetadataExt;
        Self {
            path,
            device: stat.dev(),
            inode: stat.ino(),
            birth: stat.created().ok(),
        }
    }

    pub(super) fn of_login_file(path: &Path) -> Option<Self> {
        std::fs::canonicalize(path).ok()?;
        let directory = std::fs::canonicalize(directory(path)?).ok()?;
        let stat = std::fs::metadata(&directory).ok()?;
        Some(Self::new(directory, &stat))
    }

    pub(crate) fn command_identity(&self) -> Option<String> {
        crate::account_store::identity::identity_text(self.device, self.inode, self.birth)
    }
}

pub(crate) struct Home {
    identity: HomeIdentity,
    dir: File,
    refresh: Arc<RefreshState>,
    catalog: Slot,
}

struct Homes(Vec<Arc<Home>>);

impl Homes {
    fn shared(&mut self, dir: File, path: PathBuf) -> io::Result<Arc<Home>> {
        use std::os::unix::fs::MetadataExt;
        let identity = HomeIdentity::new(path, &dir.metadata()?);
        let homes = &mut self.0;
        homes.retain(|home| home.dir.metadata().is_ok_and(|stat| stat.nlink() > 0));
        let home = match homes.iter().position(|home| home.identity == identity) {
            Some(index) => homes.remove(index),
            None => Arc::new(Home {
                identity,
                dir,
                refresh: Arc::default(),
                catalog: Slot::default(),
            }),
        };
        let idle = |home: &Arc<Home>| Arc::strong_count(home) == 1;
        let kept = MAX_IDLE_HOMES - usize::from(idle(&home));
        let mut extra = homes
            .iter()
            .filter(|home| idle(home))
            .count()
            .saturating_sub(kept);
        homes.retain(|home| {
            let dropped = extra > 0 && idle(home);
            extra -= usize::from(dropped);
            !dropped
        });
        homes.push(home.clone());
        Ok(home)
    }
}

impl Home {
    fn shared(dir: File, path: PathBuf) -> io::Result<Arc<Self>> {
        held(&HOMES).shared(dir, path)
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
        token: Mutex<Option<TokenSet>>,
    },
    File {
        home: Arc<Home>,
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

    pub(super) fn named(config: &Path, mut selected: impl FnMut()) -> Checked<Option<Self>> {
        let mut restarted = false;
        loop {
            let Some(store) = Store::open_in(config)? else {
                return Ok(None);
            };
            let Some(name) = store.saved()?.filter(|name| name != "default") else {
                return Ok(None);
            };
            selected();
            match store.registered(&name) {
                Ok(home) => {
                    let path = home.auth_path;
                    let directory = path.parent().unwrap_or(&path).to_owned();
                    let shared = Home::shared(home.dir, directory)
                        .map_err(|error| format!("cannot use {path:?}: {error}"))?;
                    return Ok(Some(Self {
                        path,
                        login: Login::Named {
                            name,
                            store: store.dir,
                            home: shared,
                            token: Mutex::new(home.login.map(|login| TokenSet {
                                auth: login.stored,
                                id_token: login.id_token,
                            })),
                        },
                    }));
                }
                Err(cause) => {
                    let unchanged = store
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
        let (Some(parent), Some(name), Some(directory)) =
            (target.parent(), target.file_name(), directory(path))
        else {
            return Ok(Login::Missing);
        };
        let name = name.to_owned();
        let home = Home::open(directory)?;
        let dir = if home.identity.path == parent {
            None
        } else {
            Some(login_file::open_dir(parent)?)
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

    pub(crate) fn refresh_state(&self) -> Option<Arc<RefreshState>> {
        match &self.login {
            Login::Named { home, .. } | Login::File { home, .. } => Some(home.refresh.clone()),
            Login::Missing | Login::Unreadable(_) => None,
        }
    }

    pub(crate) fn catalog(&self, now: Instant) -> (Option<HomeIdentity>, Snapshot) {
        let home = match &self.login {
            Login::Named { home, .. } | Login::File { home, .. } => Some(home.clone()),
            Login::Missing | Login::Unreadable(_) if self.path.starts_with("~") => None,
            Login::Missing | Login::Unreadable(_) => {
                directory(&self.path).and_then(|directory| Home::open(directory).ok())
            }
        };
        let Some(home) = home else {
            return (None, Snapshot::default());
        };
        let named = self.account().is_some();
        let models = home
            .catalog
            .load(|| super::catalog_file::open(&home.dir, named), now);
        (Some(home.identity.clone()), models)
    }

    pub(crate) fn home_identity(&self) -> Option<HomeIdentity> {
        match &self.login {
            Login::Named { home, .. } | Login::File { home, .. } => Some(home.identity.clone()),
            Login::Missing | Login::Unreadable(_) => None,
        }
    }

    pub(crate) fn load(&self) -> anyhow::Result<Option<TokenSet>> {
        let Login::Named {
            name,
            store,
            home,
            token,
        } = &self.login
        else {
            return self.read_file();
        };
        let stored = read_twice(store, name, || self.stored(home))?;
        Ok(match stored {
            Some(tokens) => Some(remember(token, tokens)),
            None => held(token).clone(),
        })
    }

    pub(crate) fn reload(&self) -> anyhow::Result<Option<TokenSet>> {
        let Login::Named { home, token, .. } = &self.login else {
            return self.read_file();
        };
        self.registered()?;
        required(self.stored(home), &self.path).map(|tokens| Some(remember(token, tokens)))
    }

    fn read_file(&self) -> anyhow::Result<Option<TokenSet>> {
        match &self.login {
            Login::File { .. } => {}
            Login::Unreadable(cause) => return Err(anyhow!(cause.clone())),
            Login::Named { .. } | Login::Missing => return Ok(None),
        }
        let (dir, name) = self.target()?;
        match login_file::read(dir, name) {
            Ok(None) => Ok(None),
            Ok(Some(bytes)) => {
                let document =
                    serde_json::from_slice(&bytes).map_err(|error| self.not_json(&error))?;
                Ok(tokens_from_document(&document))
            }
            Err(ReadError::Unusable(cause)) => {
                self.warn("codex_login_unusable", cause);
                Ok(None)
            }
            Err(ReadError::Io(error)) => Err(self.unreadable(&error)),
        }
    }

    fn stored(&self, home: &Home) -> Checked<Option<TokenSet>> {
        let bytes = private::private_read(&home.dir, store::AUTH, store::AUTH_LIMIT)
            .map_err(|error| store::explain_file(error, &self.path))?;
        let Some(bytes) = bytes else {
            return Ok(None);
        };
        store::parse_tokens(&bytes).map_err(|_| format!("{:?} is not valid JSON", self.path))
    }

    pub(crate) fn registered(&self) -> anyhow::Result<()> {
        let Login::Named { home, .. } = &self.login else {
            return Ok(());
        };
        let path = self.path.with_file_name(store::READY);
        let marker = private::private_read(&home.dir, store::READY, 64)
            .map_err(|error| store::explain_file(error, &path));
        required(marker, &path).map(drop)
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

    pub(crate) fn replace(&self, bytes: &[u8], tokens: TokenSet) -> anyhow::Result<()> {
        let (dir, name) = self.target()?;
        login_file::replace(dir, name, bytes)
            .map_err(|error| anyhow!("failed to persist {}: {error}", self.path.display()))?;
        if let Err(error) = dir.sync_all() {
            self.warn("directory_sync_failed", &error.to_string());
        }
        if let Login::Named { token, .. } = &self.login {
            remember(token, tokens);
        }
        Ok(())
    }

    pub(crate) fn open_refresh_lock(&self) -> anyhow::Result<Option<(File, PathBuf)>> {
        match &self.login {
            Login::Named { home, .. } => {
                let path = self.path.with_file_name(store::FILE_LOCK);
                let file = private::open_existing_private_readonly(&home.dir, store::FILE_LOCK)
                    .map_err(|error| store::explain_file(error, &path));
                Ok(Some((required(file, &path)?, path)))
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
            } => Ok((dir.as_ref().unwrap_or(&home.dir), name.as_os_str())),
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

fn directory(path: &Path) -> Option<&Path> {
    let parent = path.parent()?;
    Some(if parent.as_os_str().is_empty() {
        Path::new(".")
    } else {
        parent
    })
}

fn read_twice<T>(
    store: &File,
    name: &str,
    mut read: impl FnMut() -> Checked<Option<T>>,
) -> anyhow::Result<Option<T>> {
    let cause = match read() {
        Ok(value) => return Ok(value),
        Err(cause) => cause,
    };
    let _account = match private::try_lock_shared(store, &home_lock(name)) {
        Ok(Some(lock)) => lock,
        Ok(None) => return Err(LoginBusy { cause }.into()),
        Err(error) => {
            let cause = format!("{cause}; cannot open the account lock: {error:#}");
            return Err(SelectionFailure::new(&cause).into());
        }
    };
    read().map_err(|cause| SelectionFailure::new(&cause).into())
}

fn required<T>(read: Checked<Option<T>>, path: &Path) -> anyhow::Result<T> {
    read.and_then(|value| value.ok_or_else(|| format!("{path:?} is missing or empty")))
        .map_err(|cause| SelectionFailure::new(&cause).into())
}

fn remember(token: &Mutex<Option<TokenSet>>, tokens: TokenSet) -> TokenSet {
    held(token).insert(tokens).clone()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::AuthStorage;
    use crate::providers::codex::auth::token_store::{CodexCliAuthStore, StoredAuth};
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
            Login::Named { home, .. } | Login::File { home, .. } => home,
            Login::Missing | Login::Unreadable(_) => panic!("the login has no home"),
        }
    }

    fn has_token(read: anyhow::Result<Option<TokenSet>>, label: &str) -> bool {
        read.is_ok_and(|login| login.is_some_and(|login| login.auth.access == label))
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
            &first.refresh_state().unwrap(),
            &second.refresh_state().unwrap()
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
    }

    fn resolve(homes: &mut Homes, root: &Path, name: &str) -> Arc<Home> {
        let path = root.join(name);
        std::fs::create_dir_all(&path).unwrap();
        homes.shared(File::open(&path).unwrap(), path).unwrap()
    }

    #[test]
    fn a_home_is_shared_while_in_use_and_only_the_last_idle_ones_stay() {
        let root = tempfile::tempdir().unwrap();
        let mut homes = Homes(Vec::new());
        let used = resolve(&mut homes, root.path(), "used");
        let idle: Vec<_> = (0..MAX_IDLE_HOMES)
            .map(|name| Arc::downgrade(&resolve(&mut homes, root.path(), &name.to_string())))
            .collect();
        assert!(idle.iter().all(|home| home.upgrade().is_some()));
        resolve(&mut homes, root.path(), "0");
        resolve(&mut homes, root.path(), "another");
        let kept: Vec<_> = idle.iter().map(|home| home.upgrade().is_some()).collect();
        assert_eq!(kept, [true, false, true, true]);
        assert!(Arc::ptr_eq(
            &used,
            &resolve(&mut homes, root.path(), "used")
        ));
    }

    #[test]
    fn homes_used_in_turn_keep_their_catalogs() {
        let root = tempfile::tempdir().unwrap();
        let mut homes = Homes(Vec::new());
        let now = Instant::now();
        let mut reads = 0;
        for name in ["one", "two", "one", "two"] {
            let home = resolve(&mut homes, root.path(), name);
            home.catalog.load(
                || {
                    reads += 1;
                    None
                },
                now,
            );
        }
        assert_eq!(reads, 2);
    }

    #[test]
    fn an_unlinked_home_never_matches_a_reused_identity() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("home");
        let dir = File::create(&path).unwrap();
        let shared = || Home::shared(dir.try_clone().unwrap(), path.clone()).unwrap();
        let first = shared();
        assert!(Arc::ptr_eq(&first, &shared()));
        std::fs::remove_file(&path).unwrap();
        let second = shared();
        assert!(first.identity == second.identity && !Arc::ptr_eq(&first, &second));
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
        write(&path, b"{");
        std::fs::set_permissions(&lock, Permissions::from_mode(0o644)).unwrap();
        assert!(final_failure(&binding));
        let log = std::fs::read_to_string(paths::log_file()).unwrap();
        let logged = log.lines().last().unwrap();
        assert!(logged.contains("not valid JSON") && logged.contains("account lock"));
    }

    #[test]
    fn a_failed_read_is_repeated_under_the_free_account_lock() {
        let root = tempfile::tempdir().unwrap();
        account(root.path(), "work");
        let path = root.path().join("codex-accounts");
        let store = File::open(&path).unwrap();
        for repeated in [Some(2), None] {
            let mut reads = 0;
            let read = read_twice(&store, "work", || {
                reads += 1;
                if reads == 1 {
                    return Err("changing".to_owned());
                }
                let lock = File::open(path.join(".account-work.lock")).unwrap();
                assert!(lock.try_lock().is_err());
                Ok(repeated)
            });
            assert!(read.is_ok_and(|read| read == repeated) && reads == 2);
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
        assert!(
            store
                .load()
                .unwrap()
                .is_some_and(|auth| auth.access == "new")
        );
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
    fn a_home_keeps_one_catalog_slot_without_a_usable_login() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("auth.json");
        let catalog = |slug: &str| {
            let models = json!([{"slug": slug, "supported_in_api": true, "visibility": "list"}]);
            let document = json!({"models": models}).to_string();
            std::fs::write(root.path().join("models_cache.json"), document).unwrap();
        };
        write(&path, &login("toy"));
        let bound = Binding::file(path.clone());
        let now = Instant::now();
        catalog("gpt-first");
        assert!(bound.catalog(now).1[0].slug == "gpt-first");
        catalog("gpt-second-toy");
        std::fs::remove_file(&path).unwrap();
        let missing = Binding::file(path.clone());
        symlink("auth.json", &path).unwrap();
        let unreadable = Binding::file(path);
        assert!(matches!(missing.login, Login::Missing));
        assert!(matches!(unreadable.login, Login::Unreadable(_)));
        for binding in [missing, unreadable] {
            let (home, models) = binding.catalog(now);
            assert!(home == bound.home_identity() && models[0].slug == "gpt-first");
        }
    }

    #[test]
    fn a_login_path_without_home_has_no_catalog() {
        let root = tempfile::tempdir().unwrap();
        let literal = root.path().join("~/.codex");
        std::fs::create_dir_all(&literal).unwrap();
        let models = json!([{"slug": "gpt-toy", "supported_in_api": true, "visibility": "list"}]);
        let document = json!({"models": models}).to_string();
        std::fs::write(literal.join("models_cache.json"), document).unwrap();
        std::env::set_current_dir(root.path()).unwrap();
        unsafe {
            for name in ["HOME", "CODEX_HOME", "DUOLANE_CODEX_AUTH_FILE"] {
                std::env::remove_var(name);
            }
        }
        let (home, models) = Binding::unselected().catalog(Instant::now());
        assert!(home.is_none() && models.is_empty());
    }

    #[test]
    fn a_login_in_a_home_that_cannot_be_opened_is_an_error() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("home");
        symlink("home", &home).unwrap();
        let binding = Binding::file(home.join("auth.json"));
        assert!(matches!(binding.login, Login::Unreadable(_)));
        assert!(binding.load().is_err() && binding.reload().is_err());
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
