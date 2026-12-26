use super::binding::HomeIdentity;
use super::commands::home_lock;
use super::store::{
    AUTH, Auth, Checked, Store, explain_file, not_signed_in, present, read_default_login,
    selected_name,
};
use super::view::{LoginBinding, OVERRIDE_ROW, Row, SavedLogin, SavedSelection, State, View};
use super::{default_login, override_login};
use crate::account_store::store;
use crate::providers::codex::auth::identity::TokenSet;
use crate::providers::codex::auth::jwt::token_exp_ms;
use crate::providers::codex::sources::CredentialId;
use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::fs::File;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Locks {
    Shared,
    None,
}

#[derive(Clone)]
pub(super) struct Parsed {
    pub(super) email: Option<String>,
    pub(super) account: Option<String>,
    pub(super) subject: Option<String>,
    pub(super) expires: Option<u64>,
    pub(super) refreshable: bool,
    pub(super) credential: CredentialId,
}

impl From<Auth> for Parsed {
    fn from(found: Auth) -> Self {
        let login = TokenSet {
            auth: found.stored,
            id_token: found.id_token,
        };
        Self {
            email: found.email,
            account: login.account_id().map(str::to_owned),
            subject: login.subject(),
            expires: token_exp_ms(&login.auth.access),
            refreshable: !login.auth.refresh.is_empty(),
            credential: CredentialId::for_chatgpt_auth(&login.auth),
        }
    }
}

impl std::fmt::Debug for Parsed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Parsed")
            .field("email", &self.email)
            .field("account", &self.account)
            .field("subject", &self.subject)
            .field("expires", &self.expires)
            .finish_non_exhaustive()
    }
}

pub(super) type Login = Checked<Option<Parsed>>;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Stamp {
    device: u64,
    inode: u64,
    size: u64,
    changed: (i64, i64),
}

impl Stamp {
    fn of(stat: &std::fs::Metadata) -> Self {
        Self {
            device: stat.dev(),
            inode: stat.ino(),
            size: stat.len(),
            changed: (stat.ctime(), stat.ctime_nsec()),
        }
    }

    fn at(dir: &File, name: &str) -> Option<Self> {
        let stat = rustix::fs::statat(dir, name, rustix::fs::AtFlags::SYMLINK_NOFOLLOW).ok()?;
        #[allow(clippy::unnecessary_cast)]
        Some(Self {
            device: stat.st_dev as u64,
            inode: stat.st_ino as u64,
            size: stat.st_size as u64,
            changed: (stat.st_ctime as i64, stat.st_ctime_nsec as i64),
        })
    }
}

#[derive(Debug, Default)]
pub(crate) struct Reader {
    pub(super) cache: HashMap<String, (Stamp, Login)>,
}

pub(super) struct Listing {
    pub(super) rows: Vec<Row>,
    pub(super) selected: Option<String>,
    pub(super) selection: SavedSelection,
    pub(super) unreadable: bool,
    pub(super) failures: Vec<String>,
}

pub(super) fn state(login: Option<&Parsed>) -> State {
    let Some(login) = login else {
        return State::NotSignedIn;
    };
    let now = jiff::Timestamp::now().as_millisecond();
    let expired = login
        .expires
        .is_some_and(|expires| i64::try_from(expires).is_ok_and(|expires| expires <= now));
    if expired {
        if login.refreshable {
            State::RefreshesOnUse
        } else {
            State::Expired
        }
    } else {
        State::SignedIn
    }
}

fn row(name: &str, home: Option<HomeIdentity>, login: Option<&Parsed>, state: State) -> Row {
    Row {
        name: name.to_owned(),
        binding: LoginBinding {
            home,
            account: login.and_then(|login| login.account.clone()),
            email: login.and_then(|login| login.email.clone()),
            subject: login.and_then(|login| login.subject.clone()),
        },
        expires: login.and_then(|login| login.expires),
        credential: login.map(|login| login.credential),
        state,
        failure: None,
        unreadable: state == State::Busy,
        same_as: None,
    }
}

