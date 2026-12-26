use super::*;
use crate::tui::usage_limits::display::UsageDisplay;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

fn press_percent(
    app: &mut crate::tui::MonitorApp,
    state: &crate::monitor::snapshot::MonitorSnapshot,
) {
    app.handle_key(KeyEvent::new(KeyCode::Char('%'), KeyModifiers::NONE), state);
}

#[cfg(unix)]
#[test]
fn percent_key_toggles_and_is_blocked_by_confirmations() {
    let state: crate::monitor::snapshot::MonitorSnapshot = crate::monitor::mock_state().into();
    let mut accounts = Accounts::new(true);
    accounts.names = vec!["default".into(), "work".into()];
    accounts.selected = "default".into();
    accounts.focus = 1;
    let mut app = crate::tui::mouse_tests::app_for_accounts_test(accounts);
    assert_eq!(app.accounts.display(), UsageDisplay::Used);

    press_percent(&mut app, &state);
    assert_eq!(app.accounts.display(), UsageDisplay::Left);

    app.accounts.pending = Some(("work".into(), "default".into(), None));
    press_percent(&mut app, &state);
    assert_eq!(app.accounts.display(), UsageDisplay::Left);
    app.accounts.cancel();

    app.accounts.read_details();
    app.accounts.action_key('d');
    assert!(app.accounts.confirming());
    press_percent(&mut app, &state);
    assert_eq!(app.accounts.display(), UsageDisplay::Left);
    app.accounts.cancel();

    app.accounts.action_key('a');
    assert!(app.accounts.typing());
    press_percent(&mut app, &state);
    assert_eq!(app.accounts.display(), UsageDisplay::Left);
    app.accounts.cancel();

    app.show_help = true;
    press_percent(&mut app, &state);
    assert_eq!(app.accounts.display(), UsageDisplay::Left);
    app.show_help = false;

    app.show_setup = true;
    press_percent(&mut app, &state);
    assert_eq!(app.accounts.display(), UsageDisplay::Left);
    app.show_setup = false;

    app.phase = crate::tui::MonitorPhase::ConfirmingShutdown;
    press_percent(&mut app, &state);
    assert_eq!(app.accounts.display(), UsageDisplay::Left);
    app.phase = crate::tui::MonitorPhase::Running;

    press_percent(&mut app, &state);
    assert_eq!(app.accounts.display(), UsageDisplay::Used);
}

#[cfg(unix)]
pub(super) fn accounts_with_live_usage(
    now: std::time::SystemTime,
    usage: impl Fn(&str) -> (u8, u8) + Send + Sync + 'static,
) -> Accounts {
    accounts_with_live_names(now, &["default", "work"], usage)
}

