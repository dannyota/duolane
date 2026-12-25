use super::super::identity::{LoginChange, LoginIdentity};
use super::super::token_store::{LockClock, tokens_from_document};
use super::*;
use crate::codex_accounts::test_support::{TestHome, chmod, jwt};
use crate::providers::codex::client_headers::build_codex_headers;
use crate::providers::codex::client_test_support::{against_mock, read_http_request, watchdog};
use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;

const NOWHERE: &str = "http://127.0.0.1:1/oauth/token";

struct StepClock {
    elapsed: Mutex<Duration>,
    on_sleep: Box<dyn Fn(Duration) + Send + Sync>,
}

impl LockClock for StepClock {
    fn now(&self) -> Duration {
        *self.elapsed.lock().unwrap()
    }

    fn sleep(&self, period: Duration) {
        let mut elapsed = self.elapsed.lock().unwrap();
        *elapsed += period;
        (self.on_sleep)(*elapsed);
    }
}

fn clock(on_sleep: impl Fn(Duration) + Send + Sync + 'static) -> Arc<StepClock> {
    Arc::new(StepClock {
        elapsed: Mutex::default(),
        on_sleep: Box::new(on_sleep),
    })
}

fn manager(
    home: &TestHome,
    clock: Arc<StepClock>,
    token_endpoint: &str,
) -> CodexAuthManager<CodexCliAuthStore> {
    let binding = home.bind();
    let store = CodexCliAuthStore::bound(binding.clone()).with_lock_clock(clock);
    let mut manager = CodexAuthManager::new_with_token_endpoint(
        CodexTokenStore::new(store),
        token_endpoint.to_owned(),
    );
    manager.refresh_state = binding.refresh_state().unwrap();
    manager
}

fn expiring_in(seconds: u64) -> Value {
    json!({"tokens": {
        "access_token": jwt(&json!({"exp": now_ms() / 1000 + seconds})),
        "refresh_token": "toy-refresh",
        "account_id": "toy-account",
        "id_token": "toy-old-id",
    }})
}

fn access(login: &Value) -> &str {
    login["tokens"]["access_token"].as_str().unwrap()
}

fn is_selection(result: anyhow::Result<StoredAuth>) -> bool {
    result.is_err_and(|error| classify_auth_failure(&error) == AuthFailure::Selection)
}

fn is_transient(result: anyhow::Result<StoredAuth>) -> bool {
    result.is_err_and(|error| classify_auth_failure(&error) == AuthFailure::Transient)
}

