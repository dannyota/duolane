use super::*;
use std::os::unix::fs::PermissionsExt;
use std::process::Command;
use std::sync::atomic::AtomicBool;

fn fake_claude_fixture() -> bool {
    let Some(dir) = std::env::var_os("TEST_FAKE_CLAUDE_DIR") else {
        return false;
    };
    std::env::var_os("PATH").as_ref() == Some(&dir)
        && std::path::Path::new(&dir).join("claude").is_file()
}

#[test]
#[ignore]
fn claude_accounts_live_refresh_probe() {
    if !fake_claude_fixture() {
        return;
    }
    unsafe {
        std::env::set_var("HOME", std::env::var_os("TEST_HOME").unwrap());
        std::env::set_var(
            "DUOLANE_CONFIG_DIR",
            std::env::var_os("TEST_CONFIG").unwrap(),
        );
    }
    let profile = std::env::var("PROFILE").unwrap();
    let cancel = AtomicBool::new(false);
    let result = check_profile(&profile, &cancel)
        .and_then(|account| refresh_profile_for(&profile, &account, &cancel));
    let mode = std::env::var("MODE").unwrap();
    if mode == "same" || mode == "noreset" {
        let usage = result.unwrap();
        if mode == "noreset" {
            let window = usage.five_hour.unwrap();
            assert_eq!(window.used_percent, 42);
            assert!(window.resets_at.is_none());
        }
    } else {
        let expected = if mode == "signedout" {
            LiveFailure::SignedOut
        } else {
            LiveFailure::NotAvailable
        };
        assert_eq!(result.err(), Some(expected));
    }
}

#[test]
fn claude_accounts_live_refresh_rejects_changed_account_and_signed_out() {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join(".claude")).unwrap();
    let config = root.path().join("config");
    let profile = super::super::store::checked_dir(&config.join("claude-accounts/backup"), true)
        .unwrap()
        .unwrap();
    super::super::store::private_replace(&profile, ".duolane-ready", b"ready\n").unwrap();
    let fake = root.path().join("claude");
    std::fs::write(
        &fake,
        r##"#!/bin/sh
if [ "$1" = auth ]; then
  if [ "$MODE" = noreset ] && [ -f "$MARKER" ]; then
    /usr/bin/touch "$MARKER.checked"
  fi
  if [ "$MODE" = signedout ]; then
    printf '%s' '{"loggedIn":false}'
    exit 1
  fi
  if [ "$MODE" = noorg ]; then
    printf '%s' '{"loggedIn":true,"email":"first@example.com"}'
    exit 0
  fi
  if [ "$MODE" = changed ] && [ -f "$MARKER" ]; then
    printf '%s' '{"loggedIn":true,"email":"second@example.com","orgId":"org"}'
  elif [ "$MODE" = changedorg ] && [ -f "$MARKER" ]; then
    printf '%s' '{"loggedIn":true,"email":"first@example.com","orgId":"other"}'
  else
    printf '%s' '{"loggedIn":true,"email":"first@example.com","orgId":"org"}'
  fi
else
  /usr/bin/touch "$MARKER"
  if [ "$MODE" = directory ]; then
    /bin/mv "$CLAUDE_CONFIG_DIR" "$CLAUDE_CONFIG_DIR.old" || exit 1
    /bin/mkdir -m 700 "$CLAUDE_CONFIG_DIR" || exit 1
  fi
  printf '%s' "$RESPONSE"
fi
"##,
    )
    .unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o700)).unwrap();
    let now = jiff::Timestamp::now()
        .checked_add(jiff::SignedDuration::from_hours(1))
        .unwrap();
    let civil = jiff::tz::Offset::UTC.to_datetime(now);
    let hour = civil.hour();
    let clock = format!(
        "{}:{:02}{}",
        if hour % 12 == 0 { 12 } else { hour % 12 },
        civil.minute(),
        if hour < 12 { "am" } else { "pm" }
    );
    let response = serde_json::json!({"is_error": false, "num_turns": 0, "result": format!("Current session: 42% used · resets {clock} (UTC)")}).to_string();
    let noreset_response = serde_json::json!({"is_error": false, "num_turns": 0, "result": "Current session: 42% used"}).to_string();
    for (mode, profile) in [
        ("signedout", "default"),
        ("noorg", "backup"),
        ("changed", "backup"),
        ("changedorg", "backup"),
        ("same", "backup"),
        ("noreset", "backup"),
        ("directory", "backup"),
    ] {
        let _ = std::fs::remove_file(root.path().join("marker"));
        assert!(
            Command::new(std::env::current_exe().unwrap())
                .env_clear()
                .env("TEST_HOME", root.path())
                .env("TEST_CONFIG", &config)
                .env("PROFILE", profile)
                .env("PATH", root.path())
                .env("TEST_FAKE_CLAUDE_DIR", root.path())
                .env("MODE", mode)
                .env("MARKER", root.path().join("marker"))
                .env(
                    "RESPONSE",
                    if mode == "noreset" {
                        &noreset_response
                    } else {
                        &response
                    }
                )
                .args([
                    "--exact",
                    "--ignored",
                    "claude_accounts::live_usage::refresh_tests::claude_accounts_live_refresh_probe"
                ])
                .status()
                .unwrap()
                .success()
        );
        assert_eq!(
            root.path().join("marker").exists(),
            matches!(
                mode,
                "changed" | "changedorg" | "same" | "noreset" | "directory"
            )
        );
        if mode == "noreset" {
            assert!(root.path().join("marker.checked").exists());
        }
        if mode == "directory" {
            assert!(config.join("claude-accounts/backup.old").is_dir());
            assert!(config.join("claude-accounts/backup").is_dir());
        }
    }
}

