use super::roster::{Locks, Parsed, Reader, mark_twins, saved_login};
use super::test_support::{chmod, jwt, login, private_file};
use super::view::{LoginBinding, Row, State};
use serde_json::{Value, json};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

struct Store {
    _temp: tempfile::TempDir,
    root: PathBuf,
}

impl Store {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        for dir in ["config", "home", "home/.codex", "config/codex-accounts"] {
            std::fs::create_dir(root.join(dir)).unwrap();
            chmod(&root.join(dir), 0o700);
        }
        unsafe {
            std::env::remove_var("CODEX_HOME");
            std::env::remove_var("DUOLANE_CODEX_AUTH_FILE");
            std::env::set_var("HOME", root.join("home"));
            std::env::set_var("DUOLANE_CONFIG_DIR", root.join("config"));
        }
        Self { _temp: temp, root }
    }

    fn store(&self) -> PathBuf {
        self.root.join("config/codex-accounts")
    }

    fn default(&self, login: &Value) {
        private_file(
            &self.root.join("home/.codex/auth.json"),
            login.to_string().as_bytes(),
        );
    }

    fn home(&self, name: &str, login: &Value) -> PathBuf {
        let home = self.store().join(name);
        std::fs::create_dir(&home).unwrap();
        chmod(&home, 0o700);
        private_file(&home.join(".duolane-ready"), b"ready\n");
        private_file(&home.join("auth.json.duolane.lock"), b"");
        private_file(&home.join("auth.json"), login.to_string().as_bytes());
        home
    }

    fn select(&self, name: &str) {
        private_file(
            &self.store().join(".selected"),
            format!("{name}\n").as_bytes(),
        );
    }
}

fn expired(label: &str, refresh: bool) -> Value {
    json!({"tokens": {
        "access_token": jwt(&json!({"exp": 1, "toy": label})),
        "refresh_token": if refresh { format!("toy-refresh-{label}") } else { String::new() },
        "account_id": label,
    }})
}

fn files(root: &Path) -> Vec<(PathBuf, u64, u32, i64, i64)> {
    let mut found = Vec::new();
    let mut pending = vec![root.to_owned()];
    while let Some(dir) = pending.pop() {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let stat = std::fs::symlink_metadata(&path).unwrap();
            if stat.is_dir() {
                pending.push(path.clone());
            }
            found.push((
                path,
                stat.len(),
                stat.mode(),
                stat.mtime(),
                stat.mtime_nsec(),
            ));
        }
    }
    found.sort();
    found
}

#[test]
fn monitor_rows_match_codex_accounts_list() {
    let store = Store::new();
    store.default(&login("default", Some("one"), Some("Dev@example.com")));
    store.home("twin", &login("twin", Some("one"), Some("dev@example.com")));
    store.home("later", &expired("later", true));
    store.home("gone", &expired("gone", false));
    let unready = store.home("unready", &login("unready", Some("two"), None));
    std::fs::remove_file(unready.join(".duolane-ready")).unwrap();
    let open = store.home("open", &login("open", Some("three"), None));
    chmod(&open.join("auth.json"), 0o644);
    store.select("unready");

    let view = Reader::default().read();
    let mut listed = Reader::default().listing(Locks::Shared);
    mark_twins(&mut listed.rows);
    assert!(view.rows == listed.rows);
    assert!(view.selected == listed.selected);
    assert!(view.failure.as_ref() == listed.failures.first());
    assert!(view.login.is_none());
    let states: Vec<_> = view
        .rows
        .iter()
        .map(|row| (row.name.as_str(), row.state, row.same_as.as_deref()))
        .collect();
    assert!(
        states
            == [
                ("default", State::SignedIn, None),
                ("gone", State::Expired, None),
                ("later", State::RefreshesOnUse, None),
                ("open", State::Unsafe, None),
                ("twin", State::SignedIn, Some("default")),
                ("unready", State::NotSignedIn, None),
            ]
    );
}

