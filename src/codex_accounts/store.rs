use crate::account_store::{access_hint, store, valid_name};
use crate::paths;
use crate::providers::codex::auth::identity::TokenSet;
use crate::providers::codex::auth::token_store::{StoredAuth, tokens_from_document};
use rustix::fs::{Mode, OFlags};
use std::fs::File;
use std::io::{ErrorKind, Read};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

const STORE: &str = "codex-accounts";
pub(super) const READY: &str = ".duolane-ready";
const SELECTED: &str = ".selected";
pub(super) const AUTH: &str = "auth.json";
pub(super) const FILE_LOCK: &str = "auth.json.duolane.lock";
pub(super) const AUTH_LIMIT: u64 = 256 * 1024;
const SELECTED_LIMIT: u64 = 64;

const INVALID_SELECTION: &str =
    "the saved Codex account selection is invalid; run duolane codex accounts use <name>";

pub(super) type Checked<T> = Result<T, String>;

pub(super) fn not_signed_in(name: &str) -> String {
    format!("Codex account {name} is not signed in; run duolane codex accounts login {name}")
}

pub(super) struct Auth {
    pub(super) stored: StoredAuth,
    pub(super) id_token: Option<String>,
    pub(super) email: Option<String>,
}

pub(super) struct Home {
    pub(super) ready: bool,
    pub(super) login: Option<Auth>,
    pub(super) auth_path: PathBuf,
    pub(super) dir: File,
}

pub(super) struct Store {
    pub(super) dir: File,
    parent: File,
    path: PathBuf,
}

fn explain(error: anyhow::Error, path: &Path, mode: u32) -> String {
    let fixable = std::fs::symlink_metadata(path).is_ok_and(|stat| {
        let kind = if mode == 0o700 {
            stat.is_dir()
        } else {
            stat.is_file() && stat.nlink() == 1
        };
        kind && stat.uid() == rustix::process::getuid().as_raw() && stat.mode() & 0o7777 != mode
    });
    let printable = path
        .to_str()
        .filter(|shown| fixable && crate::text::filter_terminal_text(shown) == *shown);
    match printable {
        Some(shown) => {
            let quoted = shown.replace('\'', r"'\''");
            format!("{error:#}; use `chmod -- {mode:o} '{quoted}'`")
        }
        None => format!("{error:#}"),
    }
}

fn explain_dir(error: anyhow::Error, path: &Path) -> String {
    explain(error, path, 0o700)
}

pub(super) fn explain_file(error: anyhow::Error, path: &Path) -> String {
    explain(error, path, 0o600)
}

pub(super) fn parse_login(bytes: &[u8]) -> Result<Option<Auth>, serde_json::Error> {
    Ok(parse_tokens(bytes)?.map(|tokens| Auth {
        email: tokens.email(),
        stored: tokens.auth,
        id_token: tokens.id_token,
    }))
}

pub(super) fn parse_tokens(bytes: &[u8]) -> Result<Option<TokenSet>, serde_json::Error> {
    let doc: serde_json::Value = serde_json::from_slice(bytes)?;
    Ok(tokens_from_document(&doc))
}

pub(super) fn read_login(home: &File) -> anyhow::Result<Option<Auth>> {
    match store::private_read(home, AUTH, AUTH_LIMIT)? {
        Some(bytes) => Ok(parse_login(&bytes)?),
        None => Ok(None),
    }
}

pub(super) fn present(dir: &File, name: &str) -> anyhow::Result<bool> {
    match rustix::fs::statat(dir, name, rustix::fs::AtFlags::SYMLINK_NOFOLLOW) {
        Ok(_) => Ok(true),
        Err(rustix::io::Errno::NOENT) => Ok(false),
        Err(error) => Err(error.into()),
    }
}

pub(super) fn unlink(dir: &File, name: &str) -> anyhow::Result<()> {
    match rustix::fs::unlinkat(dir, name, rustix::fs::AtFlags::empty()) {
        Ok(()) => Ok(rustix::fs::fsync(dir)?),
        Err(rustix::io::Errno::NOENT) => Ok(()),
        Err(error) => Err(anyhow::Error::new(std::io::Error::from(error))
            .context(format!("cannot delete {name}"))),
    }
}

