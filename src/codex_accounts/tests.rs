use super::commands::{Host, WAITS, Waits, select_in};
use super::login::login_in;
use super::remove::{delete_home, open_target, remove_in};
use super::view::{ACCOUNT_CHANGED, Expected, LoginBinding, SavedSelection};
use crate::account_store::store::LOCK_POLLS;
use crate::codex_accounts::HomeIdentity;
use std::fs::{File, Permissions};
use std::io::{BufRead, BufReader};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

const LONG: Duration = Duration::from_secs(60);

#[path = "../../tests/support/fifos.rs"]
mod fifos;
#[path = "../../tests/support/hold.rs"]
mod hold;

struct Fixture {
    temp: tempfile::TempDir,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fifos::release(self.temp.path());
    }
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
        fixture.fifo("hold");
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

    fn fifo(&self, name: &str) -> PathBuf {
        let path = self.temp.path().join(name);
        let c_path = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
        assert!(unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) } == 0);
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
    select_in(fixture.temp.path(), "work", LONG, &cancelled, None, || {
        assert!(std::fs::read(fixture.store().join(".selected")).unwrap() == b"work\n");
        assert!(locks.iter().all(|lock| !fixture.free(lock)));
        observed = true;
    })
    .unwrap();
    assert!(observed && locks.iter().all(|lock| fixture.free(lock)));
}

#[test]
fn use_checks_selection_and_login_after_it_gets_the_selector_lock() {
    for login_changes in [false, true] {
        let fixture = Fixture::new();
        let write = |path: PathBuf, content: &str| {
            std::fs::write(&path, content).unwrap();
            chmod(&path, 0o600);
        };
        let (selected, auth) = (
            fixture.store().join(".selected"),
            fixture.home().join("auth.json"),
        );
        write(selected.clone(), "default\n");
        write(fixture.store().join(".selector.lock"), "");
        let home = File::open(fixture.home()).unwrap();
        let config = fixture.temp.path().canonicalize().unwrap();
        let binding = LoginBinding {
            home: Some(HomeIdentity::new(
                config.join("codex-accounts/work"),
                &home.metadata().unwrap(),
            )),
            ..Default::default()
        };
        let selection = SavedSelection::Content(b"default\n".to_vec());
        let expected = Expected {
            selection: &selection,
            binding: &binding,
        };
        let cancelled = AtomicBool::new(false);
        let select = || select_in(&config, "work", LONG, &cancelled, Some(expected), || {});

        let held = fixture.held(&fixture.store().join(".selector.lock"));
        let before = LOCK_POLLS.load(Ordering::SeqCst);
        let refused = std::thread::scope(|scope| {
            let waiting = scope.spawn(select);
            while LOCK_POLLS.load(Ordering::SeqCst) == before && !waiting.is_finished() {
                std::thread::yield_now();
            }
            if login_changes {
                write(
                    auth.clone(),
                    r#"{"tokens":{"access_token":"toy","refresh_token":"toy","account_id":"other"}}"#,
                );
            } else {
                write(selected.clone(), "other\n");
            }
            drop(held);
            waiting.join().unwrap().unwrap_err().to_string()
        });
        let (text, kept) = if login_changes {
            (ACCOUNT_CHANGED, "default\n")
        } else {
            ("Selection not saved; reload and retry", "other\n")
        };
        assert!(refused == text, "{login_changes}");
        assert!(std::fs::read(&selected).unwrap() == kept.as_bytes());

        write(selected.clone(), "default\n");
        write(
            auth,
            r#"{"tokens":{"access_token":"toy","refresh_token":"toy"}}"#,
        );
        select().unwrap();
        assert!(std::fs::read(&selected).unwrap() == b"work\n");
    }
}

#[test]
fn use_checks_a_confirmed_default_login_after_it_gets_the_selector_lock() {
    let fixture = Fixture::new();
    let path = fixture.temp.path().join(".codex/auth.json");
    std::fs::create_dir(path.parent().unwrap()).unwrap();
    unsafe { std::env::set_var("HOME", fixture.temp.path()) };
    std::fs::write(&path, r#"{"tokens":{"access_token":"toy"}}"#).unwrap();
    let lock = fixture.store().join(".selector.lock");
    std::fs::write(&lock, b"").unwrap();
    chmod(&lock, 0o600);
    let (selection, binding) = Default::default();
    let expected = Expected {
        selection: &selection,
        binding: &binding,
    };
    let cancelled = AtomicBool::new(false);
    let select = |expected| {
        select_in(
            fixture.temp.path(),
            "default",
            LONG,
            &cancelled,
            expected,
            || {},
        )
    };
    let held = fixture.held(&lock);
    let before = LOCK_POLLS.load(Ordering::SeqCst);
    let refused = std::thread::scope(|scope| {
        let waiting = scope.spawn(|| select(Some(expected)));
        while LOCK_POLLS.load(Ordering::SeqCst) == before && !waiting.is_finished() {
            std::thread::yield_now();
        }
        std::fs::remove_file(&path).unwrap();
        drop(held);
        waiting.join().unwrap()
    });
    let text = refused.map_err(|error| error.to_string());
    assert!(text == Err("default is not signed in; run codex login".into()));
    assert!(!fixture.store().join(".selected").exists());
    assert!(select(None).is_ok());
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
        None,
        || {},
    );
    assert!(busy.unwrap_err().to_string() == "the account selection is being changed; retry");
    assert!(!fixture.store().join(".selected").exists());
}