#[test]
fn a_row_has_the_account_id_that_requests_send() {
    let store = Store::new();
    let legacy = |access: Value| {
        json!({"tokens": {
            "id_token": jwt(&json!({"organizations": [{"id": "toy-org"}]})),
            "access_token": jwt(&access),
            "account_id": "toy-org",
        }})
    };
    let claim = json!({"chatgpt_account_id": "toy-account"});
    store.home("claimed", &legacy(claim));
    store.home("listed", &legacy(json!({})));
    let view = Reader::default().read();
    let account = |name| view.row(name).unwrap().binding.account.as_deref();
    assert!(account("claimed") == Some("toy-account"));
    assert!(account("listed") == Some("toy-org"));
}

#[test]
fn reading_accounts_takes_no_lock_and_writes_nothing() {
    let store = Store::new();
    store.default(&login("default", Some("one"), None));
    let home = store.home("work", &login("work", Some("two"), None));
    store.select("work");
    let account = store.store().join(".account-work.lock");
    private_file(&account, b"");
    let held: Vec<_> = [account, home.join("auth.json.duolane.lock")]
        .into_iter()
        .map(|path| {
            let file = std::fs::File::open(path).unwrap();
            file.try_lock().unwrap();
            file
        })
        .collect();
    store.home("idle", &login("idle", Some("three"), None));
    let before = files(&store.root);

    let mut reader = Reader::default();
    let first = reader.read();
    let second = reader.read();

    assert!(before == files(&store.root));
    assert!(first == second);
    assert!(first.rows.iter().all(|row| row.state == State::SignedIn));
    assert!(first.login_row().is_some_and(|row| row.name == "work"));
    drop(held);
}

#[test]
fn account_reader_keeps_no_token() {
    let store = Store::new();
    store.default(&login("default", Some("one"), Some("a@example.com")));
    store.home("work", &login("work", Some("two"), Some("b@example.com")));
    store.select("work");
    let over = store.root.join("over");
    std::fs::create_dir(&over).unwrap();
    private_file(
        &over.join("auth.json"),
        login("over", Some("three"), None).to_string().as_bytes(),
    );
    unsafe { std::env::set_var("CODEX_HOME", &over) };

    let mut reader = Reader::default();
    let view = reader.read();

    let Reader { cache } = &reader;
    let mut kept = Vec::new();
    for (name, (_, login)) in cache {
        kept.push(name.clone());
        let Ok(Some(parsed)) = login else {
            continue;
        };
        let Parsed {
            email,
            account,
            subject,
            expires: _,
            refreshable: _,
            credential: _,
        } = parsed;
        kept.extend([email, account, subject].into_iter().flatten().cloned());
    }
    for row in &view.rows {
        let Row {
            name,
            binding,
            expires: _,
            credential: _,
            state: _,
            failure,
            unreadable: _,
            same_as,
        } = row;
        let LoginBinding {
            home,
            account,
            email,
            subject,
        } = binding;
        kept.push(name.clone());
        kept.extend(home.iter().map(|home| format!("{home:?}")));
        kept.extend(
            [account, email, subject, failure, same_as]
                .into_iter()
                .flatten()
                .cloned(),
        );
    }
    let kept = kept.join(" ");

    assert!(view.rows.len() == 3);
    assert!(kept.contains("b@example.com"));
    assert!(!kept.contains("toy-default") && !kept.contains("toy-work"));
    assert!(!kept.contains("toy-over") && !kept.contains("toy-refresh"));
}

fn with_expiry(label: &str, expires: Option<u64>) -> Value {
    let claims = expires.map_or_else(
        || json!({"toy": label}),
        |expires| json!({"toy": label, "exp": expires}),
    );
    json!({"tokens": {
        "access_token": jwt(&claims),
        "refresh_token": "toy-refresh",
        "account_id": label,
    }})
}

