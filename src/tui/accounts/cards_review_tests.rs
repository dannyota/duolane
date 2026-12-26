use super::super::*;
use crate::claude_accounts::live_usage::{LiveAccount, LiveClaudeUsage, LiveWindow};
use crate::providers::codex::live_usage::LiveChatGptFailure;
use crate::tui::accounts::cards::{CardContent, CardHeaderRight};
use crate::tui::mouse::CardRefresh;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::Instant;

fn usage_at(now: SystemTime, five: u8, seven: u8) -> LiveClaudeUsage {
    LiveClaudeUsage {
        five_hour: Some(LiveWindow {
            used_percent: five,
            resets_at: Some(jiff::Timestamp::try_from(now + Duration::from_secs(7200)).unwrap()),
        }),
        seven_day: Some(LiveWindow {
            used_percent: seven,
            resets_at: Some(
                jiff::Timestamp::try_from(now + Duration::from_secs(3 * 86_400)).unwrap(),
            ),
        }),
        observed: jiff::Timestamp::try_from(now - Duration::from_secs(60)).unwrap(),
    }
}

fn load_details(accounts: &mut Accounts, now: SystemTime, statuses: Vec<(String, String)>) {
    accounts.details.request_with(true, move |_| {
        let refs: Vec<(&str, &str)> = statuses
            .iter()
            .map(|(name, json)| (name.as_str(), json.as_str()))
            .collect();
        Some(crate::claude_accounts::profile_state::Roster::from_status(
            &refs,
        ))
    });
    let deadline = Instant::now() + crate::test_watchdog::TEST_WATCHDOG;
    while Instant::now() < deadline {
        accounts.refresh_if_due_at(now);
        if !accounts.details.checking() {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn claude_card_clears_previous_numbers_when_refresh_observes_new_account() {
    let now = fixed_now();
    let state: MonitorSnapshot = mock_state().into();
    let switched = Arc::new(AtomicBool::new(false));
    let check_switched = switched.clone();
    let (read_b_started_tx, read_b_started_rx) = mpsc::channel();
    let (unblock_tx, unblock_rx) = mpsc::channel();
    let unblock_rx = Arc::new(std::sync::Mutex::new(unblock_rx));

    let mut accounts = Accounts::new(true);
    accounts.test_roster = quick::TestRoster::InMemory;
    accounts.identity_checked = Some(Instant::now() + Duration::from_secs(3600));
    accounts.names = vec!["default".into()];
    accounts.selected = "default".into();
    accounts
        .identities
        .insert("default".into(), "default".into());
    accounts.live = Some(live_usage::LiveUsage::new(
        move |_, _| {
            let email = if check_switched.load(Ordering::SeqCst) {
                "b@example.com"
            } else {
                "a@example.com"
            };
            Ok(LiveAccount {
                email: email.into(),
                organization: "org".into(),
            })
        },
        move |_, account, _| {
            if account.email == "b@example.com" {
                let _ = read_b_started_tx.send(());
                let _ = unblock_rx
                    .lock()
                    .unwrap()
                    .recv_timeout(crate::test_watchdog::TEST_WATCHDOG);
                Ok(usage_at(now, 10, 20))
            } else {
                Ok(usage_at(now, 32, 54))
            }
        },
        |_| Err(LiveChatGptFailure::NotConfigured.into()),
    ));
    accounts.start_monitor_once_at(now);
    let deadline = Instant::now() + crate::test_watchdog::TEST_WATCHDOG;
    while Instant::now() < deadline {
        accounts.poll_live_at(now);
        if matches!(
            accounts.live.as_ref().unwrap().fresh("default", now),
            live_usage::Row::Fresh(..)
        ) {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    load_details(
        &mut accounts,
        now,
        vec![(
            "default".into(),
            r#"{"loggedIn":true,"email":"a@example.com","orgId":"org"}"#.into(),
        )],
    );

    let mut app = app();
    app.accounts = accounts;
    let initial = buffer_text(&draw(120, 36, |frame| {
        render_at(frame, &mut app, &state, now, jiff::tz::TimeZone::UTC);
    }));
    assert!(
        initial.contains("32%") && initial.contains("54%"),
        "{initial}"
    );

    switched.store(true, Ordering::SeqCst);
    app.accounts.live.as_mut().unwrap().expire_cooldowns();
    app.accounts
        .live
        .as_mut()
        .unwrap()
        .shift_next(Duration::from_secs(300));
    app.accounts.poll_live_at(now);
    let deadline = Instant::now() + crate::test_watchdog::TEST_WATCHDOG;
    let mut started = false;
    while Instant::now() < deadline {
        app.accounts.poll_live_at(now);
        if read_b_started_rx.try_recv().is_ok() {
            started = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(started, "refresh read for account_b did not start");

    let card_row = app
        .accounts
        .live
        .as_ref()
        .unwrap()
        .card_claude("default", now);
    let card = app.accounts.claude_card(now);
    let during = buffer_text(&draw(120, 36, |frame| {
        render_at(frame, &mut app, &state, now, jiff::tz::TimeZone::UTC);
    }));
    let _ = unblock_tx.send(());
    while app.accounts.live_active_workers() > 0 {
        app.accounts.poll_live_at(now);
        std::thread::sleep(Duration::from_millis(2));
    }

    assert!(
        matches!(card_row, live_usage::CardRow::Refreshing),
        "expected Refreshing after account changed in place, got {card_row:?}"
    );
    assert!(
        matches!(card.content, CardContent::State { ref text, .. } if text == "refreshing"),
        "{during}"
    );
    assert!(
        !during.contains("32%") && !during.contains("54%"),
        "{during}"
    );
}

#[test]
fn claude_extra_line_excludes_profiles_matching_live_card_account_before_details_catch_up() {
    let now = fixed_now();
    let run_case =
        |statuses: Vec<(&str, &str)>| -> MonitorApp {
            let mut accounts = Accounts::new(true);
            accounts.test_roster = quick::TestRoster::InMemory;
            accounts.identity_checked = Some(Instant::now() + Duration::from_secs(3600));
            accounts.names = vec!["same".into(), "alias".into(), "other".into()];
            accounts.selected = "alias".into();
            for name in &accounts.names {
                accounts.identities.insert(name.clone(), "test".into());
            }
            accounts.details.set_checked(
                crate::claude_accounts::profile_state::Roster::from_status(&statuses),
            );
            accounts.live = Some(live_usage::LiveUsage::new(
                |name, _| {
                    let email = match name {
                        "same" | "alias" => "shared@example.com",
                        _ => "distinct@example.com",
                    };
                    Ok(LiveAccount {
                        email: email.into(),
                        organization: "org".into(),
                    })
                },
                move |name, _, _| match name {
                    "same" | "alias" => Ok(usage_at(now, 30, 88)),
                    _ => Ok(usage_at(now, 15, 40)),
                },
                |_| Err(LiveChatGptFailure::NotConfigured.into()),
            ));
            accounts
                .live
                .as_mut()
                .unwrap()
                .open(&accounts.names, &accounts.identities, now);
            let deadline = Instant::now() + crate::test_watchdog::TEST_WATCHDOG;
            while Instant::now() < deadline {
                accounts.live.as_mut().unwrap().tick(now);
                let live = accounts.live.as_ref().unwrap();
                let done = accounts
                    .names
                    .iter()
                    .all(|name| matches!(live.fresh(name, now), live_usage::Row::Fresh(..)));
                if done {
                    break;
                }
                std::thread::sleep(Duration::from_millis(2));
            }
            accounts.close();
            let mut monitor = app();
            monitor.accounts = accounts;
            monitor
        };

    let no_alias_details = run_case(vec![
        (
            "same",
            r#"{"loggedIn":true,"email":"shared@example.com","orgId":"org"}"#,
        ),
        (
            "other",
            r#"{"loggedIn":true,"email":"distinct@example.com","orgId":"org"}"#,
        ),
    ]);
    assert_eq!(
        no_alias_details
            .accounts
            .claude_card(now)
            .extra_line
            .as_deref(),
        Some("2 more · fullest week 40% other")
    );
    let mut left = no_alias_details;
    left.accounts.display = crate::tui::usage_limits::display::UsageDisplay::Left;
    let line = left.accounts.claude_card(now).extra_line;
    assert!(line.as_deref() == Some("2 more · lowest week 60% left other"));
    let live = left.accounts.live.as_mut().unwrap();
    live.expire_cooldowns();
    live.open(&left.accounts.names, &left.accounts.identities, now);
    let line = left.accounts.claude_card(now).extra_line;
    assert!(line.as_deref() == Some("2 more profiles · none fresh"));

    let mut stale_alias_details = run_case(vec![
        (
            "same",
            r#"{"loggedIn":true,"email":"shared@example.com","orgId":"org"}"#,
        ),
        (
            "alias",
            r#"{"loggedIn":true,"email":"stale@example.com","orgId":"org"}"#,
        ),
        (
            "other",
            r#"{"loggedIn":true,"email":"distinct@example.com","orgId":"org"}"#,
        ),
    ]);
    assert_eq!(
        stale_alias_details
            .accounts
            .claude_card(now)
            .extra_line
            .as_deref(),
        Some("2 more · fullest week 40% other")
    );

    stale_alias_details
        .accounts
        .identities
        .insert("alias".into(), "replaced".into());
    assert_eq!(
        stale_alias_details
            .accounts
            .claude_card(now)
            .extra_line
            .as_deref(),
        Some("2 more · fullest week 88% same")
    );
}

#[test]
fn unconfigured_chatgpt_stays_unknown_without_button_or_refreshing_flash() {
    let now = fixed_now();
    let state: MonitorSnapshot = mock_state().into();

    let assert_never_refreshes = |app: &mut MonitorApp| {
        app.accounts.start_monitor_once_at(now);
        assert_eq!(app.accounts.live_active_workers(), 0);
        assert!(matches!(
            app.accounts.live.as_ref().unwrap().card_chatgpt(None, now),
            live_usage::CardRow::Unknown
        ));
        assert!(matches!(
            app.accounts.live.as_ref().unwrap().chatgpt_fresh(None, now),
            live_usage::Row::Unknown
        ));

        app.accounts.reload_overview_at(now);
        app.accounts.refresh_codex_card_at(now);
        app.accounts.open();
        app.accounts
            .live
            .as_mut()
            .unwrap()
            .shift_next(Duration::from_secs(300));
        app.accounts.live.as_mut().unwrap().tick(now);
        assert_eq!(app.accounts.live_active_workers(), 0);
        assert!(matches!(
            app.accounts.live.as_ref().unwrap().card_chatgpt(None, now),
            live_usage::CardRow::Unknown
        ));
        assert!(matches!(
            app.accounts.live.as_ref().unwrap().chatgpt_fresh(None, now),
            live_usage::Row::Unknown
        ));
        app.accounts.close();

        let card = app.accounts.codex_card(&state, now);
        assert!(matches!(card.header_right, CardHeaderRight::None));
        assert!(card.refresh_source.is_none());
        assert!(matches!(
            card.content,
            CardContent::State { ref text, warning: false } if text == "Unknown"
        ));

        let mut full_targets = MouseTargets::default();
        let full = buffer_text(&draw(120, 36, |frame| {
            full_targets = render_at(frame, app, &state, now, jiff::tz::TimeZone::UTC);
        }));
        assert!(
            !full_targets
                .card_buttons
                .iter()
                .any(|button| matches!(button.source, CardRefresh::Codex))
        );
        assert!(!full.contains("refreshing"), "{full}");

        let one_line = buffer_text(&draw(100, 30, |frame| {
            render_at(frame, app, &state, now, jiff::tz::TimeZone::UTC);
        }));
        assert!(one_line.contains("Codex Unknown") && !one_line.contains("Codex refreshing"));
    };

    let mut placeholder = app();
    placeholder.accounts = Accounts::new(true);
    placeholder.accounts.test_roster = quick::TestRoster::InMemory;
    placeholder.accounts.identity_checked = Some(Instant::now() + Duration::from_secs(3600));
    assert_never_refreshes(&mut placeholder);

    let runtime = tokio::runtime::Runtime::new().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let auth = dir.path().join("auth.json");
    let mut configured = app();
    configured.accounts = Accounts::new(true);
    configured.accounts.test_roster = quick::TestRoster::InMemory;
    configured.accounts.identity_checked = Some(Instant::now() + Duration::from_secs(3600));
    configured
        .accounts
        .configure_chat(Some(super::super::super::ChatContext {
            runtime: runtime.handle().clone(),
            provider: Arc::new(crate::providers::codex::CodexProvider::live_test_provider(
                auth,
            )),
            sources: vec![crate::config::codex_auth::AuthSource::ApiKey],
            monitor: crate::monitor::MonitorHandle::default(),
            endpoint: None,
        }));
    assert_never_refreshes(&mut configured);
}