pub(super) fn mark_twins(rows: &mut [Row]) {
    let mut first = HashMap::new();
    for row in rows {
        row.same_as = row
            .identity()
            .map(|(account, email)| (account.to_owned(), email))
            .and_then(|identity| match first.entry(identity) {
                Entry::Occupied(found) => Some(String::clone(found.get())),
                Entry::Vacant(empty) => {
                    empty.insert(row.name.clone());
                    None
                }
            });
    }
}

impl Reader {
    fn cached(&mut self, key: &str, stamp: Option<Stamp>, read: impl FnOnce() -> Login) -> Login {
        if let Some(stamp) = stamp
            && let Some((known, login)) = self.cache.get(key)
            && *known == stamp
        {
            return login.clone();
        }
        let login = read();
        match stamp {
            Some(stamp) => {
                self.cache.insert(key.to_owned(), (stamp, login.clone()));
            }
            None => {
                self.cache.remove(key);
            }
        }
        login
    }

    fn file_row(&mut self, name: &str, path: Option<&Path>) -> Row {
        let Some(path) = path else {
            return row(name, None, None, State::NotSignedIn);
        };
        let stamp = std::fs::metadata(path).ok().map(|stat| Stamp::of(&stat));
        let home = HomeIdentity::of_login_file(path);
        let login = self.cached(name, stamp, || {
            read_default_login(path)
                .map(|found| found.map(Parsed::from))
                .map_err(|error| format!("cannot read {path:?}: {error:#}"))
        });
        match login {
            Err(failure) => unsafe_row(name, home, failure),
            Ok(login) => row(name, home, login.as_ref(), state(login.as_ref())),
        }
    }

    pub(super) fn default_row(&mut self) -> Row {
        self.file_row("default", default_login().as_deref())
    }

    pub(super) fn named_row(&mut self, homes: &Store, name: &str, locks: Locks) -> Row {
        let _lock = if locks == Locks::Shared {
            match store::try_lock_shared(&homes.dir, &home_lock(name)) {
                Ok(Some(lock)) => Some(lock),
                Ok(None) => {
                    let mut row = row(name, None, None, State::Busy);
                    row.failure = unregistered(homes, name);
                    return row;
                }
                Err(error) => {
                    let path = homes.home_path(name).with_file_name(home_lock(name));
                    return unsafe_row(name, None, explain_file(error, &path));
                }
            }
        } else {
            None
        };
        let dir = match homes.open_home(name, false) {
            Ok(Some(dir)) => dir,
            Ok(None) => {
                let mut row = row(name, None, None, State::NotSignedIn);
                row.failure = Some(not_signed_in(name));
                return row;
            }
            Err(failure) => return unsafe_row(name, None, failure),
        };
        let home = dir
            .metadata()
            .ok()
            .map(|stat| HomeIdentity::new(homes.home_path(name), &stat));
        let stamp = Stamp::at(&dir, AUTH);
        let login = self.cached(name, stamp, || {
            homes
                .checked_login(&dir, name)
                .map(|found| found.map(Parsed::from))
        });
        let login = match login {
            Ok(login) => login,
            Err(failure) => return unsafe_row(name, home, failure),
        };
        let ready = homes.marker(&dir, name);
        let shown = login.as_ref().filter(|_| ready == Ok(true));
        let mut row = row(name, home, login.as_ref(), state(shown));
        if ready == Ok(false) {
            row.failure = Some(not_signed_in(name));
        } else if let Err(failure) = ready.and_then(|_| homes.check_file_lock(&dir, name)) {
            row.state = State::Unsafe;
            row.failure = Some(failure);
        }
        row
    }

