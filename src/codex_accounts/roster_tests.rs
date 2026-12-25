use super::roster::{Locks, Reader, mark_same_accounts};
use super::test_support::{chmod, jwt, login, private_file};
use super::view::State;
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
    mark_same_accounts(&mut listed.rows);
    let mut view = view;
    for row in view.rows.iter_mut().chain(&mut listed.rows) {
        row.expires = None;
    }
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
    let held = format!("{reader:?} {view:?}");

    assert!(view.rows.len() == 3);
    assert!(held.contains("b@example.com"));
    assert!(!held.contains("toy-default") && !held.contains("toy-work"));
    assert!(!held.contains("toy-over") && !held.contains("toy-refresh"));
}