#[test]
fn token_without_expiry_stays_signed_in() {
    let store = Store::new();
    store.home("work", &with_expiry("work", None));

    let view = Reader::default().read();
    let listed = Reader::default().listing(Locks::Shared);

    for rows in [&view.rows, &listed.rows] {
        let row = rows.iter().find(|row| row.name == "work").unwrap();
        assert!(row.state == State::SignedIn && row.expires.is_none());
    }
}

#[test]
fn cached_login_turns_to_refreshes_on_use() {
    let store = Store::new();
    let now = u64::try_from(jiff::Timestamp::now().as_second()).unwrap();
    store.home("work", &with_expiry("work", Some(now + 3)));
    let mut reader = Reader::default();
    let state = |reader: &mut Reader| reader.read().row("work").map(|row| row.state);

    assert!(state(&mut reader) == Some(State::SignedIn));
    std::thread::sleep(std::time::Duration::from_millis(3_100));
    assert!(state(&mut reader) == Some(State::RefreshesOnUse));
}

#[test]
fn unsafe_default_keeps_its_check_error() {
    let store = Store::new();
    store.default(&login("default", Some("one"), None));
    let path = store.root.join("home/.codex/auth.json");
    std::fs::write(&path, b"not json").unwrap();

    let view = Reader::default().read();
    let row = view.row("default").unwrap();
    assert!(row.state == State::Unsafe);
    assert!(
        row.failure
            .as_deref()
            .is_some_and(|failure| failure.contains("auth.json"))
    );

    unsafe { std::env::set_var("CODEX_HOME", store.root.join("home/.codex")) };
    let view = Reader::default().read();
    let row = view.row("(override)").unwrap();
    assert!(row.state == State::Unsafe && row.failure.is_none());
}

#[test]
fn reader_forgets_removed_accounts() {
    let store = Store::new();
    store.home("gone", &login("gone", Some("one"), None));
    store.home("work", &login("work", Some("two"), None));
    let mut reader = Reader::default();
    reader.read();
    assert!(reader.cache.contains_key("gone"));

    std::fs::remove_dir_all(store.store().join("gone")).unwrap();
    reader.read();

    assert!(!reader.cache.contains_key("gone") && reader.cache.contains_key("work"));
}

#[test]
fn a_saved_login_needs_a_safe_file_lock() {
    let store = Store::new();
    let lock = store
        .home("work", &login("work", Some("one"), Some("a@x.test")))
        .join("auth.json.duolane.lock");
    assert!(saved_login("work").is_some());
    chmod(&lock, 0o644);
    assert!(saved_login("work").is_none());
    std::fs::remove_file(&lock).unwrap();
    assert!(saved_login("work").is_none());
}

#[test]
fn the_recorded_login_does_not_depend_on_the_marker_or_the_file_lock() {
    let signed_in = login("work", Some("one"), Some("a@x.test"));
    for saved in [Some(signed_in.to_string()), None, Some("{".to_owned())] {
        let store = Store::new();
        let home = store.home("work", &signed_in);
        match &saved {
            Some(saved) => private_file(&home.join("auth.json"), saved.as_bytes()),
            None => std::fs::remove_file(home.join("auth.json")).unwrap(),
        }
        let recorded = || {
            let row = Reader::default().read().row("work").cloned().unwrap();
            (row.state, row.recorded_login())
        };
        let (_, before) = recorded();
        assert!((before == "absent") == saved.is_none());
        for file in ["auth.json.duolane.lock", ".duolane-ready"] {
            for removed in [false, true] {
                chmod(&home.join(file), 0o644);
                if removed {
                    std::fs::remove_file(home.join(file)).unwrap();
                }
                let (state, now) = recorded();
                assert!(
                    now == before && state != State::SignedIn,
                    "{file} {removed}"
                );
                private_file(&home.join(file), b"ready\n");
            }
        }
    }
}