#[cfg(unix)]
pub(super) fn accounts_with_live_names(
    now: std::time::SystemTime,
    names: &[&str],
    usage: impl Fn(&str) -> (u8, u8) + Send + Sync + 'static,
) -> Accounts {
    use crate::claude_accounts::live_usage::{LiveAccount, LiveClaudeUsage, LiveWindow};
    use std::time::{Duration, Instant};

    let observed = jiff::Timestamp::from_second(
        now.duration_since(std::time::SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64,
    )
    .unwrap();
    let mut accounts = Accounts::new(true);
    accounts.test_roster = quick::TestRoster::InMemory;
    accounts.identity_checked = Some(Instant::now() + Duration::from_secs(3600));
    accounts.names = names.iter().map(|name| (*name).to_owned()).collect();
    accounts.selected = accounts.names[0].clone();
    accounts.focus = 1.min(accounts.names.len().saturating_sub(1));
    accounts.identities = accounts
        .names
        .iter()
        .map(|name| {
            (
                name.clone(),
                if name == "default" {
                    "default".into()
                } else {
                    "test".into()
                },
            )
        })
        .collect();
    accounts.live = Some(live_usage::LiveUsage::new(
        |name, _| {
            Ok(LiveAccount {
                email: format!("{name}@example.com"),
                organization: "org".into(),
            })
        },
        move |name, _, _| {
            let (five, week) = usage(name);
            Ok(LiveClaudeUsage {
                observed,
                five_hour: Some(LiveWindow {
                    used_percent: five,
                    resets_at: Some(observed + jiff::SignedDuration::from_hours(2)),
                }),
                seven_day: Some(LiveWindow {
                    used_percent: week,
                    resets_at: Some(observed + jiff::SignedDuration::from_hours(48)),
                }),
            })
        },
        |_| Err(crate::providers::codex::live_usage::LiveChatGptFailure::NotConfigured.into()),
    ));
    accounts
        .live
        .as_mut()
        .unwrap()
        .open(&accounts.names, &accounts.identities, now);
    let deadline = Instant::now() + crate::test_watchdog::TEST_WATCHDOG;
    while Instant::now() < deadline {
        accounts.live.as_mut().unwrap().tick(now);
        if accounts.names.iter().all(|name| {
            matches!(
                accounts.live.as_ref().unwrap().fresh(name, now),
                live_usage::Row::Fresh(..)
            )
        }) {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    let statuses: Vec<(String, String)> = accounts
        .names
        .iter()
        .map(|name| {
            (
                name.clone(),
                format!(r#"{{"loggedIn":true,"email":"{name}@example.com","orgId":"org"}}"#),
            )
        })
        .collect();
    accounts.details.request_with(true, move |_| {
        let refs: Vec<(&str, &str)> = statuses
            .iter()
            .map(|(name, json)| (name.as_str(), json.as_str()))
            .collect();
        Some(crate::claude_accounts::profile_state::Roster::from_status(
            &refs,
        ))
    });
    while Instant::now() < deadline {
        accounts.refresh_if_due();
        if !accounts.details.checking() {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    accounts
}

#[cfg(unix)]
#[test]
fn confirmation_and_bottom_total_follow_display_mode() {
    let now = std::time::SystemTime::now();
    let mut accounts = accounts_with_live_usage(now, |_| (20, 40));
    accounts.pending = Some(("work".into(), "default".into(), None));
    let snapshot: crate::monitor::snapshot::MonitorSnapshot = crate::monitor::mock_state().into();
    let render_both = |accounts: &mut Accounts| {
        let pane = crate::tui::tests::buffer_text(&crate::tui::tests::draw(160, 16, |frame| {
            accounts.render_at(frame, frame.area(), &snapshot, now, jiff::tz::TimeZone::UTC);
        }));
        let confirm = crate::tui::tests::buffer_text(&crate::tui::tests::draw(80, 24, |frame| {
            accounts.render_confirmation(frame, frame.area());
        }));
        (pane, confirm)
    };
    let (used_pane, used_confirm) = render_both(&mut accounts);
    assert!(used_pane.contains("all accounts: 5H 20% used, 7D 40% used (2 of 2 with fresh usage)"));
    assert!(used_confirm.contains("5h 20% used · week 40% used"));

    accounts.set_display(UsageDisplay::Left);
    let (left_pane, left_confirm) = render_both(&mut accounts);
    assert!(left_pane.contains("all accounts: 5H 80% left, 7D 60% left (2 of 2 with fresh usage)"));
    assert!(left_confirm.contains("5h 80% left · week 60% left"));
}

#[test]
fn unsaved_display_notice_is_visible_in_read_only_and_survives_roster_reload() {
    let state: crate::monitor::snapshot::MonitorSnapshot = crate::monitor::mock_state().into();
    let mut app = crate::tui::mouse_tests::app_for_accounts_test(Accounts::new(false));
    app.usage_open = false;
    press_percent(&mut app, &state);
    app.usage_open = true;
    for width in [80, 100] {
        let text = crate::tui::tests::buffer_text(&crate::tui::tests::draw(width, 24, |frame| {
            crate::tui::render_at(
                frame,
                &mut app,
                &state,
                std::time::SystemTime::now(),
                jiff::tz::TimeZone::UTC,
            );
        }));
        assert!(text.contains("Usage shows % left") && text.contains("not saved"));
    }

    #[cfg(unix)]
    {
        let dir = tempfile::tempdir().unwrap();
        let mut local = Accounts::new(true);
        local.names = vec!["default".into(), "work".into()];
        local.selected = "default".into();
        local.finish(
            "Remove old",
            &crate::tui::actions::Finished {
                ok: true,
                warned: false,
                summary: "done".into(),
            },
        );
        let mut local_app = crate::tui::mouse_tests::app_for_accounts_test(local);
        local_app.usage_open = false;
        press_percent(&mut local_app, &state);
        local_app.accounts.load_roster_with(false, || {
            Ok((
                vec!["default".into(), "work".into()],
                Default::default(),
                "default".into(),
                false,
            ))
        });
        let note = local_app.accounts.note_line(None).to_string();
        assert!(note.contains("not saved") && !note.contains("Remove old"));

        local_app.accounts.display_dir = Some(dir.path().to_path_buf());
        press_percent(&mut local_app, &state);
        let after_save = local_app.accounts.note_line(None).to_string();
        assert!(!after_save.contains("not saved"));
    }
}

#[cfg(unix)]
#[test]
fn dim_action_key_on_provider_pane_keeps_unsaved_notice() {
    let state: crate::monitor::snapshot::MonitorSnapshot = crate::monitor::mock_state().into();
    let mut accounts = Accounts::new(true);
    accounts.names = vec!["default".into(), "work".into()];
    accounts.selected = "default".into();
    accounts.focus = accounts.names.len();
    let mut app = crate::tui::mouse_tests::app_for_accounts_test(accounts);
    press_percent(&mut app, &state);
    let expected = app.accounts.display_notice.clone();
    assert!(expected.is_some());
    for key in ['l', 'd', 's'] {
        app.accounts.action_key(key);
        assert_eq!(app.accounts.display_notice, expected);
    }
}

#[cfg(unix)]
#[test]
fn cancelled_confirmations_keep_unsaved_notice() {
    let state: crate::monitor::snapshot::MonitorSnapshot = crate::monitor::mock_state().into();
    let mut accounts = Accounts::new(true);
    accounts.names = vec!["default".into(), "work".into()];
    accounts.selected = "default".into();
    accounts.focus = 1;
    let mut app = crate::tui::mouse_tests::app_for_accounts_test(accounts);
    press_percent(&mut app, &state);
    let notice = app.accounts.display_notice.clone();
    assert!(notice.is_some());

    app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), &state);
    assert!(app.accounts.confirming());
    assert_eq!(app.accounts.display_notice, notice);
    app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &state);
    assert_eq!(app.accounts.display_notice, notice);

    app.accounts.read_details();
    app.accounts.action_key('d');
    assert!(app.accounts.confirming());
    assert_eq!(app.accounts.display_notice, notice);
    app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &state);
    assert_eq!(app.accounts.display_notice, notice);

    app.accounts.action_key('a');
    assert!(app.accounts.typing());
    assert_eq!(app.accounts.display_notice, notice);
    app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &state);
    assert_eq!(app.accounts.display_notice, notice);
}

#[cfg(unix)]
#[test]
fn confirmed_selection_replaces_unsaved_notice() {
    let state: crate::monitor::snapshot::MonitorSnapshot = crate::monitor::mock_state().into();
    let mut accounts = Accounts::new(true);
    accounts.names = vec!["default".into(), "work".into()];
    accounts.selected = "default".into();
    accounts.focus = 1;
    let mut app = crate::tui::mouse_tests::app_for_accounts_test(accounts);
    press_percent(&mut app, &state);
    assert!(app.accounts.display_notice.is_some());

    app.accounts.confirm_with(|_, _| Ok(()));
    assert!(app.accounts.pending.is_some());
    assert!(app.accounts.display_notice.is_some());
    app.accounts.confirmation_visible = true;
    app.accounts.confirm_with(|_, _| Ok(()));
    assert!(app.accounts.display_notice.is_none());
    assert!(
        app.accounts
            .note_line(None)
            .to_string()
            .contains("Saved for next launch")
    );
}

#[cfg(unix)]
#[test]
fn proxy_usage_shows_only_claude_and_chatgpt_when_agy_is_available() {
    let now = std::time::SystemTime::now();
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("agy");
    std::fs::write(
        &program,
        "#!/bin/sh\n/usr/bin/touch \"$(/usr/bin/dirname \"$0\")/started\"\n",
    )
    .unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    let old_path = std::env::var_os("PATH");
    unsafe { std::env::set_var("PATH", dir.path()) };
    let mut accounts = Accounts::new(true);
    accounts
        .live
        .as_mut()
        .unwrap()
        .open(&[], &Default::default(), now);
    match old_path {
        Some(path) => unsafe { std::env::set_var("PATH", path) },
        None => unsafe { std::env::remove_var("PATH") },
    }
    let snapshot = crate::monitor::mock_state().into();
    let text = crate::tui::tests::buffer_text(&crate::tui::tests::draw(190, 24, |frame| {
        accounts.render_at(frame, frame.area(), &snapshot, now, jiff::tz::TimeZone::UTC);
    }));
    assert!(text.contains("Claude profiles"));
    assert!(text.contains("ChatGPT subscription"));
    assert!(!text.contains("Antigravity plan"));
    accounts.down();
    assert_eq!(accounts.focus, 0);
    accounts.shutdown();
    assert!(!dir.path().join("started").exists());
}

#[cfg(unix)]
#[test]
fn overview_cells_at_width_120_in_left_mode_do_not_clip_reset_time() {
    use std::time::{Duration, UNIX_EPOCH};
    let now_secs = 1_704_067_200u64;
    let now = UNIX_EPOCH + Duration::from_secs(now_secs);
    let five_reset = now_secs + 4 * 3600 + 59 * 60;
    let week_reset = now_secs + 6 * 86_400 + 23 * 3600;
    let mut state: crate::monitor::snapshot::MonitorSnapshot = crate::monitor::mock_state().into();
    state.codex_quota = Some(crate::monitor::CodexQuotaSnapshot {
        observed_at: now,
        primary: Some(crate::monitor::CodexQuotaWindow {
            used_percent: Some(0.0),
            window_minutes: Some(300),
            reset_at: Some(five_reset),
        }),
        secondary: Some(crate::monitor::CodexQuotaWindow {
            used_percent: Some(0.0),
            window_minutes: Some(10_080),
            reset_at: Some(week_reset),
        }),
    });
    let mut accounts = accounts_with_live_names(now, &["default"], |_| (0, 0));
    accounts.set_display(UsageDisplay::Left);
    let mut remote = Accounts::new(false);
    remote.set_display(UsageDisplay::Left);
    for (width, subject) in [(120u16, &accounts), (120u16, &remote), (180u16, &remote)] {
        let mut targets = crate::tui::MouseTargets::default();
        let text = crate::tui::tests::buffer_text(&crate::tui::tests::draw(width, 6, |frame| {
            crate::tui::cards::render(
                frame,
                frame.area(),
                crate::tui::cards::BandMode::Full,
                &state,
                subject,
                now,
                &mut targets,
            );
        }));
        if subject.local {
            assert!(
                text.contains("100% left") && text.contains("2h0m"),
                "{text}"
            );
            assert!(
                text.contains("100% left") && text.contains("2d0h"),
                "{text}"
            );
        } else {
            assert!(
                text.contains("100.0% left") && text.contains("4h59m"),
                "{text}"
            );
            assert!(
                text.contains("100.0% left") && text.contains("6d23h"),
                "{text}"
            );
        }
    }
    accounts.shutdown();
}

#[cfg(unix)]
#[test]
fn overview_cells_in_used_mode_match_master_at_widths_120_and_160() {
    use std::time::{Duration, UNIX_EPOCH};
    let now_secs = 1_704_067_200u64;
    let now = UNIX_EPOCH + Duration::from_secs(now_secs);
    let five_reset = now_secs + 4 * 3600 + 59 * 60;
    let week_reset = now_secs + 6 * 86_400 + 23 * 3600;
    let mut state: crate::monitor::snapshot::MonitorSnapshot = crate::monitor::mock_state().into();
    state.codex_quota = Some(crate::monitor::CodexQuotaSnapshot {
        observed_at: now,
        primary: Some(crate::monitor::CodexQuotaWindow {
            used_percent: Some(25.0),
            window_minutes: Some(300),
            reset_at: Some(five_reset),
        }),
        secondary: Some(crate::monitor::CodexQuotaWindow {
            used_percent: Some(40.0),
            window_minutes: Some(10_080),
            reset_at: Some(week_reset),
        }),
    });
    let accounts = accounts_with_live_names(now, &["default"], |_| (20, 40));
    let remote = Accounts::new(false);
    for width in [120u16, 160u16] {
        let mut targets = crate::tui::MouseTargets::default();
        let local_text =
            crate::tui::tests::buffer_text(&crate::tui::tests::draw(width, 6, |frame| {
                crate::tui::cards::render(
                    frame,
                    frame.area(),
                    crate::tui::cards::BandMode::Full,
                    &state,
                    &accounts,
                    now,
                    &mut targets,
                );
            }));
        assert!(
            local_text.contains("5h   ")
                && local_text.contains("20%")
                && local_text.contains("2h0m"),
            "{local_text}"
        );
        assert!(
            local_text.contains("week ")
                && local_text.contains("40%")
                && local_text.contains("2d0h"),
            "{local_text}"
        );

        let remote_text =
            crate::tui::tests::buffer_text(&crate::tui::tests::draw(width, 6, |frame| {
                crate::tui::cards::render(
                    frame,
                    frame.area(),
                    crate::tui::cards::BandMode::Full,
                    &state,
                    &remote,
                    now,
                    &mut targets,
                );
            }));
        assert!(
            remote_text.contains("25.0%") && remote_text.contains("4h59m"),
            "{remote_text}"
        );
        assert!(
            remote_text.contains("40.0%") && remote_text.contains("6d23h"),
            "{remote_text}"
        );
    }
    let mut accounts = accounts;
    accounts.shutdown();
}

#[cfg(unix)]
#[test]
fn overview_claude_cell_uses_in_memory_use_times_and_hides_when_remote() {
    let mut state: crate::monitor::snapshot::MonitorSnapshot = crate::monitor::mock_state().into();
    state.active.clear();
    state.recent.clear();
    let render_cell = |accounts: &Accounts| {
        let mut targets = crate::tui::MouseTargets::default();
        crate::tui::tests::buffer_text(&crate::tui::tests::draw(120, 6, |frame| {
            crate::tui::cards::render(
                frame,
                frame.area(),
                crate::tui::cards::BandMode::Full,
                &state,
                accounts,
                std::time::UNIX_EPOCH,
                &mut targets,
            );
        }))
    };
    let mut accounts = Accounts::new(true);
    accounts.set_test_roster(&["default", "work", "team"], "work");
    accounts.limits.insert(
        "default".into(),
        crate::claude_accounts::limits::Limits {
            observed_at: 999,
            ..Default::default()
        },
    );
    accounts.used.insert(
        "team".into(),
        crate::claude_accounts::limits::UseStamp { at: 500, seq: 1 },
    );
    assert!(render_cell(&accounts).contains("Claude · team"));

    accounts.used.clear();
    assert!(render_cell(&accounts).contains("Claude · work"));

    accounts.set_test_roster(&[], "");
    let no_roster = render_cell(&accounts);
    assert!(
        no_roster.contains("Claude")
            && !no_roster.contains("Claude ·")
            && no_roster.contains("not checked")
            && !no_roster.contains('↻')
    );

    accounts.local = false;
    accounts.set_test_roster(&["default", "team"], "default");
    accounts.used.insert(
        "team".into(),
        crate::claude_accounts::limits::UseStamp { at: 500, seq: 1 },
    );
    let remote = render_cell(&accounts);
    assert!(!remote.contains("Claude · team") && remote.contains("Unknown"));
}
