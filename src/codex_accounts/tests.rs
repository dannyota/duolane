use super::commands::{Host, select_in};
use super::login::login_in;
use super::remove::{delete_home, open_target, remove_in};
use std::fs::{File, Permissions};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::Duration;

const LONG: Duration = Duration::from_secs(60);

struct Fixture {
    temp: tempfile::TempDir,
}

fn chmod(path: &Path, mode: u32) {
    std::fs::set_permissions(path, Permissions::from_mode(mode)).unwrap();
}

impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let fixture = Self { temp };
        for dir in [fixture.store(), fixture.home()] {
            std::fs::create_dir(&dir).unwrap();
            chmod(&dir, 0o700);
        }
        for (name, content) in [
            (".duolane-ready", "ready\n"),
            ("auth.json.duolane.lock", ""),
            (
                "auth.json",
                r#"{"tokens":{"access_token":"toy","refresh_token":"toy"}}"#,
            ),
        ] {
            let path = fixture.home().join(name);
            std::fs::write(&path, content).unwrap();
            chmod(&path, 0o600);
        }
        chmod(fixture.temp.path(), 0o700);
        fixture
    }

    fn store(&self) -> PathBuf {
        self.temp.path().join("codex-accounts")
    }

    fn home(&self) -> PathBuf {
        self.store().join("work")
    }

    fn codex(&self, script: &str) -> PathBuf {
        let path = self.temp.path().join("codex");
        let script = format!("#!/bin/sh\ndir=${{0%/*}}\necho \"$*\" >> \"$dir/log\"\n{script}\n");
        std::fs::write(&path, script).unwrap();
        chmod(&path, 0o700);
        path
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.temp.path().join("log")).unwrap_or_default()
    }

    fn held(&self, path: &Path) -> File {
        let file = File::open(path).unwrap();
        file.try_lock().unwrap();
        file
    }

    fn free(&self, path: &Path) -> bool {
        File::open(path).unwrap().try_lock().is_ok()
    }
}

#[test]
fn use_holds_both_locks_until_the_selection_is_written() {
    let fixture = Fixture::new();
    let locks = [".account-work.lock", ".selector.lock"].map(|name| fixture.store().join(name));
    let mut observed = false;
    let cancelled = AtomicBool::new(false);
    select_in(fixture.temp.path(), "work", LONG, &cancelled, || {
        assert!(std::fs::read(fixture.store().join(".selected")).unwrap() == b"work\n");
        assert!(locks.iter().all(|lock| !fixture.free(lock)));
        observed = true;
    })
    .unwrap();
    assert!(observed && locks.iter().all(|lock| fixture.free(lock)));
}

#[test]
fn use_reports_a_busy_selector_lock() {
    let fixture = Fixture::new();
    let path = fixture.store().join(".selector.lock");
    std::fs::write(&path, b"").unwrap();
    chmod(&path, 0o600);
    let _held = fixture.held(&path);
    let cancelled = AtomicBool::new(false);
    let busy = select_in(
        fixture.temp.path(),
        "work",
        Duration::ZERO,
        &cancelled,
        || {},
    );
    assert!(busy.unwrap_err().to_string() == "the account selection is being changed; retry");
    assert!(!fixture.store().join(".selected").exists());
}

#[test]
fn login_and_remove_wait_for_their_locks_before_changing_anything() {
    for (remove, lock, logged) in [
        (false, ".account-work.lock", ""),
        (false, "work/auth.json.duolane.lock", ""),
        (true, ".account-work.lock", ""),
        (true, "work/auth.json.duolane.lock", ""),
        (true, ".selector.lock", "logout\n"),
    ] {
        let fixture = Fixture::new();
        let codex = fixture.codex(
            "[ \"$1\" != login ] || echo '{\"tokens\":{\"access_token\":\"a\",\"refresh_token\":\"b\"}}' > auth.json",
        );
        let lock = fixture.store().join(lock);
        if !lock.exists() {
            std::fs::write(&lock, b"").unwrap();
            chmod(&lock, 0o600);
        }
        let mut held = Some(fixture.held(&lock));
        let mut waited = false;
        let cancelled = AtomicBool::new(false);
        let mut on_wait = || {
            if held.take().is_some() {
                waited = true;
                assert!(fixture.log() == logged);
                assert!(fixture.home().join(".duolane-ready").exists());
                assert!(fixture.home().join("auth.json").exists());
                assert!(!fixture.store().join(".selected").exists());
            }
        };
        let mut host = Host {
            config: fixture.temp.path(),
            limit: LONG,
            cancelled: &cancelled,
            on_wait: &mut on_wait,
        };
        if remove {
            let target = open_target(fixture.temp.path(), "work", None).unwrap();
            remove_in(&mut host, || Ok(codex.clone()), &target).unwrap();
            assert!(fixture.log() == "logout\n" && !fixture.home().exists());
        } else {
            login_in(&mut host, &codex, "work", None, false).unwrap();
            assert!(fixture.log() == "logout\nlogin\ndebug models\n");
        }
        assert!(waited);
    }
}

#[test]
fn a_hanging_model_list_does_not_stop_login() {
    let fixture = Fixture::new();
    let codex = fixture.codex(
        "case \"$1\" in login) echo '{\"tokens\":{\"access_token\":\"a\",\"refresh_token\":\"b\"}}' > auth.json ;; debug) exec /bin/sleep 600 ;; esac",
    );
    let cancelled = AtomicBool::new(false);
    let mut host = Host {
        config: fixture.temp.path(),
        limit: Duration::from_secs(2),
        cancelled: &cancelled,
        on_wait: &mut || {},
    };
    login_in(&mut host, &codex, "work", None, false).unwrap();
    assert!(fixture.home().join(".duolane-ready").exists());
}

#[test]
fn remove_unregisters_the_home_before_deleting_it() {
    let fixture = Fixture::new();
    let store = File::open(fixture.store()).unwrap();
    let home = File::open(fixture.home()).unwrap();
    let mut observed = false;
    delete_home(&store, "work", &home, || {
        assert!(!fixture.home().join(".duolane-ready").exists());
        assert!(fixture.home().join("auth.json").exists());
        observed = true;
    })
    .unwrap();
    assert!(observed && !fixture.home().exists());
}
