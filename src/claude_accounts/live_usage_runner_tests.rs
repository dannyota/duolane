use super::*;
use std::os::unix::fs::PermissionsExt;
use std::process::Command;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

fn fake_claude_fixture() -> bool {
    let Some(dir) = std::env::var_os("TEST_FAKE_CLAUDE_DIR") else {
        return false;
    };
    std::env::var_os("PATH").as_ref() == Some(&dir)
        && std::path::Path::new(&dir).join("claude").is_file()
}

#[test]
#[ignore]
fn claude_accounts_live_runner_probe() {
    if !fake_claude_fixture() {
        return;
    }
    let mode = std::env::var("MODE").unwrap();
    let cancel = AtomicBool::new(false);
    if mode == "timeout" || mode == "cancel" {
        let observed = std::cell::Cell::new(None);
        let start = Instant::now();
        let result = run_usage_with_clock(
            None,
            &cancel,
            &|| {},
            || {
                if mode == "timeout" && observed.get().is_some() {
                    start + Duration::from_secs(60)
                } else {
                    start
                }
            },
            |eof, id| {
                if eof {
                    let pid = rustix::process::Pid::from_raw(id as i32).unwrap();
                    assert!(matches!(
                        rustix::process::waitid(
                            rustix::process::WaitId::Pid(pid),
                            rustix::process::WaitIdOptions::EXITED
                                | rustix::process::WaitIdOptions::NOHANG
                                | rustix::process::WaitIdOptions::NOWAIT
                        ),
                        Ok(None)
                    ));
                    observed.set(Some(pid));
                    if mode == "cancel" {
                        cancel.store(true, std::sync::atomic::Ordering::Relaxed);
                    }
                }
            },
        );
        assert_eq!(
            result.err(),
            Some(if mode == "timeout" {
                LiveFailure::TimedOut
            } else {
                LiveFailure::NotAvailable
            })
        );
        let pid = observed.get().unwrap();
        assert!(matches!(
            rustix::process::waitid(
                rustix::process::WaitId::Pid(pid),
                rustix::process::WaitIdOptions::EXITED | rustix::process::WaitIdOptions::NOHANG
            ),
            Err(rustix::io::Errno::CHILD)
        ));
    } else {
        let late = (mode == "ok").then(|| crate::process_group::probe::LateMembers::join(1));
        let result = run_usage(None, &cancel);
        if let Some(late) = late {
            late.assert_killed();
        }
        match mode.as_str() {
            "ok" | "limit" | "grandchild" => assert!(result.is_ok()),
            "project" => {
                assert!(result.is_ok());
                let projects = std::path::Path::new(&std::env::var_os("HOME").unwrap())
                    .join(".claude/projects");
                assert!(projects.is_dir());
                assert!(projects.read_dir().unwrap().next().is_none());
            }
            _ => assert_eq!(result.err(), Some(LiveFailure::NotAvailable)),
        }
    }
}

#[test]
fn claude_accounts_live_runner_handles_child_results() {
    let root = tempfile::tempdir().unwrap();
    let fake = root.path().join("claude");
    std::fs::write(
        &fake,
        r##"#!/bin/sh
[ -z "${CLAUDE_CONFIG_DIR+x}" ] || exit 1
[ "$TZ" = UTC ] || exit 1
[ "$LC_ALL" = en_US.UTF-8 ] || exit 1
[ -z "${ANTHROPIC_API_KEY+x}" ] || exit 1
[ -z "${DUOLANE_OPENAI_API_KEY+x}" ] || exit 1
[ -z "${CLAUDE_CODE_PROJECT_DIR_NAME+x}" ] || exit 1
[ "$#" = 8 ] && [ "$1" = -p ] && [ "$2" = /usage ] && [ "$3" = --output-format ] && [ "$4" = json ] && [ "$5" = --no-session-persistence ] && [ "$6" = --strict-mcp-config ] && [ "$7" = --settings ] && [ "$8" = '{"disableAllHooks":true}' ] || exit 1
[ -z "$(/bin/ls -A .)" ] || exit 1
case "$MODE" in
  project) /bin/mkdir -p "$HOME/.claude/projects/$(pwd -P | /usr/bin/sed 's/[^A-Za-z0-9]/-/g')/memory"; printf '%s' "$RESPONSE" ;;
  exit) printf '%s' "$RESPONSE"; exit 1 ;;
  timeout|cancel) exec 1>&-; exec /bin/sleep 30 ;;
  grandchild) ( /bin/sleep 2; /usr/bin/touch "$ALIVE_FILE" ) >/dev/null 2>&1 & echo $! > "$PID_FILE"; printf '%s' "$RESPONSE" ;;
  *) printf '%s' "$RESPONSE" ;;
esac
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
    let line = format!("Current session: 42% used · resets {clock} (UTC)");
    for mode in [
        "ok",
        "project",
        "limit",
        "exit",
        "error",
        "turn",
        "large",
        "grandchild",
        "timeout",
        "cancel",
    ] {
        let mut response = serde_json::json!({"is_error": mode == "error", "num_turns": if mode == "turn" { 1 } else { 0 }, "result": line}).to_string();
        if mode == "limit" || mode == "large" {
            let size = if mode == "limit" { 65_536 } else { 65_537 };
            response.push_str(&" ".repeat(size - response.len()));
        }
        let pid_file = root.path().join("pid");
        let _ = std::fs::remove_file(&pid_file);
        let alive_file = root.path().join("alive");
        let _ = std::fs::remove_file(&alive_file);
        assert!(
            Command::new(std::env::current_exe().unwrap())
                .env_clear()
                .env("TEST_ENV_SCRUBBED", "1")
                .env("HOME", root.path())
                .env("PATH", root.path())
                .env("TEST_FAKE_CLAUDE_DIR", root.path())
                .env("CLAUDE_CONFIG_DIR", root.path().join("other"))
                .env("ANTHROPIC_API_KEY", "toy")
                .env("DUOLANE_OPENAI_API_KEY", "toy")
                .env("CLAUDE_CODE_PROJECT_DIR_NAME", "toy")
                .env("MODE", mode)
                .env("PID_FILE", &pid_file)
                .env("ALIVE_FILE", &alive_file)
                .env("RESPONSE", response)
                .args([
                    "--exact",
                    "--ignored",
                    "claude_accounts::live_usage::runner_tests::claude_accounts_live_runner_probe"
                ])
                .status()
                .unwrap()
                .success()
        );
        if mode == "grandchild" {
            assert!(pid_file.is_file());
            let wait = 3;
            std::thread::sleep(Duration::from_secs(wait));
            assert!(!alive_file.exists());
        }
    }
}
