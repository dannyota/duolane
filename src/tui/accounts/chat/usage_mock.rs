use super::test_support::*;
use crate::codex_accounts::test_support::{jwt, private_file};
use crate::config::codex_auth::AuthSource;
use crate::providers::codex::CodexProvider;
use crate::tui::accounts::quick::TestRoster;
use crate::tui::accounts::{Accounts, ChatContext};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant, SystemTime};

#[derive(Default)]
struct State {
    asked: Vec<(String, String)>,
    refreshes: usize,
    weeks: HashMap<String, f64>,
    refused: Vec<String>,
    held: bool,
    held_bearer: Option<String>,
    refresh_rejected: bool,
    claims: Option<Value>,
    flying: usize,
    most_flying: usize,
}

#[derive(Clone)]
pub(super) struct Mock {
    pub(super) endpoint: String,
    state: Arc<(Mutex<State>, Condvar)>,
}

fn request(socket: &mut std::net::TcpStream) -> String {
    let mut bytes = Vec::new();
    let mut chunk = [0; 4096];
    while !bytes.windows(4).any(|window| window == b"\r\n\r\n") {
        match socket.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(read) => bytes.extend_from_slice(&chunk[..read]),
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

fn header(request: &str, name: &str) -> String {
    request
        .lines()
        .filter_map(|line| line.split_once(':'))
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.trim().to_owned())
        .unwrap_or_default()
}

impl Mock {
    pub(super) fn serve() -> Self {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}/wham/usage", listener.local_addr().unwrap());
        let state: Arc<(Mutex<State>, Condvar)> = Default::default();
        let shared = state.clone();
        std::thread::spawn(move || {
            for socket in listener.incoming() {
                let mut socket = socket.unwrap();
                let shared = shared.clone();
                std::thread::spawn(move || {
                    let request = request(&mut socket);
                    let (status, body) = answer(&shared, &request);
                    let _ = write!(
                        socket,
                        "HTTP/1.1 {status} Toy\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                });
            }
        });
        Self { endpoint, state }
    }

    fn with<T>(&self, apply: impl FnOnce(&mut State) -> T) -> T {
        let result = apply(&mut self.state.0.lock().unwrap());
        self.state.1.notify_all();
        result
    }

    pub(super) fn week(&self, account: &str, used: f64) {
        self.with(|state| state.weeks.insert(account.into(), used));
    }

    pub(super) fn refuse(&self, bearer: &str) {
        self.with(|state| state.refused.push(format!("Bearer {bearer}")));
    }

    pub(super) fn hold_as(&self, bearer: Option<&str>) {
        self.with(|state| state.held_bearer = bearer.map(|bearer| format!("Bearer {bearer}")));
    }

    pub(super) fn allow(&self) {
        self.with(|state| state.refused.clear());
    }

    pub(super) fn reject_refresh(&self) {
        self.with(|state| state.refresh_rejected = true);
    }

    pub(super) fn claims(&self, claims: Value) {
        self.with(|state| state.claims = Some(claims));
    }

    pub(super) fn hold(&self, held: bool) {
        self.with(|state| state.held = held);
    }

    pub(super) fn asked(&self) -> Vec<String> {
        self.with(|state| state.asked.iter().map(|(id, _)| id.clone()).collect())
    }

    pub(super) fn count(&self, account: &str) -> usize {
        self.asked().iter().filter(|id| *id == account).count()
    }

    pub(super) fn sent_as(&self, bearer: &str) -> usize {
        let bearer = format!("Bearer {bearer}");
        self.with(|state| {
            state
                .asked
                .iter()
                .filter(|(_, sent)| *sent == bearer)
                .count()
        })
    }

    pub(super) fn refreshes(&self) -> usize {
        self.with(|state| state.refreshes)
    }

    pub(super) fn most_flying(&self) -> usize {
        self.with(|state| state.most_flying)
    }

    pub(super) fn production(&self, fixture: &Fixture) -> Accounts {
        let mut accounts = Accounts::new(true);
        accounts.configure_chat(Some(ChatContext {
            runtime: fixture.runtime.handle().clone(),
            provider: Arc::new(CodexProvider::live_resolving_test_provider(&self.endpoint)),
            sources: vec![AuthSource::ChatGpt],
            monitor: Default::default(),
            endpoint: Some(self.endpoint.clone()),
        }));
        accounts.test_roster = TestRoster::Custom(Box::new(|| {
            Ok((
                vec!["default".into(), "backup".into()],
                Default::default(),
                "default".into(),
                false,
            ))
        }));
        accounts.enter();
        accounts
    }
}

fn answer(shared: &(Mutex<State>, Condvar), request: &str) -> (u16, String) {
    let mut state = shared.0.lock().unwrap();
    if request.starts_with("POST") {
        state.refreshes += 1;
        if state.refresh_rejected {
            return (400, "{}".into());
        }
        let access = format!("toy-renewed-{}", state.refreshes);
        let mut body = json!({"access_token": access, "refresh_token": format!("toy-next-{}", state.refreshes)});
        if let Some(claims) = &state.claims {
            body["id_token"] = jwt(claims).into();
        }
        return (200, body.to_string());
    }
    let account = header(request, "chatgpt-account-id");
    let bearer = header(request, "authorization");
    state.asked.push((account.clone(), bearer.clone()));
    state.flying += 1;
    state.most_flying = state.most_flying.max(state.flying);
    while state.held || state.held_bearer.as_ref() == Some(&bearer) {
        state = shared.1.wait(state).unwrap();
    }
    state.flying -= 1;
    let refused = state.refused.iter().any(|refused| {
        bearer == *refused
            || (refused.ends_with('*') && bearer.starts_with(refused.trim_end_matches('*')))
    });
    if refused {
        return (401, "{}".into());
    }
    let used = state.weeks.get(&account).copied().unwrap_or(10.0);
    let body = json!({"rate_limit": {
        "primary_window": window(used, 18_000, 2_520),
        "secondary_window": window(used, 604_800, 183_600),
    }});
    (200, body.to_string())
}

pub(super) fn entry(account: &str, email: &str, access: String) -> Value {
    json!({"tokens": {
        "access_token": access,
        "refresh_token": "toy-refresh",
        "account_id": account,
        "id_token": jwt(&json!({"email": email})),
    }})
}

pub(super) fn save(fixture: &Fixture, name: &str, login: &Value) {
    private_file(
        &fixture
            .root
            .join("config/codex-accounts")
            .join(name)
            .join("auth.json"),
        login.to_string().as_bytes(),
    );
}

pub(super) fn overview(accounts: &mut Accounts) {
    accounts
        .live
        .as_mut()
        .unwrap()
        .start_overview(None, &Default::default(), SystemTime::now());
}

pub(super) fn poll(accounts: &mut Accounts) {
    accounts.expire_chat_check();
    accounts.poll_live();
}

pub(super) fn until(accounts: &mut Accounts, ready: impl Fn(&mut Accounts) -> bool) -> bool {
    let deadline = Instant::now() + crate::test_watchdog::TEST_WATCHDOG;
    loop {
        accounts.poll_live();
        if ready(accounts) {
            return true;
        }
        if Instant::now() > deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

pub(super) fn quiet(accounts: &mut Accounts) {
    accounts.poll_live();
    assert!(until(accounts, |accounts| accounts.live_active_workers() == 0));
}

pub(super) fn drain(accounts: &mut Accounts) {
    let deadline = Instant::now() + crate::test_watchdog::TEST_WATCHDOG;
    loop {
        accounts.chat.as_mut().unwrap().checked = Some(Instant::now());
        accounts.poll_live();
        if accounts.live_active_workers() == 0 {
            return;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
}

pub(super) fn later(accounts: &mut Accounts) {
    let live = accounts.live.as_mut().unwrap();
    live.expire_cooldowns();
    live.expire_chat_timers();
}

pub(super) fn pane_row(accounts: &mut Accounts, name: &str) -> String {
    row_of(&chat(&render(accounts, 120, 30)), name)
}

pub(super) fn shows(accounts: &mut Accounts, name: &str, text: &str) -> bool {
    pane_row(accounts, name).contains(text)
}