#[test]
fn login_and_remove_wait_for_their_locks_before_changing_anything() {
    const ACCOUNT: &str = ".account-work.lock";
    const FILE: &str = "work/auth.json.duolane.lock";
    for (remove, lock, logged, taken) in [
        (false, ACCOUNT, "", &[][..]),
        (false, FILE, "", &[ACCOUNT]),
        (true, ACCOUNT, "", &[]),
        (true, FILE, "", &[ACCOUNT]),
        (true, ".selector.lock", "logout\n", &[ACCOUNT, FILE]),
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
        let mut on_wait = |_: Option<&str>| {
            if held.take().is_some() {
                waited = true;
                assert!(fixture.log() == logged);
                for name in taken {
                    assert!(!fixture.free(&fixture.store().join(name)));
                }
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
            waits: WAITS,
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
fn a_hanging_model_list_does_not_stop_login_or_keep_its_locks() {
    let fixture = Fixture::new();
    let go = fixture.fifo("go");
    let codex = fixture.codex(&format!(
        "case \"$1\" in login) echo '{{\"tokens\":{{\"access_token\":\"a\",\"refresh_token\":\"b\"}}}}' > auth.json; ({}) >/dev/null 2>&1 </dev/null & ;; debug) exec {} >/dev/null ;; esac",
        hold::read_line("$dir/go"),
        hold::hold("$dir/hold"),
    ));
    let cancelled = AtomicBool::new(false);
    let mut host = Host {
        config: fixture.temp.path(),
        limit: Duration::from_secs(2),
        cancelled: &cancelled,
        on_wait: &mut |_| {},
        waits: WAITS,
    };
    login_in(&mut host, &codex, "work", None, false).unwrap();
    assert!(fixture.home().join(".duolane-ready").exists());
    let free = [".account-work.lock", "work/auth.json.duolane.lock"]
        .map(|name| fixture.free(&fixture.store().join(name)));
    std::fs::write(go, b"go\n").unwrap();
    assert!(free == [true, true]);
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

#[test]
fn a_logout_timeout_keeps_the_account() {
    let fixture = Fixture::new();
    let codex = fixture.codex(&format!("exec {} >/dev/null", hold::hold("$dir/hold")));
    let cancelled = AtomicBool::new(false);
    let mut host = Host {
        config: fixture.temp.path(),
        limit: Duration::ZERO,
        cancelled: &cancelled,
        on_wait: &mut |_| {},
        waits: WAITS,
    };
    let target = open_target(fixture.temp.path(), "work", None).unwrap();
    let failed = remove_in(&mut host, || Ok(codex), &target).unwrap_err();
    assert!(failed.to_string() == "Codex logout failed; account kept");
    assert!(fixture.home().join(".duolane-ready").exists());
}

#[test]
fn remove_is_busy_while_login_runs() {
    let fixture = Fixture::new();
    let [ready, go] = ["ready", "go"].map(|name| fixture.fifo(name));
    let codex = fixture.codex(&format!(
        "[ \"$1\" != login ] || {{ echo > \"$dir/ready\"; {}; exit 1; }}",
        hold::read_line("$dir/go")
    ));
    let config = fixture.temp.path().to_path_buf();
    let program = codex.clone();
    let login = std::thread::spawn(move || {
        let cancelled = AtomicBool::new(false);
        let mut host = Host {
            config: &config,
            limit: LONG,
            cancelled: &cancelled,
            on_wait: &mut |_| {},
            waits: WAITS,
        };
        login_in(&mut host, &program, "work", None, false).is_err()
    });
    let (send, started) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut line = String::new();
        let read = File::open(ready).and_then(|file| BufReader::new(file).read_line(&mut line));
        send.send(read.is_ok() && line.ends_with('\n'))
    });
    assert!(started.recv_timeout(LONG).unwrap());

    let cancelled = AtomicBool::new(false);
    let mut host = Host {
        config: fixture.temp.path(),
        limit: LONG,
        cancelled: &cancelled,
        on_wait: &mut |_| {},
        waits: Waits {
            account: Duration::ZERO,
            file: Duration::ZERO,
            selector: Duration::ZERO,
        },
    };
    let target = open_target(fixture.temp.path(), "work", None).unwrap();
    let busy = remove_in(&mut host, || Ok(codex.clone()), &target).unwrap_err();
    assert!(
        busy.to_string()
            == "another sign-in, removal, or token refresh is running for work; retry when it finishes"
    );
    std::fs::write(go, b"go\n").unwrap();
    assert!(login.join().unwrap());
}

#[test]
fn each_walk_refuses_a_directory_it_cannot_read() {
    let fixture = Fixture::new();
    let closed = fixture.home().join("closed");
    std::fs::create_dir(&closed).unwrap();
    chmod(&closed, 0);
    let first = open_target(fixture.temp.path(), "work", None);
    assert!(first.is_err());
    chmod(&closed, 0o700);
    let target = open_target(fixture.temp.path(), "work", None).unwrap();
    chmod(&closed, 0);
    let codex = fixture.codex("");
    let cancelled = AtomicBool::new(false);
    let mut host = Host {
        config: fixture.temp.path(),
        limit: LONG,
        cancelled: &cancelled,
        on_wait: &mut |_| {},
        waits: WAITS,
    };
    let second = remove_in(&mut host, || Ok(codex), &target);
    chmod(&closed, 0o700);
    assert!(second.unwrap_err().to_string().contains("nothing changed"));
    assert!(fixture.log().is_empty() && fixture.home().join(".duolane-ready").exists());
}
