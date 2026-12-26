use super::*;
use crate::claude_accounts::live_usage::{LiveAccount, LiveClaudeUsage, LiveFailure, LiveWindow};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};

fn wait_until(mut ready: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + crate::test_watchdog::TEST_WATCHDOG;
    while Instant::now() < deadline {
        if ready() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    ready()
}

fn fixture(now: SystemTime, percent: u8, has_reset: bool) -> (Accounts, Arc<AtomicBool>) {
    let gate = Arc::new(AtomicBool::new(false));
    let held = gate.clone();
    let observed = jiff::Timestamp::from_second(
        now.duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64,
    )
    .unwrap();
    let mut accounts = Accounts::new(true);
    accounts.test_roster = quick::TestRoster::InMemory;
    accounts.identity_checked = Some(std::time::Instant::now() + Duration::from_secs(3600));
    accounts.names = vec!["fresh".into(), "waiting".into(), "failed".into()];
    accounts.selected = "failed".into();
    accounts.identities = accounts
        .names
        .iter()
        .map(|name| (name.clone(), "test".into()))
        .collect();
    accounts.live = Some(live_usage::LiveUsage::new(
        move |name, cancel| {
            if name == "waiting" {
                while !held.load(Ordering::SeqCst) && !cancel.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(1));
                }
            }
            if name == "failed" {
                return Err(LiveFailure::SignedOut);
            }
            Ok(LiveAccount {
                email: name.into(),
                organization: "org".into(),
            })
        },
        move |_, _, _| {
            Ok(LiveClaudeUsage {
                observed,
                five_hour: Some(LiveWindow {
                    used_percent: percent,
                    resets_at: has_reset.then_some(observed + jiff::SignedDuration::from_hours(2)),
                }),
                seven_day: None,
            })
        },
        |_| Err(crate::providers::codex::live_usage::LiveChatGptFailure::NotConfigured.into()),
    ));
    accounts
        .live
        .as_mut()
        .unwrap()
        .open(&accounts.names, &accounts.identities, now);
    assert!(
        wait_until(|| {
            accounts.live.as_mut().unwrap().tick(now);
            matches!(
                accounts.live.as_ref().unwrap().fresh("fresh", now),
                live_usage::Row::Fresh(..)
            ) && matches!(
                accounts.live.as_ref().unwrap().fresh("failed", now),
                live_usage::Row::Failed(_)
            )
        }),
        "scheduler did not finish"
    );
    set_details(
        &mut accounts,
        vec![(
            "fresh",
            r#"{"loggedIn":true,"email":"fresh","orgId":"org"}"#,
        )],
    );
    (accounts, gate)
}

fn render(accounts: &mut Accounts, now: SystemTime) -> String {
    let snapshot = crate::monitor::mock_state().into();
    crate::tui::tests::buffer_text(&crate::tui::tests::draw(160, 16, |frame| {
        accounts.render_at(frame, frame.area(), &snapshot, now, jiff::tz::TimeZone::UTC)
    }))
}

#[path = "live_view_access_disabled_tests.rs"]
mod access_disabled_tests;

#[path = "live_view_no_limits_tests.rs"]
mod no_limits_tests;

#[path = "live_view_no_reset_tests.rs"]
mod no_reset_tests;