async fn answer(listener: tokio::net::TcpListener, body: Value, received: impl FnOnce()) {
    let (mut stream, _) = listener.accept().await.unwrap();
    read_http_request(&mut stream).await;
    received();
    let body = body.to_string();
    let response = format!(
        "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(response.as_bytes()).await.unwrap();
}

#[tokio::test]
async fn a_refresh_waits_for_the_file_lock_and_holds_it_until_the_save() {
    let home = TestHome::new(&expiring_in(0));
    let command = home.lock();
    command.lock().unwrap();
    let command = Mutex::new(Some(command));
    let released = Arc::new(Mutex::new(Duration::ZERO));
    let clock = clock({
        let released = released.clone();
        move |elapsed| {
            if elapsed >= Duration::from_secs(1) && command.lock().unwrap().take().is_some() {
                *released.lock().unwrap() = elapsed;
            }
        }
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/oauth/token", listener.local_addr().unwrap());
    let manager = manager(&home, clock, &url);
    let lock = home.lock();
    let id_token = jwt(&json!({"email": "toy@example.com"}));
    let tokens =
        json!({"access_token": "toy-new", "refresh_token": "toy-next", "id_token": id_token});
    let server = tokio::spawn(answer(listener, tokens, move || {
        assert!(*released.lock().unwrap() == Duration::from_secs(1));
        assert!(
            lock.try_lock().is_err(),
            "the exchange ran without the lock"
        );
    }));
    let (refreshed, ()) = against_mock(server, manager.get_auth()).await;
    assert!(refreshed.is_ok_and(|auth| auth.access == "toy-new"));
    assert!(home.lock().try_lock().is_ok());
    assert!(access(&home.saved()) == "toy-new");
    std::fs::remove_file(home.path.join("auth.json")).unwrap();
    let kept = manager.get_auth().await;
    assert!(kept.is_ok_and(|auth| auth.access == "toy-new"));
}

struct WatchedSave {
    store: CodexCliAuthStore,
    lock: std::fs::File,
    locked: Arc<Mutex<Vec<bool>>>,
}

impl AuthStorage<StoredAuth> for WatchedSave {
    fn load(&self) -> anyhow::Result<Option<StoredAuth>> {
        self.store.load()
    }

    fn save(&self, value: StoredAuth) -> anyhow::Result<()> {
        self.save_with_id_token(value, None)
    }

    fn clear(&self) -> anyhow::Result<()> {
        self.store.clear()
    }

    fn path(&self) -> String {
        self.store.path()
    }

    fn save_with_id_token(
        &self,
        value: StoredAuth,
        id_token: Option<String>,
    ) -> anyhow::Result<()> {
        let free = self.lock.try_lock().is_ok();
        self.locked.lock().unwrap().push(!free);
        self.store.save_with_id_token(value, id_token)
    }

    fn lock_for_refresh(&self) -> anyhow::Result<Option<std::fs::File>> {
        self.store.lock_for_refresh()
    }
}

#[tokio::test]
async fn a_refresh_saves_under_the_file_lock() {
    let home = TestHome::new(&expiring_in(0));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/oauth/token", listener.local_addr().unwrap());
    let tokens = json!({"access_token": "toy-new", "refresh_token": "toy-next"});
    let server = tokio::spawn(answer(listener, tokens, || {}));
    let locked = Arc::new(Mutex::default());
    let store = CodexTokenStore::new(WatchedSave {
        store: CodexCliAuthStore::bound(home.bind()),
        lock: home.lock(),
        locked: locked.clone(),
    });
    let manager = CodexAuthManager::new_with_token_endpoint(store, url);
    let (refreshed, ()) = against_mock(server, manager.get_auth()).await;
    assert!(refreshed.is_ok() && access(&home.saved()) == "toy-new");
    assert_eq!(*locked.lock().unwrap(), [true]);
}

#[tokio::test]
async fn an_exchange_for_another_account_is_neither_saved_nor_recorded() {
    let mut login = expiring_in(0);
    login["tokens"]["id_token"] = json!(jwt(&json!({
        "chatgpt_account_id": "toy-account",
        "organizations": [{"id": "toy-account"}],
    })));
    let home = TestHome::new(&login);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/oauth/token", listener.local_addr().unwrap());
    let id_token = jwt(&json!({"chatgpt_account_id": "toy-other"}));
    let tokens =
        json!({"access_token": "toy-new", "refresh_token": "toy-next", "id_token": id_token});
    let server = tokio::spawn(answer(listener, tokens, || {}));
    let manager = manager(&home, clock(|_| panic!("waited for a free lock")), &url);
    let (refreshed, ()) = against_mock(server, manager.get_auth()).await;
    let error = refreshed.unwrap_err();
    let spent = CredentialId::new(AuthSource::ChatGpt, b"toy-refresh");
    assert!(classify_auth_failure(&error) == AuthFailure::Rejected(spent));
    let log = std::fs::read_to_string(crate::paths::log_file()).unwrap();
    let command = "run `duolane codex accounts login work` to sign in again";
    assert!(error.to_string().contains(command) && log.contains("another account"));
    for id in ["toy-account", "toy-other"] {
        assert!(!error.to_string().contains(id) && !log.contains(id));
    }
    assert!(home.saved() == login);
    let identity = |refresh: &str| {
        let auth = StoredAuth {
            access: "toy".into(),
            refresh: refresh.into(),
            expires: 0,
            account_id: None,
        };
        LoginIdentity::of(&auth.into())
    };
    let change = identity("toy-refresh").change(&identity("toy-next"), &manager.refresh_state);
    assert!(change == LoginChange::UnknownAccount);
}

#[tokio::test]
async fn an_organization_id_is_never_saved() {
    let organization = json!({"organizations": [{"id": "toy-org"}]});
    let account = json!({"chatgpt_account_id": "toy-account"});
    let other = json!({"chatgpt_account_id": "toy-other"});
    let switched = json!({
        "chatgpt_account_id": "toy-other",
        "organizations": [{"id": "toy-account"}],
    });
    let none = json!({});
    let absent = Value::Null;
    let both = [&account, &account];
    let in_access = [&organization, &account];
    let listed = [&organization, &none];
    let listed_in_access = [&none, &organization];
    let neither = [&none, &none];
    for (row, (saved, held, loaded, refreshes)) in [
        (
            None,
            listed,
            "toy-org",
            [(neither, "none"), (both, "toy-account")],
        ),
        (
            None,
            listed,
            "toy-org",
            [([&absent, &none], "toy-org"), (in_access, "toy-account")],
        ),
        (
            None,
            listed_in_access,
            "toy-org",
            [(listed_in_access, "toy-org"), (neither, "none")],
        ),
        (
            None,
            in_access,
            "toy-account",
            [(neither, "toy-account"), (listed, "toy-account")],
        ),
        (
            Some("toy-org"),
            listed,
            "toy-org",
            [(neither, "none"), (in_access, "toy-account")],
        ),
        (
            Some("toy-org"),
            in_access,
            "toy-account",
            [(neither, "toy-account"), (neither, "toy-account")],
        ),
        (
            None,
            [&account, &other],
            "toy-account",
            [(listed, "toy-account"), (neither, "toy-account")],
        ),
        (
            Some("toy-account"),
            [&switched, &account],
            "toy-account",
            [(neither, "toy-account"), ([&other, &none], "refused")],
        ),
        (
            Some(""),
            both,
            "toy-account",
            [(neither, "toy-account"), (neither, "toy-account")],
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let home = TestHome::new(&json!({"last_refresh": "toy", "tokens": {
            "id_token": jwt(held[0]),
            "access_token": jwt(held[1]),
            "refresh_token": "toy-refresh",
            "account_id": saved,
        }}));
        let read = tokens_from_document(&home.saved()).unwrap();
        assert!(account_header(&read.auth) == loaded, "row {row}");
        for (step, (claims, expected)) in refreshes.into_iter().enumerate() {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("http://{}/oauth/token", listener.local_addr().unwrap());
            let tokens = json!({
                "id_token": claims[0].is_object().then(|| jwt(claims[0])),
                "access_token": jwt(claims[1]),
                "refresh_token": format!("toy-next-{step}"),
            });
            let server = tokio::spawn(answer(listener, tokens, || {}));
            let manager = manager(&home, clock(|_| panic!("waited for a free lock")), &url);
            let spent = home.saved();
            let (refreshed, ()) = against_mock(server, manager.force_refresh(access(&spent))).await;
            let sent = refreshed.map_or("refused".to_owned(), |auth| account_header(&auth));
            assert!(sent == expected, "row {row}, refresh {step}");
            let latest = home.saved();
            if expected == "refused" {
                assert!(latest == spent, "row {row}, refresh {step}");
                continue;
            }
            let read = tokens_from_document(&latest).unwrap();
            let sent = account_header(&read.auth);
            assert!(sent == expected, "row {row}, refresh {step}");
            let known = (expected == "toy-account").then_some(expected);
            let saved = latest["tokens"]["account_id"].as_str();
            assert!(saved == known, "row {row}, refresh {step}");
            assert!(
                fields(&latest) == fields(&spent),
                "row {row}, refresh {step}"
            );
            let spent = LoginIdentity::of(&tokens_from_document(&spent).unwrap());
            let change = spent.change(&LoginIdentity::of(&read), &manager.refresh_state);
            assert!(change == LoginChange::Same, "row {row}, refresh {step}");
        }
    }
}

fn fields(login: &Value) -> [Vec<&String>; 2] {
    [login, &login["tokens"]].map(|object| object.as_object().unwrap().keys().collect())
}

fn account_header(auth: &StoredAuth) -> String {
    let context = crate::provider::RequestContext {
        recovery_budget: Default::default(),
        req_id: "toy".into(),
        session_id: None,
        traffic: None,
        monitor: None,
        passthrough: None,
    };
    let headers = build_codex_headers(auth, &context, false).unwrap();
    let sent = headers.get("ChatGPT-Account-Id");
    sent.map_or("none", |id| id.to_str().unwrap()).to_owned()
}

#[test]
fn a_load_and_save_never_writes_an_organization_id() {
    let id_token = jwt(&json!({"organizations": [{"id": "toy-org"}]}));
    let login = json!({"tokens": {
        "id_token": id_token,
        "access_token": "toy",
        "refresh_token": "toy-refresh",
        "account_id": null,
    }});
    let home = TestHome::new(&login);
    let store = CodexCliAuthStore::bound(home.bind());
    let loaded = store.load().unwrap().unwrap();
    assert!(account_header(&loaded) == "toy-org");
    store.save(loaded).unwrap();
    assert!(home.saved()["tokens"] == login["tokens"]);
}

#[tokio::test]
async fn a_refresh_saves_only_a_new_id_token() {
    for (returned, saved) in [
        (json!("toy-new-id"), "toy-new-id"),
        (json!(""), "toy-old-id"),
    ] {
        let home = TestHome::new(&expiring_in(0));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/oauth/token", listener.local_addr().unwrap());
        let tokens =
            json!({"access_token": "toy-new", "refresh_token": "toy-next", "id_token": returned});
        let server = tokio::spawn(answer(listener, tokens, || {}));
        let manager = manager(&home, clock(|_| panic!("waited for a free lock")), &url);
        let (refreshed, ()) = against_mock(server, manager.get_tokens()).await;
        assert!(refreshed.is_ok_and(|login| login.id_token.as_deref() == Some(saved)));
        assert!(home.saved()["tokens"]["id_token"] == saved);
    }
}

#[tokio::test]
async fn a_busy_file_lock_ends_at_ten_seconds_and_keeps_an_unexpired_token() {
    let login = expiring_in(60);
    let home = TestHome::new(&login);
    let command = home.lock();
    command.lock().unwrap();
    let clock = clock(|_| {});
    let manager = manager(&home, clock.clone(), NOWHERE);
    let kept = watchdog(manager.get_auth()).await;
    assert!(kept.is_ok_and(|auth| auth.access == access(&login)));
    assert_eq!(clock.now(), Duration::from_secs(10));
    assert!(is_transient(manager.force_refresh(access(&login)).await));
    home.save(&expiring_in(0));
    assert!(is_transient(manager.get_auth().await));
}

#[tokio::test(start_paused = true)]
async fn a_busy_refresh_mutex_ends_after_fifteen_seconds() {
    let login = expiring_in(60);
    let home = TestHome::new(&login);
    let manager = manager(&home, clock(|_| {}), NOWHERE);
    let _exchange = home
        .bind()
        .refresh_state()
        .unwrap()
        .mutex
        .clone()
        .lock_owned()
        .await;
    let started = tokio::time::Instant::now();
    let limit = Duration::from_secs(60);
    let kept = tokio::time::timeout(limit, manager.get_auth()).await;
    assert!(kept.is_ok_and(|kept| kept.is_ok_and(|auth| auth.access == access(&login))));
    assert_eq!(started.elapsed().as_secs(), 15);
    let rejected = tokio::time::timeout(limit, manager.force_refresh(access(&login))).await;
    assert!(rejected.is_ok_and(is_transient));
}

#[tokio::test]
async fn a_marker_removed_during_the_wait_ends_the_wait() {
    let login = expiring_in(60);
    let home = TestHome::new(&login);
    let command = home.lock();
    command.lock().unwrap();
    let marker = home.path.join(".duolane-ready");
    let clock = clock(move |elapsed| {
        if elapsed == Duration::from_secs(1) {
            std::fs::remove_file(&marker).unwrap();
        }
    });
    let manager = manager(&home, clock.clone(), NOWHERE);
    assert!(is_selection(manager.force_refresh(access(&login)).await));
    assert_eq!(clock.now(), Duration::from_secs(1));
    let kept = manager.get_auth().await;
    assert!(kept.is_ok_and(|auth| auth.access == access(&login)));
}

#[tokio::test]
async fn a_gone_or_unsafe_file_ends_a_refresh_and_nothing_is_created() {
    let login = expiring_in(60);
    type Break = fn(&std::path::Path);
    let states: [(&str, Break); 6] = [
        ("no marker", |home| {
            std::fs::remove_file(home.join(".duolane-ready")).unwrap()
        }),
        ("unsafe marker", |home| {
            chmod(&home.join(".duolane-ready"), 0o644)
        }),
        ("no lock", |home| {
            std::fs::remove_file(home.join("auth.json.duolane.lock")).unwrap()
        }),
        ("unsafe lock", |home| {
            chmod(&home.join("auth.json.duolane.lock"), 0o644)
        }),
        ("no login", |home| {
            std::fs::remove_file(home.join("auth.json")).unwrap()
        }),
        ("no home", |home| std::fs::remove_dir_all(home).unwrap()),
    ];
    for (state, break_home) in states {
        let home = TestHome::new(&login);
        let manager = manager(&home, clock(|_| panic!("waited for a free lock")), NOWHERE);
        break_home(&home.path);
        let files = |dir: &std::path::Path| {
            let mut names: Vec<_> = std::fs::read_dir(dir)
                .map(|entries| entries.map(|entry| entry.unwrap().file_name()).collect())
                .unwrap_or_default();
            names.sort();
            names
        };
        let store = home.path.parent().unwrap();
        let before = (files(&home.path), files(store));
        assert!(
            is_selection(manager.force_refresh(access(&login)).await),
            "{state}"
        );
        assert!(before == (files(&home.path), files(store)), "{state}");
        let kept = manager.get_auth().await;
        assert!(
            kept.is_ok_and(|auth| auth.access == access(&login)),
            "{state}"
        );
    }
}
