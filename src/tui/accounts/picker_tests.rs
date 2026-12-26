use super::*;
use crate::tui::usage_limits::display::UsageDisplay;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};

#[path = "picker_behavior_tests.rs"]
mod behavior;

pub(super) fn accounts() -> Accounts {
    let mut accounts = Accounts::new(true);
    accounts.test_roster = quick::TestRoster::InMemory;
    accounts.names = vec!["default".into(), "backup".into(), "work".into()];
    accounts.selected = "work".into();
    accounts
}

pub(super) fn press(app: &mut crate::tui::MonitorApp, code: KeyCode) {
    let state: crate::monitor::snapshot::MonitorSnapshot = crate::monitor::mock_state().into();
    app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &state);
}

#[test]
fn n_opens_the_switcher_in_place_and_moves_through_targets_without_saving() {
    let mut app = crate::tui::mouse_tests::app_for_accounts_test(accounts());
    app.usage_open = false;
    press(&mut app, KeyCode::Char('n'));
    assert!(!app.usage_open && app.accounts.picker_open());
    assert_eq!(app.accounts.picker_focus_name(), Some("default"));
    press(&mut app, KeyCode::Char('n'));
    assert_eq!(app.accounts.picker_focus_name(), Some("backup"));
    press(&mut app, KeyCode::Down);
    assert_eq!(app.accounts.picker_focus_name(), Some("work"));
    let text = app.accounts.picker_text(100);
    assert!(text.contains("Claude profile") && text.contains("✓ work"));
    assert!(text.contains("PROFILE") && text.contains("ACCOUNT"));
    assert!(text.contains("5H") && text.contains("WEEK"));
    assert!(text.contains("Enter use  L sign in  A add  M manage  Esc close"));
    press(&mut app, KeyCode::Esc);
    assert!(!app.accounts.picker_open());
    assert_eq!(app.accounts.selected, "work");
}

#[test]
fn manage_opens_usage_and_closes_switcher() {
    let mut app = crate::tui::mouse_tests::app_for_accounts_test(accounts());
    app.usage_open = false;
    press(&mut app, KeyCode::Char('n'));
    assert!(app.accounts.picker_open());
    press(&mut app, KeyCode::Char('m'));
    assert!(app.usage_open && !app.accounts.picker_open());
}

#[test]
fn the_switcher_stays_closed_when_read_only_overridden_or_busy() {
    let mut read_only = Accounts::new(false);
    read_only.names = vec!["default".into(), "backup".into()];
    read_only.open_picker();
    assert!(!read_only.picker_open());
    let mut overridden = accounts();
    overridden.overridden = true;
    overridden.open_picker();
    assert!(!overridden.picker_open());
    assert!(overridden.status.is_empty());
    let mut acting = accounts();
    acting.focus = 1;
    acting.read_details();
    acting.action_key('d');
    acting.open_picker();
    assert!(!acting.picker_open());
}

#[test]
fn narrow_switcher_drops_account_and_closes_below_footer_width() {
    let mut accounts = accounts();
    accounts.identities = accounts
        .names
        .iter()
        .map(|name| (name.clone(), "test".into()))
        .collect();
    accounts.details.request_with(true, |_| {
        Some(crate::claude_accounts::profile_state::Roster::from_status(
            &[(
                "work",
                r#"{"loggedIn":true,"email":"engineer@company-example.com","orgId":"org"}"#,
            )],
        ))
    });
    let deadline = std::time::Instant::now() + crate::test_watchdog::TEST_WATCHDOG;
    while std::time::Instant::now() < deadline {
        accounts.details.poll();
        if !accounts.details.checking() {
            break;
        }
        std::thread::yield_now();
    }
    accounts.open_picker();
    let wide = accounts.picker_text(100);
    assert!(wide.contains("ACCOUNT") && wide.contains("WEEK") && wide.contains("5H"));
    let medium = accounts.picker_text(55);
    assert!(!medium.contains("ACCOUNT") && medium.contains("WEEK") && medium.contains("5H"));
    let closed = accounts.picker_text(50);
    assert!(!accounts.picker_open());
    assert!(closed.trim().is_empty());
}