#[test]
fn rows_and_confirmation_use_only_fresh_live_values() {
    let now = SystemTime::now();
    let (mut accounts, gate) = fixture(now, 20, true);
    accounts.limits.insert(
        "failed".into(),
        crate::claude_accounts::limits::Limits {
            five_hour: Some(crate::claude_accounts::limits::Window {
                used: 0.99,
                resets_at: None,
            }),
            seven_day: None,
            observed_at: now
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_secs(),
        },
    );
    let text = render(&mut accounts, now);
    assert!(
        text.contains("20%")
            && text.contains("refreshing")
            && text.contains("unknown · signed out")
    );
    assert!(!text.contains("99%"));
    assert!(text.contains("1 of 3 with fresh usage"));
    accounts.open_picker();
    assert_eq!(accounts.picker_focus_name(), Some("fresh"));
    assert!(accounts.picker_text(100).contains("20%"));
    accounts.picker = None;
    let stale = render(&mut accounts, now + Duration::from_secs(901));
    let line = stale
        .lines()
        .find(|line| line.contains("fresh") && line.contains("stale"))
        .unwrap();
    assert!(!line.contains("20%") && line.contains("unknown"));
    assert!(stale.contains("0 of 3 with fresh usage"));
    accounts.close();
    gate.store(true, Ordering::SeqCst);
}

#[test]
fn open_reload_and_close_drive_the_scheduler() {
    use std::sync::atomic::AtomicUsize;
    let calls = Arc::new(AtomicUsize::new(0));
    let backup_cancelled = Arc::new(AtomicBool::new(false));
    let default_cancelled = Arc::new(AtomicBool::new(false));
    let counter = calls.clone();
    let stopped_backup = backup_cancelled.clone();
    let stopped_default = default_cancelled.clone();
    let mut accounts = Accounts::new(true);
    accounts.test_roster = quick::TestRoster::InMemory;
    accounts.names = vec!["default".into(), "backup".into()];
    accounts.selected = "default".into();
    accounts.identities = [
        ("default".into(), "id-default".into()),
        ("backup".into(), "id-backup".into()),
    ]
    .into();
    accounts.live = Some(live_usage::LiveUsage::new(
        move |name, cancel| {
            let n = counter.fetch_add(1, Ordering::SeqCst);
            if n < 2 {
                return Err(LiveFailure::NotAvailable);
            }
            while !cancel.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(1));
            }
            if name == "backup" {
                stopped_backup.store(true, Ordering::SeqCst);
            } else {
                stopped_default.store(true, Ordering::SeqCst);
            }
            Err(LiveFailure::NotAvailable)
        },
        |_, _, _| Err(LiveFailure::NotAvailable),
        |_| Err(crate::providers::codex::live_usage::LiveChatGptFailure::NotConfigured.into()),
    ));
    accounts.open();
    assert_eq!(accounts.names, ["default", "backup"]);
    assert!(wait_until(|| {
        accounts.refresh_if_due();
        matches!(
            accounts
                .live
                .as_ref()
                .unwrap()
                .fresh("default", SystemTime::now()),
            live_usage::Row::Failed(_)
        ) && matches!(
            accounts
                .live
                .as_ref()
                .unwrap()
                .fresh("backup", SystemTime::now()),
            live_usage::Row::Failed(_)
        )
    }));
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    accounts.reload();
    accounts.live.as_mut().unwrap().expire_cooldowns();
    accounts.live.as_mut().unwrap().refresh(
        &accounts.names,
        &accounts.identities,
        SystemTime::now() + Duration::from_secs(31),
    );
    assert!(wait_until(|| calls.load(Ordering::SeqCst) == 4));
    assert_eq!(calls.load(Ordering::SeqCst), 4);
    accounts.close();
    assert!(wait_until(|| backup_cancelled.load(Ordering::SeqCst)));
    assert!(backup_cancelled.load(Ordering::SeqCst));
    assert!(!default_cancelled.load(Ordering::SeqCst));
    accounts.shutdown();
    assert!(default_cancelled.load(Ordering::SeqCst));
}

#[test]
fn stale_usage_is_absent_from_the_profile_switcher() {
    let (mut accounts, gate) = fixture(SystemTime::now() - Duration::from_secs(901), 20, true);
    accounts.open_picker();
    assert!(accounts.picker_open());
    assert!(!accounts.picker_text(100).contains('%'));
    accounts.close();
    gate.store(true, Ordering::SeqCst);
}

