use super::commands::account_lock;
use super::store::{
    AUTH, AUTH_LIMIT, Auth, Checked, Store, default_auth, explain_file, not_signed_in, parse_auth,
    present,
};
use super::view::{LoginBinding, OVERRIDE_ROW, Row, State, View};
use super::{default_login, override_login};
use crate::account_store::identity::identity_from_metadata;
use crate::account_store::store;
use crate::providers::codex::auth::jwt::{extract_subject, token_exp_ms};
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
    fn from(auth: Auth) -> Self {
        let subject = auth
            .id_token
            .as_deref()
            .and_then(extract_subject)
            .or_else(|| extract_subject(&auth.stored.access));
        Self {
            email: auth.email,
            account: auth.stored.account_id.clone().filter(|id| !id.is_empty()),
            subject,
            expires: token_exp_ms(&auth.stored.access),
            refreshable: !auth.stored.refresh.is_empty(),
            credential: CredentialId::for_chatgpt_auth(&auth.stored),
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
    pub(super) failures: Vec<String>,
}

fn state(login: Option<&Parsed>) -> State {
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

fn row(name: &str, home: Option<String>, login: Option<&Parsed>, state: State) -> Row {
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
        same_as: None,
    }
}

pub(super) fn mark_same_accounts(rows: &mut [Row]) {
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
        let login = self.cached(name, stamp, || {
            default_auth(path)
                .map(|auth| auth.map(Parsed::from))
                .map_err(|error| format!("cannot read {path:?}: {error:#}"))
        });
        match login {
            Err(failure) => unsafe_row(name, None, failure),
            Ok(login) => row(name, None, login.as_ref(), state(login.as_ref())),
        }
    }

    pub(super) fn default_row(&mut self) -> Row {
        self.file_row("default", default_login().as_deref())
    }

    pub(super) fn named_row(&mut self, accounts: &Store, name: &str, locks: Locks) -> Row {
        let _lock = if locks == Locks::Shared {
            match store::try_lock_shared(&accounts.dir, &account_lock(name)) {
                Ok(Some(lock)) => Some(lock),
                locked => {
                    let held = if locked.is_ok() {
                        State::Busy
                    } else {
                        State::Unsafe
                    };
                    let mut row = row(name, None, None, held);
                    row.failure = unregistered(accounts, name);
                    return row;
                }
            }
        } else {
            None
        };
        let dir = match accounts.open_home(name, false) {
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
            .and_then(|stat| identity_from_metadata(&stat));
        let path = accounts.home_path(name).join(AUTH);
        let stamp = Stamp::at(&dir, AUTH);
        let login = self.cached(name, stamp, || {
            store::private_read(&dir, AUTH, AUTH_LIMIT)
                .map_err(|error| explain_file(error, &path))?
                .map(|bytes| parse_auth(&bytes))
                .transpose()
                .map_err(|_| format!("{path:?} is not valid JSON"))
                .map(|auth| auth.flatten().map(Parsed::from))
        });
        let (login, ready) = match login.and_then(|login| Ok((login, accounts.marker(&dir, name)?)))
        {
            Ok(found) => found,
            Err(failure) => return unsafe_row(name, home, failure),
        };
        let shown = login.as_ref().filter(|_| ready);
        let mut row = row(name, home, login.as_ref(), state(shown));
        row.failure = if ready {
            accounts.check_file_lock(&dir, name).err()
        } else {
            Some(not_signed_in(name))
        };
        row
    }

    pub(super) fn listing(&mut self, locks: Locks) -> Listing {
        let overridden = override_login().is_some();
        let mut rows = vec![self.default_row()];
        let mut failures = Vec::new();
        let mut selected = Some("default".to_owned());
        match Store::open() {
            Ok(None) => {}
            Err(failure) => {
                selected = None;
                failures.push(failure);
            }
            Ok(Some(accounts)) => {
                let listed = match accounts.names() {
                    Ok(names) => {
                        rows.extend(
                            names
                                .iter()
                                .map(|name| self.named_row(&accounts, name, locks)),
                        );
                        true
                    }
                    Err(failure) => {
                        failures.push(failure);
                        false
                    }
                };
                match accounts.saved() {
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
            failures,
        }
    }

    pub(crate) fn read(&mut self) -> View {
        let Listing {
            mut rows,
            selected,
            failures,
        } = self.listing(Locks::None);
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
        mark_same_accounts(&mut rows);
        View {
            rows,
            selected,
            overridden: overridden.map(|(variable, _)| variable),
            failure,
            login,
        }
    }
}

fn unsafe_row(name: &str, home: Option<String>, failure: String) -> Row {
    let mut row = row(name, home, None, State::Unsafe);
    row.failure = Some(failure);
    row
}

fn unregistered(accounts: &Store, name: &str) -> Option<String> {
    match accounts.open_home(name, false) {
        Ok(Some(home)) if matches!(present(&home, super::store::READY), Ok(true)) => None,
        Ok(_) => Some(not_signed_in(name)),
        Err(failure) => Some(failure),
    }
}