#[test]
fn switcher_keeps_notice_on_cancel_ignores_percent_and_replaces_on_save() {
    let mut accounts = Accounts::new(true);
    accounts.finish(
        "Remove old",
        &crate::tui::actions::Finished {
            ok: true,
            warned: false,
            summary: "done".into(),
        },
    );
    accounts.test_roster = quick::TestRoster::InMemory;
    accounts.names = vec!["default".into(), "work".into()];
    accounts.selected = "default".into();
    let mut app = crate::tui::mouse_tests::app_for_accounts_test(accounts);
    press(&mut app, KeyCode::Char('%'));
    let notice = app.accounts.display_notice.clone();
    let action_msg = app.accounts.controls.message();
    assert!(notice.is_some() && action_msg.is_some());
    assert_eq!(app.accounts.display(), UsageDisplay::Left);

    press(&mut app, KeyCode::Char('n'));
    assert!(app.accounts.picker_open());
    assert_eq!(app.accounts.picker_focus_name(), Some("work"));
    assert_eq!(app.accounts.display_notice, notice);
    assert_eq!(app.accounts.controls.message(), action_msg);

    press(&mut app, KeyCode::Down);
    assert_eq!(app.accounts.picker_focus_name(), Some("default"));
    press(&mut app, KeyCode::Char('%'));
    assert_eq!(app.accounts.display(), UsageDisplay::Left);
    assert_eq!(app.accounts.display_notice, notice);

    press(&mut app, KeyCode::Esc);
    assert!(!app.accounts.picker_open());
    assert_eq!(app.accounts.display_notice, notice);
    assert_eq!(app.accounts.controls.message(), action_msg);

    press(&mut app, KeyCode::Char('n'));
    assert!(app.accounts.picker_open());
    app.accounts.use_focused_with("work", |_, _| Ok(()));
    assert!(!app.accounts.picker_open());
    assert!(app.accounts.display_notice.is_none());
    assert!(app.accounts.controls.message().is_none());
    assert_eq!(app.accounts.selected, "work");
    assert!(
        app.accounts
            .note_line(None)
            .to_string()
            .contains("work saved for the next launch")
    );
}

#[test]
fn chip_and_switcher_render_percent_left_with_used_bar_color() {
    let now = std::time::SystemTime::now();
    let mut accounts = display_tests::accounts_with_live_usage(now, |name| match name {
        "default" => (85, 20),
        _ => (30, 55),
    });
    accounts.set_display(UsageDisplay::Left);
    let state: crate::monitor::snapshot::MonitorSnapshot = crate::monitor::mock_state().into();
    let mut app = crate::tui::mouse_tests::app_for_accounts_test(accounts);

    let header = crate::tui::tests::draw(140, 1, |frame| {
        crate::tui::render_header(frame, frame.area(), &app, &state);
    });
    let header_text = crate::tui::tests::buffer_text(&header);
    assert!(header_text.contains("● Claude default  5h █░░░░░  15% left"));
    let chip_bar_x = (0..header.area.width)
        .find(|&x| header[(x, 0)].symbol() == "█")
        .unwrap();
    assert_eq!(header[(chip_bar_x, 0)].fg, crate::tui::RED);

    app.accounts.open_picker();
    let picker = crate::tui::tests::draw(100, 24, |frame| {
        app.accounts.render_picker(frame, frame.area());
    });
    let picker_text = crate::tui::tests::buffer_text(&picker);
    assert!(picker_text.contains("5H LEFT") && picker_text.contains("WEEK LEFT"));
    assert!(picker_text.contains("█░░░░░  15%") && picker_text.contains("█████░  80%"));
    assert!(picker_text.contains("████░░  70%") && picker_text.contains("███░░░  45%"));
    let row_y = |needle: &str| {
        (0..picker.area.height)
            .find(|&y| {
                (0..picker.area.width)
                    .map(|x| picker[(x, y)].symbol())
                    .collect::<String>()
                    .contains(needle)
            })
            .unwrap()
    };
    let default_y = row_y("✓ default");
    let default_x = (0..picker.area.width)
        .find(|&x| picker[(x, default_y)].symbol() == "█")
        .unwrap();
    assert_eq!(picker[(default_x, default_y)].fg, crate::tui::RED);

    let work_y = row_y("work@example.com");
    let work_bars: Vec<u16> = (0..picker.area.width)
        .filter(|&x| {
            picker[(x, work_y)].symbol() == "█"
                && (x == 0 || picker[(x - 1, work_y)].symbol() != "█")
        })
        .collect();
    assert_eq!(work_bars.len(), 2);
    assert_eq!(picker[(work_bars[0], work_y)].fg, crate::tui::PURPLE);
    assert_eq!(picker[(work_bars[1], work_y)].fg, crate::tui::YELLOW);
}