#[test]
fn limited_and_suggestion_disappear_after_values_become_stale() {
    let now = SystemTime::now();
    let (mut accounts, gate) = fixture(now, 100, true);
    let fresh = render(&mut accounts, now);
    let line = fresh
        .lines()
        .find(|line| line.contains("fresh") && line.contains("limited"))
        .unwrap();
    assert!(line.contains("100%"));
    let stale = render(&mut accounts, now + Duration::from_secs(901));
    let line = stale
        .lines()
        .find(|line| line.contains("fresh") && line.contains("stale"))
        .unwrap();
    assert!(!line.contains('★') && !line.contains("limited") && !line.contains('%'));
    accounts.close();
    gate.store(true, Ordering::SeqCst);
}

#[test]
fn changed_account_hides_unmatched_live_usage() {
    let now = SystemTime::now();
    let (mut accounts, gate) = fixture(now, 20, true);
    gate.store(true, Ordering::SeqCst);
    assert!(wait_until(|| {
        accounts.live.as_mut().unwrap().tick(now);
        matches!(
            accounts.live.as_ref().unwrap().fresh("waiting", now),
            live_usage::Row::Fresh(..)
        )
    }));
    set_details(
        &mut accounts,
        vec![
            (
                "fresh",
                r#"{"loggedIn":true,"email":"other","orgId":"org"}"#,
            ),
            (
                "waiting",
                r#"{"loggedIn":true,"email":"waiting","orgId":"org"}"#,
            ),
        ],
    );
    let text = render(&mut accounts, now);
    let line = text
        .lines()
        .find(|line| line.contains("fresh") && line.contains("other"))
        .unwrap();
    assert!(!line.contains("20%"));
    assert!(text.contains("5H 20% used"));
    assert!(text.contains("1 of 3 with fresh usage"));
    accounts.close();
    gate.store(true, Ordering::SeqCst);
}

fn set_details(accounts: &mut Accounts, statuses: Vec<(&'static str, &'static str)>) {
    for (name, _) in &statuses {
        accounts.identities.insert((*name).into(), "test".into());
    }
    accounts.details.request_with(true, move |_| {
        Some(crate::claude_accounts::profile_state::Roster::from_status(
            &statuses,
        ))
    });
    assert!(
        wait_until(|| {
            accounts.refresh_if_due();
            !accounts.details.checking()
        }),
        "details did not finish"
    );
}