pub(super) fn read_default_login(path: &Path) -> anyhow::Result<Option<Auth>> {
    let target = match std::fs::canonicalize(path) {
        Ok(target) => target,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let file = File::from(rustix::fs::open(
        &target,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC | OFlags::NOCTTY,
        Mode::empty(),
    )?);
    anyhow::ensure!(file.metadata()?.is_file(), "unsafe file type");
    let mut bytes = Vec::new();
    file.take(AUTH_LIMIT + 1).read_to_end(&mut bytes)?;
    anyhow::ensure!(bytes.len() as u64 <= AUTH_LIMIT, "file exceeds size limit");
    Ok(parse_login(&bytes)?)
}

pub(super) fn selected_name(content: &[u8]) -> Checked<String> {
    std::str::from_utf8(content)
        .ok()
        .filter(|_| content.len() as u64 <= SELECTED_LIMIT)
        .and_then(|value| value.strip_suffix('\n'))
        .filter(|name| super::valid_account(name))
        .map(str::to_owned)
        .ok_or_else(|| INVALID_SELECTION.to_owned())
}

impl Store {
    pub(super) fn open() -> Checked<Option<Self>> {
        Self::open_in(&paths::config_dir())
    }

    pub(super) fn open_in(config: &Path) -> Checked<Option<Self>> {
        let absent = std::fs::symlink_metadata(config.join(STORE))
            .is_err_and(|error| error.kind() == ErrorKind::NotFound);
        if absent {
            return Ok(None);
        }
        let show = |error: anyhow::Error| format!("{error:#}");
        let Some(config) = store::checked_canonical_dir(config, false).map_err(show)? else {
            return Ok(None);
        };
        let Some(parent) = store::checked_dir(&config, false).map_err(show)? else {
            return Ok(None);
        };
        let path = config.join(STORE);
        let dir = store::checked_private_child(&parent, STORE, false)
            .map_err(|error| explain_dir(error, &path))?;
        Ok(dir.map(|dir| Self { dir, parent, path }))
    }

    pub(super) fn create_in(config: &Path) -> Checked<Self> {
        let show = |error: anyhow::Error| format!("{error:#}");
        let missing = || "cannot create the config directory".to_owned();
        let config = store::checked_canonical_dir(config, true)
            .map_err(show)?
            .ok_or_else(missing)?;
        let parent = store::checked_dir(&config, false)
            .map_err(show)?
            .ok_or_else(missing)?;
        let path = config.join(STORE);
        let dir = store::checked_private_child(&parent, STORE, true)
            .map_err(|error| explain_dir(error, &path))?
            .ok_or_else(missing)?;
        Ok(Self { dir, parent, path })
    }

    pub(super) fn home_path(&self, name: &str) -> PathBuf {
        self.path.join(name)
    }

    pub(super) fn open_home(&self, name: &str, create: bool) -> Checked<Option<File>> {
        store::checked_private_child(&self.dir, name, create)
            .map_err(|error| explain_dir(error, &self.home_path(name)))
    }

    pub(super) fn names(&self) -> Checked<Vec<String>> {
        let mut names: Vec<String> = store::list_private_child(&self.parent, STORE)
            .map_err(|error| explain_dir(error, &self.path))?
            .unwrap_or_default()
            .into_iter()
            .filter_map(|name| name.into_string().ok())
            .filter(|name| valid_name(name))
            .collect();
        names.sort();
        Ok(names)
    }

    pub(super) fn selection(&self) -> Checked<Option<Vec<u8>>> {
        let path = self.path.join(SELECTED);
        let file = store::open_existing_private_readonly(&self.dir, SELECTED)
            .map_err(|error| explain_file(error, &path))?;
        let Some(file) = file else {
            return Ok(None);
        };
        let mut bytes = Vec::new();
        file.take(SELECTED_LIMIT + 1)
            .read_to_end(&mut bytes)
            .map_err(|error| format!("cannot read {path:?}: {error}"))?;
        Ok(Some(bytes))
    }

    pub(super) fn saved(&self) -> Checked<Option<String>> {
        self.selection()?.as_deref().map(selected_name).transpose()
    }

    pub(super) fn home(&self, name: &str) -> Checked<Option<Home>> {
        let path = self.home_path(name);
        let Some(dir) = self.open_home(name, false)? else {
            return Ok(None);
        };
        let auth_path = path.join(AUTH);
        let login = self.checked_login(&dir, name)?;
        let ready = self.marker(&dir, name)?;
        Ok(Some(Home {
            ready,
            login,
            auth_path,
            dir,
        }))
    }

    pub(super) fn checked_login(&self, dir: &File, name: &str) -> Checked<Option<Auth>> {
        let path = self.home_path(name).join(AUTH);
        Ok(store::private_read(dir, AUTH, AUTH_LIMIT)
            .map_err(|error| explain_file(error, &path))?
            .map(|bytes| parse_login(&bytes))
            .transpose()
            .map_err(|_| format!("{path:?} is not valid JSON"))?
            .flatten())
    }

    pub(super) fn marker(&self, dir: &File, name: &str) -> Checked<bool> {
        Ok(store::private_read(dir, READY, 64)
            .map_err(|error| explain_file(error, &self.home_path(name).join(READY)))?
            .is_some())
    }

    pub(super) fn registered(&self, name: &str) -> Checked<Home> {
        self.require_registered(name, self.home(name)?)
    }

    pub(super) fn require_registered(&self, name: &str, home: Option<Home>) -> Checked<Home> {
        let home = home
            .filter(|home| home.ready)
            .ok_or_else(|| not_signed_in(name))?;
        self.check_file_lock(&home.dir, name)?;
        Ok(home)
    }

    pub(super) fn check_file_lock(&self, dir: &File, name: &str) -> Checked<()> {
        let path = self.path.join(name).join(FILE_LOCK);
        store::open_existing_private_readonly(dir, FILE_LOCK)
            .map_err(|error| explain_file(error, &path))?
            .ok_or_else(|| {
                let missing = anyhow::anyhow!("the lock file is missing");
                format!(
                    "{:#}",
                    access_hint::file_error(dir, FILE_LOCK, "use", missing)
                )
            })?;
        Ok(())
    }

    pub(super) fn selected_path(&self) -> PathBuf {
        self.path.join(SELECTED)
    }
}