#[test]
fn eligibility_requires_matching_metadata() {
    let path = std::path::Path::new("/tmp/profile");
    let parse = |json: &str| super::super::roster::parse(json.as_bytes()).unwrap();
    let missing = parse(r#"{"loggedIn":true}"#);
    assert_eq!(eligibility(&missing, path), Ok(false));
    let matching = parse(
        r#"{"loggedIn":true,"authMethod":"claude.ai","apiProvider":"firstParty","configDirectory":"/tmp/profile"}"#,
    );
    assert_eq!(eligibility(&matching, path), Ok(true));
    let mismatch = parse(
        r#"{"loggedIn":true,"authMethod":"apiKey","apiProvider":"firstParty","configDirectory":"/tmp/profile"}"#,
    );
    assert_eq!(eligibility(&mismatch, path), Err(LiveFailure::NotAvailable));
}

struct FakeBackend {
    mode: String,
    calls: std::cell::Cell<usize>,
}

impl UsageBackend for FakeBackend {
    type Credential = ();
    fn lookup(
        &self,
        _: &std::path::Path,
        _: bool,
        _: &AtomicBool,
    ) -> Result<(), super::super::usage_credentials::LookupError> {
        self.calls.set(self.calls.get() + 1);
        match self.mode.as_str() {
            "missing" => Err(super::super::usage_credentials::LookupError::Fallback),
            "denied" => Err(super::super::usage_credentials::LookupError::Failure),
            _ => Ok(()),
        }
    }
    fn fetch(
        &self,
        _: &(),
        cancel: &AtomicBool,
    ) -> Result<super::super::usage_http::HttpUsage, LiveFailure> {
        if self.mode == "cancel" {
            cancel.store(true, std::sync::atomic::Ordering::Relaxed);
            return Err(LiveFailure::NotAvailable);
        }
        if self.mode == "error" {
            return Err(LiveFailure::NotAvailable);
        }
        if self.mode == "directory" {
            let path = std::path::PathBuf::from(std::env::var_os("TEST_CONFIG").unwrap())
                .join("claude-accounts/backup");
            std::fs::rename(&path, path.with_extension("old")).unwrap();
            std::fs::create_dir(&path).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        if self.mode == "401" {
            return Ok(super::super::usage_http::HttpUsage::Unauthorized);
        }
        if self.mode == "fallback" {
            return Ok(super::super::usage_http::HttpUsage::Fallback);
        }
        if self.mode == "no_limits" || self.mode == "no_limits_changed" {
            return Ok(super::super::usage_http::HttpUsage::Usage(
                LiveClaudeUsage {
                    observed: Timestamp::now(),
                    five_hour: None,
                    seven_day: None,
                },
            ));
        }
        if self.mode == "expired" {
            let past = Timestamp::now()
                .checked_sub(jiff::SignedDuration::from_secs(1))
                .unwrap();
            return Ok(super::super::usage_http::HttpUsage::Usage(
                LiveClaudeUsage {
                    observed: Timestamp::now(),
                    five_hour: Some(LiveWindow {
                        used_percent: 42,
                        resets_at: Some(past),
                    }),
                    seven_day: None,
                },
            ));
        }
        Ok(super::super::usage_http::HttpUsage::Usage(
            LiveClaudeUsage {
                observed: Timestamp::now(),
                five_hour: Some(LiveWindow {
                    used_percent: 42,
                    resets_at: None,
                }),
                seven_day: None,
            },
        ))
    }
    fn unchanged(&self, _: &(), _: &AtomicBool) -> bool {
        self.mode != "changed"
    }
}

#[test]
#[ignore]
fn injected_refresh_probe() {
    if !fake_claude_fixture() {
        return;
    }
    unsafe {
        std::env::set_var("HOME", std::env::var_os("TEST_HOME").unwrap());
        std::env::set_var(
            "DUOLANE_CONFIG_DIR",
            std::env::var_os("TEST_CONFIG").unwrap(),
        );
    }
    let mode = std::env::var("MODE").unwrap();
    let backend = FakeBackend {
        mode: mode.clone(),
        calls: std::cell::Cell::new(0),
    };
    let starts = std::cell::Cell::new(0);
    let expected = LiveAccount {
        email: "first@example.com".into(),
        organization: "org".into(),
    };
    let result = refresh_profile_with_backend(
        "backup",
        &expected,
        &AtomicBool::new(false),
        &|| starts.set(starts.get() + 1),
        &backend,
    );
    assert_eq!(starts.get(), 1);
    assert_eq!(backend.calls.get(), 1);
    assert_eq!(
        result.is_ok(),
        matches!(mode.as_str(), "success" | "missing" | "401" | "fallback")
    );
}

#[test]
fn injected_direct_refresh_and_fallback() {
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("config");
    let profile = super::super::store::checked_dir(&config.join("claude-accounts/backup"), true)
        .unwrap()
        .unwrap();
    super::super::store::private_replace(&profile, ".duolane-ready", b"ready\n").unwrap();
    let fake = root.path().join("claude");
    std::fs::write(&fake, r##"#!/bin/sh
if [ "$1" = auth ]; then
  printf '{"loggedIn":true,"email":"first@example.com","orgId":"org","authMethod":"claude.ai","apiProvider":"firstParty","configDirectory":"%s"}' "$CLAUDE_CONFIG_DIR"
else
  printf x >> "$MARKER"
  printf '%s' '{"is_error":false,"num_turns":0,"result":"Current session: 42% used"}'
fi
"##).unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o700)).unwrap();
    let marker = root.path().join("marker");
    for mode in [
        "success",
        "missing",
        "401",
        "fallback",
        "denied",
        "error",
        "cancel",
        "changed",
        "directory",
    ] {
        let _ = std::fs::remove_file(&marker);
        assert!(
            Command::new(std::env::current_exe().unwrap())
                .env_clear()
                .env("TEST_HOME", root.path())
                .env("TEST_CONFIG", &config)
                .env("PATH", root.path())
                .env("TEST_FAKE_CLAUDE_DIR", root.path())
                .env("MODE", mode)
                .env("MARKER", &marker)
                .args([
                    "--exact",
                    "--ignored",
                    "claude_accounts::live_usage::refresh_tests::injected_refresh_probe"
                ])
                .status()
                .unwrap()
                .success()
        );
        assert_eq!(
            std::fs::read(&marker).unwrap_or_default().len(),
            usize::from(matches!(mode, "missing" | "401" | "fallback"))
        );
    }
}

#[test]
#[ignore]
fn no_limits_refresh_probe() {
    if !fake_claude_fixture() {
        return;
    }
    unsafe {
        std::env::set_var("HOME", std::env::var_os("TEST_HOME").unwrap());
        std::env::set_var(
            "DUOLANE_CONFIG_DIR",
            std::env::var_os("TEST_CONFIG").unwrap(),
        );
    }
    let mode = std::env::var("MODE").unwrap();
    let backend = FakeBackend {
        mode: mode.clone(),
        calls: std::cell::Cell::new(0),
    };
    let expected = LiveAccount {
        email: "first@example.com".into(),
        organization: "org".into(),
    };
    let result = refresh_profile_with_backend(
        "backup",
        &expected,
        &AtomicBool::new(false),
        &|| {},
        &backend,
    );
    assert_eq!(backend.calls.get(), 1);
    if mode == "no_limits" {
        let (usage, identity) = result.unwrap();
        assert!(usage.no_limits());
        assert!(usage.five_hour.is_none());
        assert!(usage.seven_day.is_none());
        assert!(identity.is_some());
    } else {
        assert_eq!(result.err(), Some(LiveFailure::NotAvailable));
    }
}

#[test]
fn no_limits_refresh_binds_account_and_rejects_expired_reset() {
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("config");
    let profile = super::super::store::checked_dir(&config.join("claude-accounts/backup"), true)
        .unwrap()
        .unwrap();
    super::super::store::private_replace(&profile, ".duolane-ready", b"ready\n").unwrap();
    let fake = root.path().join("claude");
    std::fs::write(
        &fake,
        r##"#!/bin/sh
if [ "$1" = auth ]; then
  printf x >> "$AUTH_MARKER"
  if [ "$MODE" = no_limits_changed ] && [ "$(/usr/bin/wc -c < "$AUTH_MARKER" | /usr/bin/tr -d ' ')" -ge 2 ]; then
    printf '{"loggedIn":true,"email":"second@example.com","orgId":"org","authMethod":"claude.ai","apiProvider":"firstParty","configDirectory":"%s"}' "$CLAUDE_CONFIG_DIR"
  else
    printf '{"loggedIn":true,"email":"first@example.com","orgId":"org","authMethod":"claude.ai","apiProvider":"firstParty","configDirectory":"%s"}' "$CLAUDE_CONFIG_DIR"
  fi
else
  printf x >> "$MARKER"
  exit 1
fi
"##,
    )
    .unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o700)).unwrap();
    let marker = root.path().join("marker");
    let auth_marker = root.path().join("auth");
    for mode in ["no_limits", "no_limits_changed", "expired"] {
        let _ = std::fs::remove_file(&marker);
        let _ = std::fs::remove_file(&auth_marker);
        assert!(
            Command::new(std::env::current_exe().unwrap())
                .env_clear()
                .env("TEST_HOME", root.path())
                .env("TEST_CONFIG", &config)
                .env("PATH", root.path())
                .env("TEST_FAKE_CLAUDE_DIR", root.path())
                .env("MODE", mode)
                .env("MARKER", &marker)
                .env("AUTH_MARKER", &auth_marker)
                .args([
                    "--exact",
                    "--ignored",
                    "claude_accounts::live_usage::refresh_tests::no_limits_refresh_probe"
                ])
                .status()
                .unwrap()
                .success()
        );
        assert_eq!(std::fs::read(&auth_marker).unwrap_or_default().len(), 2);
        assert!(!marker.exists());
    }
}

struct HttpBackend {
    url: String,
    calls: std::cell::Cell<usize>,
}

impl UsageBackend for HttpBackend {
    type Credential = ();
    fn lookup(
        &self,
        _: &std::path::Path,
        _: bool,
        _: &AtomicBool,
    ) -> Result<(), super::super::usage_credentials::LookupError> {
        self.calls.set(self.calls.get() + 1);
        Ok(())
    }
    fn fetch(
        &self,
        _: &(),
        cancel: &AtomicBool,
    ) -> Result<super::super::usage_http::HttpUsage, LiveFailure> {
        super::super::usage_http::fetch_at(
            "toy-token",
            cancel,
            &self.url,
            std::time::Duration::from_secs(5),
        )
    }
    fn unchanged(&self, _: &(), _: &AtomicBool) -> bool {
        true
    }
}

#[test]
#[ignore]
fn http_status_refresh_probe() {
    if !fake_claude_fixture() {
        return;
    }
    unsafe {
        std::env::set_var("HOME", std::env::var_os("TEST_HOME").unwrap());
        std::env::set_var(
            "DUOLANE_CONFIG_DIR",
            std::env::var_os("TEST_CONFIG").unwrap(),
        );
    }
    let backend = HttpBackend {
        url: std::env::var("TEST_URL").unwrap(),
        calls: std::cell::Cell::new(0),
    };
    let expected = LiveAccount {
        email: "first@example.com".into(),
        organization: "org".into(),
    };
    let result = refresh_profile_with_backend(
        "backup",
        &expected,
        &AtomicBool::new(false),
        &|| {},
        &backend,
    );
    assert_eq!(backend.calls.get(), 1);
    let want = match std::env::var("MODE").unwrap().as_str() {
        "403" => LiveFailure::AccessDisabled,
        "404" => LiveFailure::NotAvailable,
        other => panic!("unexpected mode {other}"),
    };
    assert_eq!(result.err(), Some(want));
}

#[test]
fn http_403_returns_access_disabled_without_fallback_and_404_stays_not_available() {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("config");
    let profile = super::super::store::checked_dir(&config.join("claude-accounts/backup"), true)
        .unwrap()
        .unwrap();
    super::super::store::private_replace(&profile, ".duolane-ready", b"ready\n").unwrap();
    let fake = root.path().join("claude");
    std::fs::write(&fake, r##"#!/bin/sh
if [ "$1" = auth ]; then
  printf '{"loggedIn":true,"email":"first@example.com","orgId":"org","authMethod":"claude.ai","apiProvider":"firstParty","configDirectory":"%s"}' "$CLAUDE_CONFIG_DIR"
else
  printf x >> "$MARKER"
  printf '%s' '{"is_error":false,"num_turns":0,"result":"Current session: 42% used"}'
fi
"##).unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o700)).unwrap();
    let marker = root.path().join("marker");
    for (mode, status, reason) in [("403", 403, "Forbidden"), ("404", 404, "Not Found")] {
        let _ = std::fs::remove_file(&marker);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let url = format!("http://{addr}/api/oauth/usage");
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                .unwrap();
            let mut request = Vec::new();
            let mut buf = [0; 1024];
            while !request.ends_with(b"\r\n\r\n") {
                let n = stream.read(&mut buf).unwrap();
                if n == 0 {
                    return;
                }
                request.extend_from_slice(&buf[..n]);
            }
            let body = r#"{"error":"denied"}"#;
            write!(
                stream,
                "HTTP/1.1 {status} {reason}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
        });
        let ok = Command::new(std::env::current_exe().unwrap())
            .env_clear()
            .env("TEST_HOME", root.path())
            .env("TEST_CONFIG", &config)
            .env("PATH", root.path())
            .env("TEST_FAKE_CLAUDE_DIR", root.path())
            .env("TEST_URL", &url)
            .env("MODE", mode)
            .env("MARKER", &marker)
            .args([
                "--exact",
                "--ignored",
                "claude_accounts::live_usage::refresh_tests::http_status_refresh_probe",
            ])
            .status()
            .unwrap()
            .success();
        if !ok {
            let _ = std::net::TcpStream::connect(addr);
        }
        server.join().unwrap();
        assert!(ok, "probe failed for status {status}");
        assert!(!marker.exists());
    }
}