#[test]
fn recreated_profile_does_not_show_old_usage() {
    let now = SystemTime::now();
    let (mut accounts, gate) = fixture(now, 20, true);
    set_details(
        &mut accounts,
        vec![(
            "fresh",
            r#"{"loggedIn":true,"email":"fresh","orgId":"org"}"#,
        )],
    );
    assert!(render(&mut accounts, now).contains("5H 20%"));
    accounts.names.retain(|name| name != "fresh");
    accounts.identities.remove("fresh");
    accounts.names.insert(0, "fresh".into());
    set_details(
        &mut accounts,
        vec![("fresh", r#"{"loggedIn":true,"email":"new","orgId":"org"}"#)],
    );
    let text = render(&mut accounts, now);
    let line = text
        .lines()
        .find(|line| line.contains("fresh") && line.contains("new"))
        .unwrap();
    assert!(!line.contains("20%"));
    accounts.close();
    gate.store(true, Ordering::SeqCst);
}

#[test]
fn changed_account_cannot_restore_old_usage_without_refresh() {
    let now = SystemTime::now();
    let (mut accounts, gate) = fixture(now, 20, true);
    let a = r#"{"loggedIn":true,"email":"fresh","orgId":"org"}"#;
    let b = r#"{"loggedIn":true,"email":"new","orgId":"org"}"#;
    set_details(&mut accounts, vec![("fresh", a)]);
    assert!(render(&mut accounts, now).contains("5H 20%"));
    set_details(&mut accounts, vec![("fresh", b)]);
    assert!(!render(&mut accounts, now).contains("5H 20%"));
    set_details(&mut accounts, vec![("fresh", a)]);
    assert!(!render(&mut accounts, now).contains("5H 20%"));
    accounts.close();
    gate.store(true, Ordering::SeqCst);
}

#[test]
fn failed_details_check_keeps_verified_usage_and_rejects_mismatch() {
    let now = SystemTime::now();
    let (mut accounts, gate) = fixture(now, 20, true);
    set_details(
        &mut accounts,
        vec![(
            "fresh",
            r#"{"loggedIn":true,"email":"fresh","orgId":"org"}"#,
        )],
    );
    accounts.details.request_with(true, |_| None);
    assert!(wait_until(|| {
        accounts.details.poll();
        !accounts.details.checking()
    }));
    assert!(render(&mut accounts, now).contains("5H 20%"));
    set_details(
        &mut accounts,
        vec![("fresh", r#"{"loggedIn":true,"email":"new","orgId":"org"}"#)],
    );
    assert!(!render(&mut accounts, now).contains("5H 20%"));
    set_details(&mut accounts, vec![("fresh", "invalid")]);
    assert!(!render(&mut accounts, now).contains("5H 20%"));
    accounts.close();
    gate.store(true, Ordering::SeqCst);
}

#[test]
fn confirmation_excludes_mismatched_fresh_usage() {
    let now = SystemTime::now();
    let (mut accounts, gate) = fixture(now, 20, true);
    accounts.pending = Some(("fresh".into(), "failed".into(), None));
    assert!(accounts.pending_detail().unwrap().contains("20%"));
    set_details(
        &mut accounts,
        vec![("fresh", r#"{"loggedIn":true,"email":"new","orgId":"org"}"#)],
    );
    assert!(
        !accounts
            .pending_detail()
            .unwrap_or_default()
            .contains("20%")
    );
    accounts.close();
    gate.store(true, Ordering::SeqCst);
}

#[test]
fn verified_duplicate_accounts_count_once_and_skip_suggestion() {
    use crate::claude_accounts::limits::{Limits, Window};
    use crate::claude_accounts::profile_state::Roster;
    let roster = Roster::from_status(&[
        ("first", r#"{"loggedIn":true,"email":"a","orgId":"org"}"#),
        ("copy", r#"{"loggedIn":true,"email":"a","orgId":"org"}"#),
        ("other", r#"{"loggedIn":true,"email":"b","orgId":"org"}"#),
    ]);
    let account = |email: &str| LiveAccount {
        email: email.into(),
        organization: "org".into(),
    };
    let usage = |used| Limits {
        five_hour: Some(Window {
            used,
            resets_at: None,
        }),
        seven_day: None,
        observed_at: 100,
    };
    let values = [
        ("first".into(), (account("a"), usage(0.4))),
        ("copy".into(), (account("a"), usage(0.1))),
        ("other".into(), (account("b"), usage(0.3))),
    ]
    .into();
    let states = roster.verified_states(&values, 100);
    assert_eq!(states[1].same_as.as_deref(), Some("first"));
    assert!(!states[1].suggested);
    assert!(states[2].suggested);
    assert!(roster.verified_total(&values, 100).contains("5H 35% used"));
    assert!(roster.verified_total(&values, 100).contains("2 of 2"));
}

#[test]
fn recreated_identity_stays_hidden_before_and_after_failed_details() {
    let now = SystemTime::now();
    let (mut accounts, gate) = fixture(now, 20, true);
    assert!(accounts.usage_limits(now).contains_key("fresh"));
    accounts.names.retain(|name| name != "fresh");
    accounts.identities.remove("fresh");
    accounts.names.insert(0, "fresh".into());
    accounts
        .identities
        .insert("fresh".into(), "replacement".into());
    assert!(!accounts.usage_limits(now).contains_key("fresh"));
    accounts.details.request_with(true, |_| None);
    assert!(wait_until(|| {
        accounts.refresh_if_due();
        !accounts.details.checking()
    }));
    assert!(!accounts.usage_limits(now).contains_key("fresh"));
    accounts.close();
    gate.store(true, Ordering::SeqCst);
}

#[test]
fn usage_requires_confirmed_details_for_matching_identity() {
    let now = SystemTime::now();
    let (mut accounts, gate) = fixture(now, 20, true);
    accounts.details = Default::default();
    assert!(!accounts.usage_limits(now).contains_key("fresh"));
    set_details(
        &mut accounts,
        vec![(
            "fresh",
            r#"{"loggedIn":true,"email":"fresh","orgId":"org"}"#,
        )],
    );
    assert!(accounts.usage_limits(now).contains_key("fresh"));
    accounts.identities.insert("fresh".into(), "other".into());
    assert!(!accounts.usage_limits(now).contains_key("fresh"));
    accounts.close();
    gate.store(true, Ordering::SeqCst);
}

#[test]
#[ignore]
fn replaced_directory_usage_probe() {
    let Some(home) = std::env::var_os("TEST_HOME") else {
        return;
    };
    let home = std::path::PathBuf::from(home);
    unsafe {
        std::env::set_var("HOME", &home);
        std::env::set_var("DUOLANE_CONFIG_DIR", home.join("config"));
    }
    let name = std::env::var("TEST_PROFILE").unwrap();
    let path = if name == "default" {
        home.join(".claude")
    } else {
        home.join("config/claude-accounts/backup")
    };
    let now = SystemTime::now();
    let mut accounts = Accounts::new(true);
    accounts.enter();
    let observed = jiff::Timestamp::now();
    accounts.live = Some(live_usage::LiveUsage::new(
        |_, _| {
            Ok(LiveAccount {
                email: "same@example.test".into(),
                organization: "org".into(),
            })
        },
        move |_, _, _| {
            Ok(LiveClaudeUsage {
                observed,
                five_hour: Some(LiveWindow {
                    used_percent: 42,
                    resets_at: Some(
                        observed
                            .checked_add(jiff::SignedDuration::from_hours(1))
                            .unwrap(),
                    ),
                }),
                seven_day: None,
            })
        },
        |_| Err(crate::providers::codex::live_usage::LiveChatGptFailure::NotConfigured.into()),
    ));
    accounts
        .live
        .as_mut()
        .unwrap()
        .open(&accounts.names, &accounts.identities, now);
    assert!(wait_until(|| {
        accounts.live.as_mut().unwrap().tick(now);
        matches!(
            accounts.live.as_ref().unwrap().fresh(&name, now),
            live_usage::Row::Fresh(..)
        )
    }));
    std::fs::rename(&path, path.with_extension("old")).unwrap();
    std::fs::create_dir(&path).unwrap();
    if name != "default" {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::write(path.join(".duolane-ready"), b"ready\n").unwrap();
        std::fs::set_permissions(
            path.join(".duolane-ready"),
            std::fs::Permissions::from_mode(0o600),
        )
        .unwrap();
    }
    std::thread::sleep(Duration::from_millis(1100));
    accounts.poll_live();
    assert!(matches!(
        accounts.live.as_ref().unwrap().fresh(&name, now),
        live_usage::Row::Unknown
    ));
    accounts.enter();
    accounts.live.as_mut().unwrap().refresh(
        &accounts.names,
        &accounts.identities,
        now + Duration::from_secs(2),
    );
    for _ in 0..100 {
        accounts
            .live
            .as_mut()
            .unwrap()
            .tick(now + Duration::from_secs(2));
        assert!(!matches!(
            accounts.live.as_ref().unwrap().fresh(&name, now),
            live_usage::Row::Fresh(..)
        ));
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn replaced_profile_directory_discards_live_value(name: &str) {
    use std::os::unix::fs::PermissionsExt;
    {
        let home = tempfile::tempdir().unwrap();
        std::fs::create_dir(home.path().join(".claude")).unwrap();
        let config = home.path().join("config");
        let profile = config.join("claude-accounts/backup");
        std::fs::create_dir_all(&profile).unwrap();
        for dir in [&config, &config.join("claude-accounts"), &profile] {
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        std::fs::write(profile.join(".duolane-ready"), b"ready\n").unwrap();
        std::fs::set_permissions(
            profile.join(".duolane-ready"),
            std::fs::Permissions::from_mode(0o600),
        )
        .unwrap();
        let bin = home.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .env_clear()
            .env("TEST_ENV_SCRUBBED", "1")
            .env("HOME", home.path())
            .env("PATH", &bin)
            .env("TEST_HOME", home.path())
            .env("DUOLANE_CONFIG_DIR", &config)
            .env("TEST_PROFILE", name)
            .args([
                "--exact",
                "--ignored",
                "tui::accounts::live_view_tests::replaced_directory_usage_probe",
            ])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "probe failed ({:?})\nstdout:\n{}\nstderr:\n{}",
            output.status,
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr),
        );
    }
}

#[test]
fn replaced_default_directory_discards_live_value() {
    replaced_profile_directory_discards_live_value("default");
}

#[test]
fn replaced_named_directory_discards_live_value() {
    replaced_profile_directory_discards_live_value("backup");
}

#[test]
fn older_signed_out_details_do_not_cancel_relogin_usage() {
    let now = SystemTime::now();
    let mut accounts = Accounts::new(true);
    accounts.test_roster = quick::TestRoster::InMemory;
    accounts.identity_checked = Some(std::time::Instant::now() + Duration::from_secs(3600));
    accounts.names = vec!["fresh".into()];
    accounts.identities.insert("fresh".into(), "test".into());
    let (details_send, details_receive) = std::sync::mpsc::channel();
    accounts.details.request_with(true, move |_| {
        details_receive.recv().unwrap();
        Some(crate::claude_accounts::profile_state::Roster::from_status(
            &[("fresh", r#"{"loggedIn":false}"#)],
        ))
    });
    let (usage_send, usage_receive) = std::sync::mpsc::channel();
    let usage_receive = std::sync::Mutex::new(usage_receive);
    let observed = jiff::Timestamp::now();
    accounts.live = Some(live_usage::LiveUsage::new(
        |_, _| {
            Ok(LiveAccount {
                email: "fresh".into(),
                organization: "org".into(),
            })
        },
        move |_, _, _| {
            usage_receive.lock().unwrap().recv().unwrap();
            Ok(LiveClaudeUsage {
                observed,
                five_hour: Some(LiveWindow {
                    used_percent: 42,
                    resets_at: Some(
                        observed
                            .checked_add(jiff::SignedDuration::from_hours(1))
                            .unwrap(),
                    ),
                }),
                seven_day: None,
            })
        },
        |_| Err(crate::providers::codex::live_usage::LiveChatGptFailure::NotConfigured.into()),
    ));
    accounts
        .live
        .as_mut()
        .unwrap()
        .open(&accounts.names, &accounts.identities, now);
    details_send.send(()).unwrap();
    assert!(wait_until(|| {
        accounts.refresh_if_due();
        !accounts.details.checking()
    }));
    usage_send.send(()).unwrap();
    assert!(wait_until(|| {
        accounts.refresh_if_due();
        matches!(
            accounts.live.as_ref().unwrap().fresh("fresh", now),
            live_usage::Row::Fresh(..)
        )
    }));
    assert!(accounts.usage_limits(now).is_empty());
    set_details(
        &mut accounts,
        vec![(
            "fresh",
            r#"{"loggedIn":true,"email":"fresh","orgId":"org"}"#,
        )],
    );
    assert!(accounts.usage_limits(now).contains_key("fresh"));
}
