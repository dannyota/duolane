use super::*;
use crate::account_store::store;
use crate::claude_accounts::live_usage::{LiveAccount, LiveClaudeUsage, LiveFailure, LiveWindow};
use crate::providers::codex::live_usage::LiveChatGptFailure;
use crate::tui::MonitorApp;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

const WATCHDOG: Duration = crate::test_watchdog::TEST_WATCHDOG;

fn wait_until(mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + WATCHDOG;
    while Instant::now() < deadline {
        if ready() {
            return;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    panic!("condition not reached within timeout");
}

fn create_profile(config: &Path, name: &str) {
    let selector = store::checked_dir(&config.join("claude-accounts"), true)
        .unwrap()
        .unwrap();
    drop(selector);
    let profile = store::checked_dir(&config.join("claude-accounts").join(name), true)
        .unwrap()
        .unwrap();
    store::private_replace(&profile, ".duolane-ready", b"ready\n").unwrap();
}

fn write_status(root: &Path, name: &str, json: &str) {
    std::fs::write(root.join(format!("status-{name}.json")), json).unwrap();
}

fn write_selected(config: &Path, name: &str) {
    let selector = store::checked_dir(&config.join("claude-accounts"), true)
        .unwrap()
        .unwrap();
    store::private_replace(&selector, ".selected", format!("{name}\n").as_bytes()).unwrap();
}

fn read_calls(root: &Path) -> Vec<String> {
    match std::fs::read_to_string(root.join("calls.log")) {
        Ok(text) => text
            .lines()
            .filter(|line| !line.is_empty())
            .map(str::to_owned)
            .collect(),
        Err(_) => Vec::new(),
    }
}

fn clear_calls(root: &Path) {
    let _ = std::fs::remove_file(root.join("calls.log"));
}

fn make_app(live: live_usage::LiveUsage) -> MonitorApp {
    let mut accounts = Accounts::new(true);
    accounts.details.use_real_runner();
    accounts.live = Some(live);
    MonitorApp {
        accounts,
        request_filter: Default::default(),
        drawer_open: true,
        active_resize: Default::default(),
        usage_open: false,
        listen_url: String::new(),
        setup_text: String::new(),
        show_setup: false,
        show_help: false,
        detail: None,
        focus: crate::tui::FocusPane::Sessions,
        selected: 0,
        recent_selected: 0,
        tick: 0,
        phase: crate::tui::MonitorPhase::Running,
        shutdown: None,
        shutdown_complete: None,
    }
}

fn inert_live() -> live_usage::LiveUsage {
    live_usage::LiveUsage::new(
        |_, _| Err(LiveFailure::NotAvailable),
        |_, _, _| Err(LiveFailure::NotAvailable),
        |_| Err(LiveChatGptFailure::NotConfigured.into()),
    )
}

fn press_key(app: &mut MonitorApp, key: char) {
    let state = crate::monitor::mock_state().into();
    app.handle_key(
        KeyEvent::new(KeyCode::Char(key), KeyModifiers::NONE),
        &state,
    );
}

fn settle(app: &mut MonitorApp, now: SystemTime) {
    for _ in 0..25 {
        app.accounts.refresh_if_due_at(now);
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn profile_email(accounts: &Accounts, name: &str) -> Option<String> {
    let roster = accounts
        .details
        .roster(&accounts.names, &accounts.identities);
    let states = roster.states(&Default::default(), 0);
    let index = accounts.names.iter().position(|entry| entry == name)?;
    states.get(index).and_then(|state| state.email.clone())
}

fn probe_single(root: &Path, config: &Path) {
    create_profile(config, "backup");
    create_profile(config, "work");
    write_status(
        root,
        "default",
        r#"{"loggedIn":true,"email":"a@example.test","orgId":"org"}"#,
    );
    write_status(
        root,
        "backup",
        r#"{"loggedIn":true,"email":"b@example.test","orgId":"org"}"#,
    );
    write_status(
        root,
        "work",
        r#"{"loggedIn":true,"email":"c@example.test","orgId":"org"}"#,
    );
    let mut app = make_app(inert_live());
    app.accounts.enter();
    app.accounts.details.request(true);
    wait_until(|| {
        app.accounts.details.poll();
        !app.accounts.details.checking()
    });
    assert_eq!(
        profile_email(&app.accounts, "default").as_deref(),
        Some("a@example.test")
    );
    assert_eq!(
        profile_email(&app.accounts, "backup").as_deref(),
        Some("b@example.test")
    );
    assert_eq!(
        profile_email(&app.accounts, "work").as_deref(),
        Some("c@example.test")
    );

    write_status(
        root,
        "backup",
        r#"{"loggedIn":true,"email":"b2@example.test","orgId":"org"}"#,
    );
    write_status(
        root,
        "work",
        r#"{"loggedIn":true,"email":"c2@example.test","orgId":"org"}"#,
    );
    clear_calls(root);
    assert!(app.accounts.details.request_profile("backup", true));
    wait_until(|| {
        app.accounts.details.poll();
        !app.accounts.details.checking()
    });
    assert_eq!(read_calls(root), vec!["backup"]);
    assert_eq!(
        profile_email(&app.accounts, "default").as_deref(),
        Some("a@example.test")
    );
    assert_eq!(
        profile_email(&app.accounts, "backup").as_deref(),
        Some("b2@example.test")
    );
    assert_eq!(
        profile_email(&app.accounts, "work").as_deref(),
        Some("c@example.test")
    );

    write_status(root, "backup", "{}");
    clear_calls(root);
    assert!(app.accounts.details.request_profile("backup", true));
    wait_until(|| {
        app.accounts.details.poll();
        !app.accounts.details.checking()
    });
    assert_eq!(read_calls(root), vec!["backup"]);
    assert_eq!(
        profile_email(&app.accounts, "backup").as_deref(),
        Some("b2@example.test")
    );
    assert_eq!(
        profile_email(&app.accounts, "default").as_deref(),
        Some("a@example.test")
    );
    assert_eq!(
        profile_email(&app.accounts, "work").as_deref(),
        Some("c@example.test")
    );
}

fn probe_start_and_r(root: &Path, config: &Path) {
    let t0 = SystemTime::now();
    create_profile(config, "backup");
    write_selected(config, "default");
    write_status(
        root,
        "default",
        r#"{"loggedIn":true,"email":"default@example.test","orgId":"org"}"#,
    );
    write_status(
        root,
        "backup",
        r#"{"loggedIn":true,"email":"backup@example.test","orgId":"org"}"#,
    );
    let mut app = make_app(inert_live());
    app.accounts.enter();
    settle(&mut app, t0);
    assert!(read_calls(root).is_empty());

    app.after_frame_at(t0);
    wait_until(|| {
        app.accounts.refresh_if_due_at(t0);
        !app.accounts.details.checking()
            && profile_email(&app.accounts, "default").as_deref() == Some("default@example.test")
    });
    settle(&mut app, t0);
    assert_eq!(read_calls(root), vec!["default"]);
    assert_eq!(profile_email(&app.accounts, "backup"), None);

    create_profile(config, "work");
    write_selected(config, "work");
    write_status(
        root,
        "work",
        r#"{"loggedIn":true,"email":"work@example.test","orgId":"org"}"#,
    );
    clear_calls(root);
    press_key(&mut app, 'r');
    wait_until(|| {
        app.accounts.refresh_if_due_at(t0);
        !app.accounts.details.checking()
            && profile_email(&app.accounts, "work").as_deref() == Some("work@example.test")
    });
    assert!(app.accounts.names.iter().any(|name| name == "work"));
    assert_eq!(app.accounts.selected, "work");
    assert_eq!(read_calls(root), vec!["work"]);
    assert_eq!(
        profile_email(&app.accounts, "default").as_deref(),
        Some("default@example.test")
    );
    assert_eq!(profile_email(&app.accounts, "backup"), None);
}

fn probe_unknown_used(root: &Path, config: &Path) {
    let t0 = SystemTime::now();
    write_status(
        root,
        "default",
        r#"{"loggedIn":true,"email":"default@example.test","orgId":"org"}"#,
    );
    let mut app = make_app(inert_live());
    app.accounts.enter();
    app.after_frame_at(t0);
    wait_until(|| {
        app.accounts.refresh_if_due_at(t0);
        !app.accounts.details.checking()
            && profile_email(&app.accounts, "default").as_deref() == Some("default@example.test")
    });
    assert_eq!(read_calls(root), vec!["default"]);

    create_profile(config, "fresh");
    write_status(
        root,
        "fresh",
        r#"{"loggedIn":true,"email":"fresh@example.test","orgId":"org"}"#,
    );
    clear_calls(root);
    crate::claude_accounts::limits::record(
        Some("fresh"),
        http::StatusCode::OK,
        &http::HeaderMap::new(),
    );
    wait_until(|| {
        app.accounts.refresh_if_due_at(t0 + Duration::from_secs(1));
        !app.accounts.details.checking()
            && profile_email(&app.accounts, "fresh").as_deref() == Some("fresh@example.test")
    });
    assert!(app.accounts.names.iter().any(|name| name == "fresh"));
    assert_eq!(read_calls(root), vec!["fresh"]);

    create_profile(config, "second");
    write_status(
        root,
        "second",
        r#"{"loggedIn":true,"email":"second@example.test","orgId":"org"}"#,
    );
    clear_calls(root);
    crate::claude_accounts::limits::record(
        Some("second"),
        http::StatusCode::OK,
        &http::HeaderMap::new(),
    );
    settle(&mut app, t0 + Duration::from_secs(5));
    assert!(read_calls(root).is_empty());
    assert!(!app.accounts.names.iter().any(|name| name == "second"));

    app.accounts.expire_overview_details_cooldown();
    wait_until(|| {
        app.accounts.refresh_if_due_at(t0 + Duration::from_secs(35));
        !app.accounts.details.checking()
            && profile_email(&app.accounts, "second").as_deref() == Some("second@example.test")
    });
    assert!(app.accounts.names.iter().any(|name| name == "second"));
    assert_eq!(read_calls(root), vec!["second"]);
}

fn probe_mismatch(root: &Path) {
    let t0 = SystemTime::now();
    write_status(
        root,
        "default",
        r#"{"loggedIn":true,"email":"old@example.test","orgId":"org"}"#,
    );
    let live_email = Arc::new(Mutex::new("old@example.test".to_owned()));
    let check_email = live_email.clone();
    let live = live_usage::LiveUsage::new(
        move |_, _| {
            Ok(LiveAccount {
                email: check_email.lock().unwrap().clone(),
                organization: "org".into(),
            })
        },
        move |_, _, _| {
            let seconds = t0.duration_since(SystemTime::UNIX_EPOCH).unwrap().as_secs() as i64;
            Ok(LiveClaudeUsage {
                observed: jiff::Timestamp::from_second(seconds).unwrap(),
                five_hour: Some(LiveWindow {
                    used_percent: 25,
                    resets_at: Some(jiff::Timestamp::from_second(seconds + 3600).unwrap()),
                }),
                seven_day: None,
            })
        },
        |_| Err(LiveChatGptFailure::NotConfigured.into()),
    );
    let mut app = make_app(live);
    app.accounts.enter();
    app.after_frame_at(t0);
    wait_until(|| {
        app.accounts.refresh_if_due_at(t0);
        !app.accounts.details.checking() && app.accounts.usage_limits(t0).contains_key("default")
    });
    assert_eq!(read_calls(root), vec!["default"]);

    clear_calls(root);
    app.accounts.expire_overview_details_cooldown();
    settle(&mut app, t0 + Duration::from_secs(35));
    assert!(read_calls(root).is_empty());
    assert!(
        app.accounts
            .usage_limits(t0 + Duration::from_secs(35))
            .contains_key("default")
    );

    *live_email.lock().unwrap() = "new@example.test".to_owned();
    app.accounts.live.as_mut().unwrap().expire_cooldowns();
    let t40 = t0 + Duration::from_secs(40);
    app.accounts.live.as_mut().unwrap().refresh_overview(
        Some("default"),
        &app.accounts.identities,
        t40,
    );
    wait_until(|| {
        app.accounts.refresh_if_due_at(t40);
        !app.accounts.details.checking() && read_calls(root) == vec!["default"]
    });
    assert!(!app.accounts.usage_limits(t40).contains_key("default"));
    settle(&mut app, t0 + Duration::from_secs(45));
    assert_eq!(read_calls(root), vec!["default"]);

    write_status(
        root,
        "default",
        r#"{"loggedIn":true,"email":"new@example.test","orgId":"org"}"#,
    );
    clear_calls(root);
    app.accounts.live.as_mut().unwrap().expire_cooldowns();
    app.accounts.expire_overview_details_cooldown();
    let t75 = t0 + Duration::from_secs(75);
    app.accounts.live.as_mut().unwrap().refresh_overview(
        Some("default"),
        &app.accounts.identities,
        t75,
    );
    wait_until(|| {
        app.accounts.refresh_if_due_at(t75);
        !app.accounts.details.checking()
            && profile_email(&app.accounts, "default").as_deref() == Some("new@example.test")
            && app.accounts.usage_limits(t75).contains_key("default")
    });
    assert_eq!(read_calls(root), vec!["default"]);

    write_status(root, "default", r#"{"loggedIn":false}"#);
    clear_calls(root);
    press_key(&mut app, 'r');
    wait_until(|| {
        app.accounts.refresh_if_due_at(t75);
        !app.accounts.details.checking() && profile_email(&app.accounts, "default").is_none()
    });
    assert_eq!(read_calls(root), vec!["default"]);
    clear_calls(root);
    settle(&mut app, t75 + Duration::from_secs(5));
    assert!(read_calls(root).is_empty());
    app.accounts.expire_overview_details_cooldown();
    wait_until(|| {
        app.accounts
            .refresh_if_due_at(t75 + Duration::from_secs(35));
        !app.accounts.details.checking() && read_calls(root) == vec!["default"]
    });
}

fn probe_queue_full(root: &Path, config: &Path) {
    let t0 = SystemTime::now();
    create_profile(config, "backup");
    create_profile(config, "work");
    write_status(
        root,
        "default",
        r#"{"loggedIn":true,"email":"default@example.test","orgId":"org"}"#,
    );
    write_status(
        root,
        "backup",
        r#"{"loggedIn":true,"email":"backup@example.test","orgId":"org"}"#,
    );
    write_status(
        root,
        "work",
        r#"{"loggedIn":true,"email":"work@example.test","orgId":"org"}"#,
    );
    let block = root.join("block-default");
    let started = root.join("started-default");
    std::fs::write(&block, b"wait").unwrap();

    let mut app = make_app(inert_live());
    app.accounts.enter();
    app.after_frame_at(t0);
    wait_until(|| started.exists());
    assert!(app.accounts.details.checking());
    assert_eq!(read_calls(root), vec!["default"]);

    press_key(&mut app, 'u');
    assert!(app.usage_open);
    std::thread::sleep(Duration::from_millis(40));
    assert_eq!(read_calls(root), vec!["default"]);

    std::fs::remove_file(&block).unwrap();
    wait_until(|| {
        app.accounts.refresh_if_due_at(t0);
        !app.accounts.details.checking()
            && profile_email(&app.accounts, "backup").as_deref() == Some("backup@example.test")
            && profile_email(&app.accounts, "work").as_deref() == Some("work@example.test")
    });
    let calls = read_calls(root);
    assert_eq!(calls.first().map(String::as_str), Some("default"));
    assert_eq!(calls.len(), 4);
    assert!(calls[1..].iter().any(|name| name == "default"));
    assert!(calls[1..].iter().any(|name| name == "backup"));
    assert!(calls[1..].iter().any(|name| name == "work"));

    clear_calls(root);
    let state = crate::monitor::mock_state().into();
    app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &state);
    press_key(&mut app, 'u');
    settle(&mut app, t0 + Duration::from_secs(1));
    assert!(read_calls(root).is_empty());
}

#[test]
#[ignore]
fn overview_details_probe() {
    let Some(case) = std::env::var_os("TEST_OVERVIEW_DETAILS_CASE") else {
        return;
    };
    let root = PathBuf::from(std::env::var_os("TEST_OVERVIEW_DETAILS_ROOT").unwrap());
    let config = root.join("config");
    unsafe {
        std::env::set_var("HOME", &root);
        std::env::set_var("DUOLANE_CONFIG_DIR", &config);
    }
    match case.to_str().unwrap() {
        "single" => probe_single(&root, &config),
        "start_and_r" => probe_start_and_r(&root, &config),
        "unknown_used" => probe_unknown_used(&root, &config),
        "mismatch" => probe_mismatch(&root),
        "queue_full" => probe_queue_full(&root, &config),
        other => panic!("unknown probe case {other}"),
    }
}

fn run_probe(case: &str) {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join(".claude")).unwrap();
    let config = root.path().join("config");
    std::fs::create_dir(&config).unwrap();
    std::fs::set_permissions(&config, std::fs::Permissions::from_mode(0o700)).unwrap();
    let bin = root.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let fake = bin.join("claude");
    let root_str = root.path().display();
    let script = format!(
        "#!/bin/sh\nif [ \"$1\" = auth ] && [ \"$2\" = status ]; then\n  if [ -z \"$CLAUDE_CONFIG_DIR\" ]; then\n    profile=default\n  else\n    profile=$(/usr/bin/basename \"$CLAUDE_CONFIG_DIR\")\n  fi\n  printf '%s\\n' \"$profile\" >> '{root_str}/calls.log'\n  if [ -e \"{root_str}/block-$profile\" ]; then\n    : > \"{root_str}/started-$profile\"\n    while [ -e \"{root_str}/block-$profile\" ]; do /bin/sleep 0.01; done\n  fi\n  body=$(/bin/cat \"{root_str}/status-$profile.json\" 2>/dev/null || printf '{{}}')\n  printf '%s' \"$body\"\n  case \"$body\" in\n    *'\"loggedIn\":false'*) exit 1 ;;\n    *) exit 0 ;;\n  esac\nfi\nexit 1\n"
    );
    std::fs::write(&fake, script).unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o700)).unwrap();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .env_clear()
        .env("HOME", root.path())
        .env("PATH", &bin)
        .env("TEST_FAKE_CLAUDE_DIR", &bin)
        .env("TEST_OVERVIEW_DETAILS_CASE", case)
        .env("TEST_OVERVIEW_DETAILS_ROOT", root.path())
        .args([
            "--exact",
            "--ignored",
            "tui::accounts::overview_details_tests::overview_details_probe",
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "probe {case} failed ({:?})\nstdout:\n{}\nstderr:\n{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
}

#[test]
fn single_profile_check_updates_only_that_profile_details() {
    run_probe("single");
}

#[test]
fn monitor_start_checks_named_profile_once_and_overview_r_reloads_and_checks() {
    run_probe("start_and_r");
}

#[test]
fn unknown_profile_in_use_times_reloads_roster_and_checks_with_floor() {
    run_probe("unknown_used");
}

#[test]
fn mismatched_details_account_triggers_check_and_matching_does_not() {
    run_probe("mismatch");
}

#[test]
fn opening_usage_during_single_profile_check_queues_full_check() {
    run_probe("queue_full");
}
