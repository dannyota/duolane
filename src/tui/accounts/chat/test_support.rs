use crate::codex_accounts::test_support::{chmod, jwt, login, private_file};
use crate::config::codex_auth::AuthSource;
use crate::monitor::snapshot::MonitorSnapshot;
use crate::providers::codex::CodexProvider;
use crate::tui::accounts::{Accounts, ChatContext};
use ratatui::buffer::Buffer;
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub(super) struct Usage {
    pub(super) endpoint: String,
    pub(super) calls: Arc<AtomicUsize>,
}

pub(super) fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

pub(super) fn window(used: f64, seconds: u64, resets_in: u64) -> Value {
    json!({"used_percent": used, "limit_window_seconds": seconds, "reset_at": now_secs() + resets_in + 45})
}

impl Usage {
    pub(super) fn serve(primary: Value, secondary: Value) -> Self {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}/wham/usage", listener.local_addr().unwrap());
        let calls = Arc::new(AtomicUsize::new(0));
        let reply =
            json!({"rate_limit": {"primary_window": primary, "secondary_window": secondary}});
        let count = calls.clone();
        std::thread::spawn(move || {
            for socket in listener.incoming() {
                let mut socket = socket.unwrap();
                let mut request = [0; 8192];
                let _ = socket.read(&mut request);
                let body = if request.starts_with(b"POST") {
                    let access = jwt(&json!({"exp": 1}));
                    json!({"access_token": access, "refresh_token": "toy-refresh"}).to_string()
                } else {
                    count.fetch_add(1, Ordering::SeqCst);
                    reply.to_string()
                };
                let _ = write!(
                    socket,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        Self { endpoint, calls }
    }
}

pub(super) struct Fixture {
    _temp: tempfile::TempDir,
    pub(super) root: PathBuf,
    pub(super) runtime: tokio::runtime::Runtime,
}

impl Fixture {
    pub(super) fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        for dir in ["config", "home", "home/.codex", "config/codex-accounts"] {
            std::fs::create_dir(root.join(dir)).unwrap();
            chmod(&root.join(dir), 0o700);
        }
        unsafe {
            std::env::remove_var("CODEX_HOME");
            std::env::remove_var("DUOLANE_CODEX_AUTH_FILE");
            std::env::remove_var("CLAUDE_CONFIG_DIR");
            std::env::set_var("HOME", root.join("home"));
            std::env::set_var("DUOLANE_CONFIG_DIR", root.join("config"));
        }
        Self {
            _temp: temp,
            root,
            runtime: tokio::runtime::Runtime::new().unwrap(),
        }
    }

    pub(super) fn default(&self, login: &Value) {
        private_file(
            &self.root.join("home/.codex/auth.json"),
            login.to_string().as_bytes(),
        );
    }

    pub(super) fn home(&self, name: &str, login: &Value) -> PathBuf {
        let home = self.root.join("config/codex-accounts").join(name);
        if !home.exists() {
            std::fs::create_dir(&home).unwrap();
            chmod(&home, 0o700);
            private_file(&home.join(".duolane-ready"), b"ready\n");
            private_file(&home.join("auth.json.duolane.lock"), b"");
        }
        private_file(&home.join("auth.json"), login.to_string().as_bytes());
        home
    }

    pub(super) fn select(&self, name: &str) {
        private_file(
            &self.root.join("config/codex-accounts/.selected"),
            format!("{name}\n").as_bytes(),
        );
    }

    pub(super) fn override_home(&self, login: &Value) {
        let dir = self.root.join("override");
        std::fs::create_dir_all(&dir).unwrap();
        private_file(&dir.join("auth.json"), login.to_string().as_bytes());
        unsafe { std::env::set_var("CODEX_HOME", &dir) };
    }

    pub(super) fn standard(&self) {
        self.default(&login(
            "default",
            Some("acct-default"),
            Some("dev@example.com"),
        ));
        self.home(
            "work",
            &login("work", Some("acct-work"), Some("ops@example.com")),
        );
        self.home(
            "backup",
            &login("backup", Some("acct-backup"), Some("lab@example.com")),
        );
        self.home("team", &lapsed("acct-team", "dev@team.example", true));
        self.select("work");
    }

    pub(super) fn provider(&self, usage: &Usage) -> Arc<CodexProvider> {
        Arc::new(CodexProvider::live_resolving_test_provider(&usage.endpoint))
    }

    pub(super) fn accounts(&self, provider: Arc<CodexProvider>, usage: &Usage) -> Accounts {
        self.configured(provider, Some(usage.endpoint.clone()))
    }

    pub(super) fn accounts_without_endpoint(&self, provider: Arc<CodexProvider>) -> Accounts {
        self.configured(provider, None)
    }

    fn configured(&self, provider: Arc<CodexProvider>, endpoint: Option<String>) -> Accounts {
        self.with_sources(provider, endpoint, AuthSource::ChatGpt)
    }

    pub(super) fn with_sources(
        &self,
        provider: Arc<CodexProvider>,
        endpoint: Option<String>,
        source: AuthSource,
    ) -> Accounts {
        let mut accounts = Accounts::new(true);
        accounts.configure_chat(Some(ChatContext {
            runtime: self.runtime.handle().clone(),
            provider,
            sources: vec![source],
            monitor: Default::default(),
            endpoint,
        }));
        accounts.set_test_roster(&["default", "backup"], "default");
        accounts.use_memory_roster();
        accounts
    }
}

pub(super) fn lapsed(account: &str, email: &str, refresh: bool) -> Value {
    json!({"tokens": {
        "access_token": jwt(&json!({"exp": 1})),
        "refresh_token": if refresh { "toy-refresh" } else { "" },
        "account_id": account,
        "id_token": jwt(&json!({"email": email})),
    }})
}

pub(super) fn open(accounts: &mut Accounts) {
    accounts.enter();
    accounts.open_live();
}

pub(super) fn render(accounts: &mut Accounts, width: u16, height: u16) -> Buffer {
    let snapshot: MonitorSnapshot = crate::monitor::mock_state().into();
    crate::tui::tests::draw(width, height, |frame| {
        accounts.render_at(
            frame,
            frame.area(),
            &snapshot,
            SystemTime::now(),
            jiff::tz::TimeZone::UTC,
        )
    })
}

pub(super) fn line(buffer: &Buffer, y: u16) -> String {
    (0..buffer.area.width)
        .map(|x| buffer[(x, y)].symbol())
        .collect::<String>()
        .trim_end()
        .to_owned()
}

pub(super) fn lines(buffer: &Buffer) -> Vec<String> {
    (0..buffer.area.height).map(|y| line(buffer, y)).collect()
}

pub(super) fn table(buffer: &Buffer, title: &str) -> Vec<String> {
    let lines = lines(buffer);
    let Some(top) = lines.iter().position(|line| line.contains(title)) else {
        return Vec::new();
    };
    let end = lines[top..]
        .iter()
        .position(|line| line.starts_with('╰'))
        .map_or(lines.len(), |offset| top + offset + 1);
    lines[top..end].to_vec()
}

pub(super) fn chat(buffer: &Buffer) -> Vec<String> {
    table(buffer, "ChatGPT accounts")
}

pub(super) fn row_of(lines: &[String], name: &str) -> String {
    lines
        .iter()
        .find(|line| {
            line.trim_start_matches(['│', ' ', '●', '○', '★'])
                .starts_with(&format!("{name} "))
        })
        .cloned()
        .unwrap_or_default()
}

pub(super) fn settle(accounts: &mut Accounts, ready: impl Fn(&Buffer) -> bool) -> bool {
    let deadline = Instant::now() + crate::test_watchdog::TEST_WATCHDOG;
    loop {
        accounts.poll_live();
        if ready(&render(accounts, 120, 30)) {
            return true;
        }
        if Instant::now() > deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}