#[test]
fn switcher_result_from_overview_survives_first_usage_open() {
    let mut app = crate::tui::mouse_tests::app_for_accounts_test(accounts());
    app.usage_open = false;
    press(&mut app, KeyCode::Char('n'));
    app.accounts.use_focused_with("default", |_, _| Ok(()));
    assert!(!app.accounts.picker_open());

    press(&mut app, KeyCode::Char('n'));
    press(&mut app, KeyCode::Esc);

    app.accounts.open();
    assert!(
        app.accounts
            .note_line(None)
            .to_string()
            .contains("default saved for the next launch")
    );

    app.accounts.open();
    assert!(
        !app.accounts
            .note_line(None)
            .to_string()
            .contains("default saved for the next launch")
    );
}

#[test]
fn switcher_rows_show_table_usage_labels() {
    use crate::claude_accounts::live_usage::{
        LiveAccount, LiveClaudeUsage, LiveFailure, LiveWindow,
    };
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant, SystemTime};

    let now = SystemTime::now();
    let observed = jiff::Timestamp::from_second(
        now.duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64,
    )
    .unwrap();
    let stale_observed = observed - jiff::SignedDuration::from_secs(901);
    let gate = Arc::new(AtomicBool::new(false));
    let held = gate.clone();

    let mut accounts = Accounts::new(true);
    accounts.test_roster = quick::TestRoster::InMemory;
    accounts.identity_checked = Some(Instant::now() + Duration::from_secs(3600));
    accounts.names = vec![
        "fresh".into(),
        "stale".into(),
        "failed".into(),
        "waiting".into(),
    ];
    accounts.selected = "fresh".into();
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
            Ok(LiveAccount {
                email: format!("{name}@example.com"),
                organization: "org".into(),
            })
        },
        move |name, _, _| {
            if name == "failed" {
                return Err(LiveFailure::NotAvailable);
            }
            let at = if name == "stale" {
                stale_observed
            } else {
                observed
            };
            Ok(LiveClaudeUsage {
                observed: at,
                five_hour: Some(LiveWindow {
                    used_percent: 20,
                    resets_at: Some(at + jiff::SignedDuration::from_hours(2)),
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
    let deadline = Instant::now() + crate::test_watchdog::TEST_WATCHDOG;
    while Instant::now() < deadline {
        accounts.live.as_mut().unwrap().tick(now);
        let live = accounts.live.as_ref().unwrap();
        if matches!(live.fresh("fresh", now), live_usage::Row::Fresh(..))
            && matches!(live.fresh("stale", now), live_usage::Row::Stale { .. })
            && matches!(live.fresh("failed", now), live_usage::Row::Failed(_))
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    accounts.names.push("unchecked".into());
    accounts
        .identities
        .insert("unchecked".into(), "test".into());
    accounts.details.request_with(true, |_| {
        Some(crate::claude_accounts::profile_state::Roster::from_status(
            &[
                (
                    "fresh",
                    r#"{"loggedIn":true,"email":"fresh@example.com","orgId":"org"}"#,
                ),
                (
                    "stale",
                    r#"{"loggedIn":true,"email":"stale@example.com","orgId":"org"}"#,
                ),
                (
                    "failed",
                    r#"{"loggedIn":true,"email":"failed@example.com","orgId":"org"}"#,
                ),
                (
                    "waiting",
                    r#"{"loggedIn":true,"email":"waiting@example.com","orgId":"org"}"#,
                ),
                (
                    "unchecked",
                    r#"{"loggedIn":true,"email":"unchecked@example.com","orgId":"org"}"#,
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
    accounts.open_picker();
    let buffer = crate::tui::tests::draw(100, 24, |frame| {
        accounts.render_picker_at(frame, frame.area(), now);
    });
    let text = crate::tui::tests::buffer_text(&buffer);
    let line = |name: &str| {
        text.lines()
            .find(|row| row.contains(&format!("{name}@example.com")))
            .unwrap()
    };
    assert!(line("fresh").contains("20%") && line("fresh").contains(" - "));
    assert!(line("stale").contains("stale") && !line("stale").contains("not checked"));
    assert!(line("failed").contains("unknown") && !line("failed").contains("not checked"));
    assert!(line("waiting").contains("refreshing") && !line("waiting").contains("not checked"));
    assert!(line("unchecked").contains("not checked"));

    let stale_y = (0..buffer.area.height)
        .find(|&y| {
            (0..buffer.area.width)
                .map(|x| buffer[(x, y)].symbol())
                .collect::<String>()
                .contains("stale@example.com")
        })
        .unwrap();
    let stale_x = (0..buffer.area.width)
        .find(|&x| {
            (x..x.saturating_add(5).min(buffer.area.width))
                .map(|col| buffer[(col, stale_y)].symbol())
                .collect::<String>()
                == "stale"
                && x > 35
        })
        .unwrap();
    assert_eq!(buffer[(stale_x, stale_y)].fg, crate::tui::YELLOW);

    accounts.close();
    gate.store(true, Ordering::SeqCst);
}

#[test]
fn table_confirmation_omits_n_next_and_n_opens_switcher() {
    let mut accounts = accounts();
    accounts.focus = 0;
    let mut app = crate::tui::mouse_tests::app_for_accounts_test(accounts);
    press(&mut app, KeyCode::Enter);
    assert!(app.accounts.confirming());
    let text = crate::tui::tests::buffer_text(&crate::tui::tests::draw(80, 24, |frame| {
        app.accounts.render_confirmation(frame, frame.area());
    }));
    assert!(text.contains("Enter save") && text.contains("Esc cancel") && !text.contains("n next"));
    press(&mut app, KeyCode::Char('n'));
    assert!(!app.accounts.confirming());
    assert!(app.accounts.picker_open());
}

#[test]
fn single_profile_switcher_offers_only_add_and_esc() {
    let mut alone = Accounts::new(true);
    alone.test_roster = quick::TestRoster::InMemory;
    alone.names = vec!["default".into()];
    alone.selected = "default".into();
    let mut app = crate::tui::mouse_tests::app_for_accounts_test(alone);
    app.usage_open = false;
    press(&mut app, KeyCode::Char('n'));
    assert!(app.accounts.picker_open());
    let text = app.accounts.picker_text(80);
    assert!(text.contains("Only one profile. Press A to add another."));
    assert!(
        text.contains("A add  Esc close")
            && !text.contains("Enter use")
            && !text.contains("L sign in")
            && !text.contains("M manage")
    );
    assert!(app.accounts.picker.as_ref().unwrap().rows.is_empty());
    for code in [
        KeyCode::Enter,
        KeyCode::Char('l'),
        KeyCode::Char('m'),
        KeyCode::Down,
        KeyCode::Up,
        KeyCode::Char('j'),
        KeyCode::Char('k'),
        KeyCode::Char('n'),
    ] {
        press(&mut app, code);
        assert!(app.accounts.picker_open());
        assert!(!app.usage_open);
        assert!(app.accounts.status.is_empty());
    }
    assert_eq!(app.accounts.picker_click(40, 12), None);

    press(&mut app, KeyCode::Char('a'));
    assert!(!app.accounts.picker_open());
    assert!(app.usage_open && app.accounts.typing());
    app.accounts.cancel();
    app.usage_open = false;

    press(&mut app, KeyCode::Char('n'));
    assert!(app.accounts.picker_open());
    press(&mut app, KeyCode::Esc);
    assert!(!app.accounts.picker_open());
}

#[test]
fn switcher_scrolls_to_focus_and_clicks_drawn_profile_name() {
    let mut accounts = Accounts::new(true);
    accounts.test_roster = quick::TestRoster::InMemory;
    accounts.names = (0..8).map(|i| format!("p{i}")).collect();
    accounts.selected = "p0".into();
    let mut app = crate::tui::mouse_tests::app_for_accounts_test(accounts);
    press(&mut app, KeyCode::Char('n'));
    for _ in 0..5 {
        press(&mut app, KeyCode::Down);
    }
    assert_eq!(app.accounts.picker_focus_name(), Some("p6"));
    let buffer = crate::tui::tests::draw(60, 8, |frame| {
        app.accounts.render_picker(frame, frame.area());
    });
    let text = crate::tui::tests::buffer_text(&buffer);
    assert!(text.contains("p6") && !text.contains("✓ p0"));

    let (row_rect, row_name) = app
        .accounts
        .picker
        .as_ref()
        .unwrap()
        .rows
        .iter()
        .find(|(_, name)| name == "p6")
        .cloned()
        .unwrap();
    assert_eq!(row_name, "p6");
    app.accounts.names.remove(0);
    let code = app.accounts.picker_click(row_rect.x + 2, row_rect.y);
    assert_eq!(code, Some(KeyCode::Enter));
    assert_eq!(app.accounts.picker_focus_name(), Some("p6"));
}

#[test]
fn switcher_restores_pointer_and_blocks_clicks_under_setup() {
    let state: crate::monitor::snapshot::MonitorSnapshot = crate::monitor::mock_state().into();
    let mut app = crate::tui::mouse_tests::app_for_accounts_test(accounts());
    app.usage_open = false;
    let mut targets = crate::tui::MouseTargets::default();
    crate::tui::tests::draw(120, 40, |frame| {
        targets = crate::tui::render(frame, &mut app, &state);
    });
    let (active, _) = targets.active.unwrap();
    let border_y = active.y + active.height - 1;
    let moved = MouseEvent {
        kind: MouseEventKind::Moved,
        column: active.x + 1,
        row: border_y,
        modifiers: KeyModifiers::NONE,
    };
    app.handle_mouse_query(moved, &state, &targets, || Ok(targets.size));
    let mut pointer = crate::tui::pointer::Pointer::new(true);
    let mut out = Vec::new();
    app.refresh_pointer(&mut pointer, &mut out, &targets);
    assert_eq!(out, b"\x1b]22;ns-resize\x1b\\");

    press(&mut app, KeyCode::Char('n'));
    out.clear();
    app.refresh_pointer(&mut pointer, &mut out, &targets);
    assert_eq!(out, b"\x1b]22;default\x1b\\");

    app.accounts.picker_text(100);
    let row = app.accounts.picker.as_ref().unwrap().rows[1].0;
    app.show_setup = true;
    let click = MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: row.x + 2,
        row: row.y,
        modifiers: KeyModifiers::NONE,
    };
    app.handle_mouse(click, &state, &targets);
    assert!(app.accounts.picker_open());
    assert_eq!(app.accounts.selected, "work");
}

#[test]
fn chip_and_switcher_keep_plain_bars_without_tick_or_marks() {
    let now = std::time::SystemTime::now();
    let accounts = display_tests::accounts_with_live_usage(now, |_| (20, 85));
    let state: crate::monitor::snapshot::MonitorSnapshot = crate::monitor::mock_state().into();
    let mut app = crate::tui::mouse_tests::app_for_accounts_test(accounts);

    let header = crate::tui::tests::buffer_text(&crate::tui::tests::draw(140, 1, |frame| {
        crate::tui::render_header(frame, frame.area(), &app, &state);
    }));
    assert!(
        header.contains("● Claude default  week █████░  85%"),
        "{header}"
    );
    assert!(
        !header.contains('┃') && !header.contains('!') && !header.contains('▲'),
        "{header}"
    );

    app.accounts.open_picker();
    let picker = crate::tui::tests::buffer_text(&crate::tui::tests::draw(100, 24, |frame| {
        app.accounts.render_picker_at(frame, frame.area(), now);
    }));
    assert!(picker.contains("█████░  85%"), "{picker}");
    assert!(
        !picker.contains('┃') && !picker.contains('!') && !picker.contains('▲'),
        "{picker}"
    );
}