    pub(super) fn listing(&mut self, locks: Locks) -> Listing {
        let overridden = override_login().is_some();
        let mut rows = vec![self.default_row()];
        let mut failures = Vec::new();
        let mut selected = Some("default".to_owned());
        let mut selection = SavedSelection::Absent;
        let mut unreadable = false;
        match Store::open() {
            Ok(None) => {}
            Err(failure) => {
                selected = None;
                selection = SavedSelection::Unreadable;
                unreadable = true;
                failures.push(failure);
            }
            Ok(Some(homes)) => {
                let listed = match homes.names() {
                    Ok(names) => {
                        rows.extend(names.iter().map(|name| self.named_row(&homes, name, locks)));
                        true
                    }
                    Err(failure) => {
                        failures.push(failure);
                        false
                    }
                };
                unreadable = !listed;
                let content = homes.selection();
                selection = content.clone().into();
                match content.and_then(|content| content.as_deref().map(selected_name).transpose())
                {
                    Ok(saved) => {
                        let saved = saved.unwrap_or_else(|| "default".into());
                        if !overridden && saved != "default" {
                            match rows.iter().find(|row| row.name == saved) {
                                Some(row) => failures.extend(row.failure.clone()),
                                None if listed => failures.push(not_signed_in(&saved)),
                                None => {}
                            }
                        }
                        selected = Some(saved);
                    }
                    Err(failure) => {
                        selected = None;
                        if !overridden {
                            failures.push(failure);
                        }
                    }
                }
            }
        }
        Listing {
            rows,
            selected,
            selection,
            unreadable,
            failures,
        }
    }

    pub(crate) fn read(&mut self) -> View {
        let Listing {
            mut rows,
            selected,
            selection,
            unreadable,
            failures,
        } = self.listing(Locks::None);
        let partial = !failures.is_empty();
        let selected = selected.filter(|name| rows.iter().any(|row| row.name == *name));
        let overridden = override_login();
        let (failure, login) = match &overridden {
            Some((_, path)) => {
                let mut row = self.file_row(OVERRIDE_ROW, Some(path));
                row.failure = None;
                rows.insert(0, row);
                (None, Some(0))
            }
            None => {
                let failure = failures.into_iter().next();
                let login = selected
                    .as_ref()
                    .filter(|_| failure.is_none())
                    .and_then(|name| rows.iter().position(|row| row.name == *name));
                (failure, login)
            }
        };
        self.cache
            .retain(|name, _| rows.iter().any(|row| row.name == *name));
        mark_twins(&mut rows);
        View {
            rows,
            selected,
            selection,
            unreadable,
            overridden: overridden.map(|(variable, _)| variable),
            failure,
            login,
            partial,
        }
    }
}

pub(crate) fn saved_login(name: &str) -> Option<SavedLogin> {
    let (home, found) = if name == "default" {
        let path = default_login()?;
        let home = HomeIdentity::of_login_file(&path);
        (home, read_default_login(&path).ok()??)
    } else {
        let homes = Store::open().ok()??;
        let dir = homes.open_home(name, false).ok()??;
        let home = HomeIdentity::new(homes.home_path(name), &dir.metadata().ok()?);
        let found = homes.checked_login(&dir, name).ok()??;
        homes.marker(&dir, name).ok().filter(|ready| *ready)?;
        homes.check_file_lock(&dir, name).ok()?;
        (Some(home), found)
    };
    let auth = found.stored.clone();
    let binding = row(name, home, Some(&Parsed::from(found)), State::SignedIn).binding;
    Some(SavedLogin { binding, auth })
}

fn unsafe_row(name: &str, home: Option<HomeIdentity>, failure: String) -> Row {
    let mut row = row(name, home, None, State::Unsafe);
    row.failure = Some(failure);
    row.unreadable = true;
    row
}

fn unregistered(homes: &Store, name: &str) -> Option<String> {
    match homes.open_home(name, false) {
        Ok(Some(home)) if matches!(present(&home, super::store::READY), Ok(true)) => None,
        Ok(_) => Some(not_signed_in(name)),
        Err(failure) => Some(failure),
    }
}
