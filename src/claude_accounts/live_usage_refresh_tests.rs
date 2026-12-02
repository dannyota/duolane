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
