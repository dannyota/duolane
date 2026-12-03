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

    app.accounts.pending = Some(("work".into(), "default".into()));
    press_percent(&mut app, &state);
    assert_eq!(app.accounts.display(), UsageDisplay::Left);
    app.accounts.cancel();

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
#[test]
fn confirmation_and_bottom_total_follow_display_mode() {
    use crate::claude_accounts::live_usage::{LiveAccount, LiveClaudeUsage, LiveWindow};
    use std::time::{Duration, Instant, SystemTime};

    let now = SystemTime::now();
    let observed = jiff::Timestamp::from_second(
        now.duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64,
    )
    .unwrap();
    let mut accounts = Accounts::new(true);
    accounts.identity_checked = Some(Instant::now() + Duration::from_secs(3600));
    accounts.names = vec!["default".into(), "work".into()];
    accounts.selected = "default".into();
    accounts.focus = 1;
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
        move |_, _, _| {
            Ok(LiveClaudeUsage {
                observed,
                five_hour: Some(LiveWindow {
                    used_percent: 20,
                    resets_at: Some(observed + jiff::SignedDuration::from_hours(2)),
                }),
                seven_day: Some(LiveWindow {
                    used_percent: 40,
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
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        accounts.live.as_mut().unwrap().tick(now);
        if matches!(
            accounts.live.as_ref().unwrap().fresh("work", now),
            live_usage::Row::Fresh(..)
        ) && matches!(
            accounts.live.as_ref().unwrap().fresh("default", now),
            live_usage::Row::Fresh(..)
        ) {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    accounts.details.request_with(true, |_| {
        Some(crate::claude_accounts::profile_state::Roster::from_status(
            &[
                (
                    "default",
                    r#"{"loggedIn":true,"email":"default@example.com","orgId":"org"}"#,
                ),
                (
                    "work",
                    r#"{"loggedIn":true,"email":"work@example.com","orgId":"org"}"#,
                ),
            ],
        ))
    });
    while Instant::now() < deadline {
        accounts.refresh_if_due();
        if !accounts.details.checking() {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    accounts.pending = Some(("work".into(), "default".into()));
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
    assert!(
        used_pane.contains("all accounts: 5H 20% used, 7D 40% used (2 of 2 with fresh usage)"),
        "{used_pane}"
    );
    assert!(
        used_confirm.contains("5h 20% used · week 40% used"),
        "{used_confirm}"
    );

    accounts.set_display(UsageDisplay::Left);
    let (left_pane, left_confirm) = render_both(&mut accounts);
    assert!(
        left_pane.contains("all accounts: 5H 80% left, 7D 60% left (2 of 2 with fresh usage)"),
        "{left_pane}"
    );
    assert!(
        left_confirm.contains("5h 80% left · week 60% left"),
        "{left_confirm}"
    );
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
        assert!(
            text.contains("Usage shows % left") && text.contains("not saved"),
            "width {width}: {text}"
        );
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
        assert!(
            note.contains("not saved") && !note.contains("Remove old"),
            "{note}"
        );

        local_app.accounts.display_dir = Some(dir.path().to_path_buf());
        press_percent(&mut local_app, &state);
        let after_save = local_app.accounts.note_line(None).to_string();
        assert!(!after_save.contains("not saved"), "{after_save}");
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
fn quick_switch_keeps_notice_under_override_and_replaces_it_without_target() {
    let state: crate::monitor::snapshot::MonitorSnapshot = crate::monitor::mock_state().into();
    let mut accounts = Accounts::new(true);
    accounts.names = vec!["default".into(), "work".into()];
    accounts.selected = "default".into();
    accounts.finish(
        "Remove old",
        &crate::tui::actions::Finished {
            ok: true,
            summary: "done".into(),
        },
    );
    let mut app = crate::tui::mouse_tests::app_for_accounts_test(accounts);
    press_percent(&mut app, &state);
    let notice = app.accounts.display_notice.clone();
    let action_msg = app.accounts.controls.message();
    assert!(notice.is_some() && action_msg.is_some());

    app.accounts.overridden = true;
    app.accounts.quick_switch();
    assert_eq!(app.accounts.display_notice, notice);
    assert_eq!(app.accounts.controls.message(), action_msg);

    app.accounts.overridden = false;
    app.accounts.names.truncate(1);
    app.accounts.quick_switch();
    assert!(app.accounts.display_notice.is_none());
    assert_ne!(app.accounts.controls.message(), action_msg);
    assert_eq!(app.accounts.status, "No other profile to switch to");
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
fn agy_pane_renders_percent_left_with_used_bar_color() {
    use crate::agy::live_usage::{LiveAgyGroup, LiveAgyUsage, LiveAgyWindow};
    use crate::tui::agy_usage::{AgyPaneView, render};
    use std::time::{Duration, UNIX_EPOCH};

    let now = UNIX_EPOCH + Duration::from_secs(1_704_067_200);
    let view = AgyPaneView::Fresh(
        LiveAgyUsage {
            observed_at: now,
            groups: vec![LiveAgyGroup {
                name: "Gemini Models".into(),
                five_hour: Some(LiveAgyWindow {
                    used_percent: 85.0,
                    reset_at: Some(now + Duration::from_secs(3600)),
                }),
                weekly: Some(LiveAgyWindow {
                    used_percent: 20.0,
                    reset_at: Some(now + Duration::from_secs(86_400)),
                }),
            }],
        },
        now,
    );
    let buffer = crate::tui::tests::draw(80, 8, |frame| {
        render(
            frame,
            frame.area(),
            &view,
            now,
            jiff::tz::TimeZone::UTC,
            UsageDisplay::Left,
            false,
        );
    });
    let text = crate::tui::tests::buffer_text(&buffer);
    assert!(text.contains("15.0% left"), "{text}");
    assert!(text.contains("80.0% left"), "{text}");
    let row_5h = (0..buffer.area.height)
        .find(|&y| {
            (0..buffer.area.width)
                .map(|x| buffer[(x, y)].symbol())
                .collect::<String>()
                .contains("15.0% left")
        })
        .unwrap();
    let bar_x = (0..buffer.area.width)
        .find(|&x| buffer[(x, row_5h)].symbol() == "█")
        .unwrap();
    assert_eq!(buffer[(bar_x, row_5h)].fg, crate::tui::RED);
}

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
    let mut accounts = Accounts::new(true);
    accounts.set_display(UsageDisplay::Left);
    accounts.limits.insert(
        "default".into(),
        crate::claude_accounts::limits::Limits {
            five_hour: Some(crate::claude_accounts::limits::Window {
                used: 0.0,
                resets_at: Some(five_reset),
            }),
            seven_day: Some(crate::claude_accounts::limits::Window {
                used: 0.0,
                resets_at: Some(week_reset),
            }),
            observed_at: now_secs,
        },
    );
    let text = crate::tui::tests::buffer_text(&crate::tui::tests::draw(120, 5, |frame| {
        crate::tui::summary::render(
            frame,
            frame.area(),
            &state,
            &accounts,
            now,
            jiff::tz::TimeZone::UTC,
        );
    }));
    #[cfg(unix)]
    assert!(text.contains("100% left  4h59m"), "{text}");
    #[cfg(unix)]
    assert!(text.contains("100% left  6d23h"), "{text}");
    assert!(
        text.contains("  5h        ██████████ 100.0% left  04"),
        "{text}"
    );

    let wide = crate::tui::tests::buffer_text(&crate::tui::tests::draw(180, 5, |frame| {
        crate::tui::summary::render(
            frame,
            frame.area(),
            &state,
            &accounts,
            now,
            jiff::tz::TimeZone::UTC,
        );
    }));
    assert!(
        wide.contains("  5h        ██████████ 100.0% left  04:59:00 (in 4h59m)"),
        "{wide}"
    );
}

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
    let mut accounts = Accounts::new(true);
    accounts.limits.insert(
        "default".into(),
        crate::claude_accounts::limits::Limits {
            five_hour: Some(crate::claude_accounts::limits::Window {
                used: 0.2,
                resets_at: Some(five_reset),
            }),
            seven_day: Some(crate::claude_accounts::limits::Window {
                used: 0.4,
                resets_at: Some(week_reset),
            }),
            observed_at: now_secs,
        },
    );
    let card_lines = |width: u16, card: usize| -> (String, String) {
        let buffer = crate::tui::tests::draw(width, 5, |frame| {
            crate::tui::summary::render(
                frame,
                frame.area(),
                &state,
                &accounts,
                now,
                jiff::tz::TimeZone::UTC,
            );
        });
        let rects =
            ratatui::layout::Layout::horizontal([ratatui::layout::Constraint::Ratio(1, 3); 3])
                .split(buffer.area);
        let r = rects[card];
        let row = |y: u16| -> String {
            ((r.x + 1)..(r.right() - 1))
                .map(|x| buffer[(x, y)].symbol())
                .collect::<String>()
                .trim_end()
                .to_owned()
        };
        (row(2), row(3))
    };

    #[cfg(unix)]
    for width in [120u16, 160u16] {
        assert_eq!(
            card_lines(width, 0),
            (
                "  5h    ██░░░░░░░░ 20%  reset 4h59m".to_owned(),
                "  week  ████░░░░░░ 40%  reset 6d23h".to_owned(),
            )
        );
    }
    assert_eq!(
        card_lines(120, 1),
        (
            "  5h        ███░░░░░░░ 25.0%  reset 04".to_owned(),
            "  week      ████░░░░░░ 40.0%  reset 23".to_owned(),
        )
    );
    assert_eq!(
        card_lines(160, 1),
        (
            "  5h        ███░░░░░░░ 25.0%  reset 04:59:00 (in 4h5".to_owned(),
            "  week      ████░░░░░░ 40.0%  reset 23:00:00 (in 167".to_owned(),
        )
    );
}
