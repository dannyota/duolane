use super::*;
use crate::agy::live_usage::{LiveAgyFailure, LiveAgyGroup, LiveAgyUsage, LiveAgyWindow};
use crate::claude_accounts::live_usage::LiveFailure;
use crate::providers::codex::live_usage::{LiveChatGptFailure, LiveChatGptUsage};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, SystemTime};

fn sample_groups(now: SystemTime, count: usize) -> LiveAgyUsage {
    let mut groups = vec![
        LiveAgyGroup {
            name: "Gemini Models".into(),
            five_hour: Some(LiveAgyWindow {
                used_percent: 0.0,
                reset_at: None,
            }),
            weekly: Some(LiveAgyWindow {
                used_percent: 25.0,
                reset_at: Some(now + Duration::from_secs(7200)),
            }),
        },
        LiveAgyGroup {
            name: "Claude and GPT models".into(),
            five_hour: Some(LiveAgyWindow {
                used_percent: 60.0,
                reset_at: Some(now + Duration::from_secs(3600)),
            }),
            weekly: Some(LiveAgyWindow {
                used_percent: 85.0,
                reset_at: Some(now + Duration::from_secs(86400)),
            }),
        },
    ];
    for index in 2..count {
        groups.push(LiveAgyGroup {
            name: format!("Extra Group {index}"),
            five_hour: Some(LiveAgyWindow {
                used_percent: 10.0,
                reset_at: None,
            }),
            weekly: Some(LiveAgyWindow {
                used_percent: 20.0,
                reset_at: Some(now + Duration::from_secs(86400)),
            }),
        });
    }
    groups.truncate(count);
    LiveAgyUsage {
        observed_at: now,
        groups,
    }
}

fn pump_agy(accounts: &mut Accounts, now: SystemTime) {
    let live = accounts.live.as_mut().unwrap();
    for _ in 0..1000 {
        live.tick(now);
        if !matches!(live.agy_fresh(now), live_usage::Row::Refreshing) {
            return;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    panic!("agy scheduler did not finish");
}

fn pane_text(buffer: &ratatui::buffer::Buffer, rect: ratatui::layout::Rect) -> String {
    (rect.y..rect.bottom())
        .map(|y| {
            (rect.x..rect.right())
                .map(|x| buffer[(x, y)].symbol())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn focus_order_clicks_single_source_refresh_and_overlay_guards() {
    let now = SystemTime::now();
    let claude_calls = Arc::new(AtomicUsize::new(0));
    let chat_calls = Arc::new(AtomicUsize::new(0));
    let agy_calls = Arc::new(AtomicUsize::new(0));
    let (c_calls, g_calls, a_calls) = (claude_calls.clone(), chat_calls.clone(), agy_calls.clone());
    let sample = sample_groups(now, 2);
    let mut accounts = Accounts::new(true);
    accounts.names = vec!["default".into(), "backup".into()];
    accounts.selected = "default".into();
    accounts.identities = [
        ("default".into(), "id-1".into()),
        ("backup".into(), "id-2".into()),
    ]
    .into();
    accounts.live = Some(
        live_usage::LiveUsage::new(
            move |_, _| {
                c_calls.fetch_add(1, Ordering::SeqCst);
                Err(LiveFailure::SignedOut)
            },
            |_, _, _| Err(LiveFailure::NotAvailable),
            move |_| {
                g_calls.fetch_add(1, Ordering::SeqCst);
                Ok(LiveChatGptUsage {
                    primary: None,
                    secondary: None,
                    observed_at: now,
                    account_tag: "acct".into(),
                })
            },
        )
        .with_agy(
            || Some(PathBuf::from("/fake/agy")),
            move |_, _| {
                a_calls.fetch_add(1, Ordering::SeqCst);
                Ok(sample.clone())
            },
        ),
    );
    accounts
        .live
        .as_mut()
        .unwrap()
        .open(&accounts.names, &accounts.identities, now);
    pump_agy(&mut accounts, now);
    for _ in 0..1000 {
        accounts.live.as_mut().unwrap().tick(now);
        if matches!(
            accounts.live.as_ref().unwrap().chatgpt_fresh(None, now),
            live_usage::Row::Fresh(..)
        ) && claude_calls.load(Ordering::SeqCst) == 2
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    let state: crate::monitor::snapshot::MonitorSnapshot = crate::monitor::mock_state().into();
    let mut app = crate::tui::mouse_tests::app_for_accounts_test(accounts);
    let press = |app: &mut crate::tui::MonitorApp, code| {
        app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &state);
    };

    assert_eq!(app.accounts.focus, 0);
    press(&mut app, KeyCode::Down);
    assert_eq!(app.accounts.focus, 1);
    press(&mut app, KeyCode::Down);
    assert_eq!(app.accounts.focus, 2);
    press(&mut app, KeyCode::Down);
    assert_eq!(app.accounts.focus, 3);
    press(&mut app, KeyCode::Down);
    assert_eq!(app.accounts.focus, 3);

    for code in [
        KeyCode::Enter,
        KeyCode::Char('l'),
        KeyCode::Char('d'),
        KeyCode::Char('s'),
    ] {
        press(&mut app, code);
        assert!(!app.accounts.confirming());
    }
    let mut targets = Default::default();
    let screen = crate::tui::tests::draw(190, 32, |frame| {
        targets = crate::tui::render_at(frame, &mut app, &state, now, jiff::tz::TimeZone::UTC);
    });
    for label in ["[Enter Use]", "[L Sign in]", "[D Remove]", "[S Switch]"] {
        let (column, row) = crate::tui::tests::placeholder_position(&screen, label).unwrap();
        assert_eq!(screen[(column, row)].fg, crate::tui::SEPARATOR);
    }
    press(&mut app, KeyCode::Up);
    assert_eq!(app.accounts.focus, 2);
    for code in [
        KeyCode::Enter,
        KeyCode::Char('l'),
        KeyCode::Char('d'),
        KeyCode::Char('s'),
    ] {
        press(&mut app, code);
        assert!(!app.accounts.confirming());
    }
    press(&mut app, KeyCode::Up);
    assert_eq!(app.accounts.focus, 1);

    let chat_pos = (
        app.accounts.subscription.x + 1,
        app.accounts.subscription.y + 1,
    );
    let agy_pos = (app.accounts.agy_pane.x + 1, app.accounts.agy_pane.y + 1);
    let left_click = |(column, row)| MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column,
        row,
        modifiers: KeyModifiers::NONE,
    };

    app.handle_mouse(left_click(chat_pos), &state, &targets);
    assert_eq!(app.accounts.focus, 2);
    assert_eq!(chat_calls.load(Ordering::SeqCst), 1);

    app.accounts.live.as_mut().unwrap().expire_cooldowns();
    app.handle_mouse(left_click(chat_pos), &state, &targets);
    for _ in 0..1000 {
        app.accounts.live.as_mut().unwrap().tick(now);
        if chat_calls.load(Ordering::SeqCst) == 2 {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(chat_calls.load(Ordering::SeqCst), 2);
    assert_eq!(agy_calls.load(Ordering::SeqCst), 1);
    assert_eq!(claude_calls.load(Ordering::SeqCst), 2);

    app.handle_mouse(left_click(agy_pos), &state, &targets);
    for _ in 0..1000 {
        app.accounts.live.as_mut().unwrap().tick(now);
        if agy_calls.load(Ordering::SeqCst) == 2 {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(app.accounts.focus, 3);
    assert_eq!(agy_calls.load(Ordering::SeqCst), 2);
    assert_eq!(chat_calls.load(Ordering::SeqCst), 2);
    assert_eq!(claude_calls.load(Ordering::SeqCst), 2);

    app.accounts.live.as_mut().unwrap().expire_cooldowns();
    app.show_help = true;
    app.handle_mouse(left_click(chat_pos), &state, &targets);
    assert_eq!(app.accounts.focus, 3);
    assert_eq!(chat_calls.load(Ordering::SeqCst), 2);
    app.show_help = false;

    app.accounts.focus = 1;
    press(&mut app, KeyCode::Enter);
    assert!(app.accounts.confirming());
    app.handle_mouse(left_click(agy_pos), &state, &targets);
    assert_eq!(app.accounts.focus, 1);
    assert_eq!(agy_calls.load(Ordering::SeqCst), 2);
}

#[test]
fn render_snapshots_wide_narrow_compact_stale_failed_and_hidden() {
    let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000);
    let snapshot: crate::monitor::snapshot::MonitorSnapshot = crate::monitor::mock_state().into();

    let hidden_buf = crate::tui::tests::draw(190, 30, |frame| {
        let mut read_only = Accounts::new(false);
        read_only.render_at(frame, frame.area(), &snapshot, now, jiff::tz::TimeZone::UTC);
    });
    assert!(!crate::tui::tests::buffer_text(&hidden_buf).contains("Antigravity plan"));

    let mut no_agy = Accounts::new(true);
    no_agy.names = vec!["default".into()];
    no_agy.live = Some(
        live_usage::LiveUsage::new(
            |_, _| Err(LiveFailure::SignedOut),
            |_, _, _| Err(LiveFailure::NotAvailable),
            |_| Err(LiveChatGptFailure::NotConfigured.into()),
        )
        .with_agy(|| None, |_, _| Err(LiveAgyFailure::Failed)),
    );
    no_agy
        .live
        .as_mut()
        .unwrap()
        .open(&[], &Default::default(), now);
    let no_agy_buf = crate::tui::tests::draw(190, 30, |frame| {
        no_agy.render_at(frame, frame.area(), &snapshot, now, jiff::tz::TimeZone::UTC);
    });
    assert!(!crate::tui::tests::buffer_text(&no_agy_buf).contains("Antigravity plan"));
    assert_eq!(no_agy.agy_pane, ratatui::layout::Rect::default());

    let sample = sample_groups(now, 2);
    let mut accounts = Accounts::new(true);
    accounts.names = vec!["default".into()];
    accounts.selected = "default".into();
    accounts.live = Some(
        live_usage::LiveUsage::new(
            |_, _| Err(LiveFailure::SignedOut),
            |_, _, _| Err(LiveFailure::NotAvailable),
            |_| Err(LiveChatGptFailure::NotConfigured.into()),
        )
        .with_agy(
            || Some(PathBuf::from("/fake/agy")),
            move |_, _| Ok(sample.clone()),
        ),
    );
    accounts
        .live
        .as_mut()
        .unwrap()
        .open(&[], &Default::default(), now);
    pump_agy(&mut accounts, now);

    let wide = crate::tui::tests::draw(190, 30, |frame| {
        accounts.render_at(frame, frame.area(), &snapshot, now, jiff::tz::TimeZone::UTC);
    });
    assert_eq!(accounts.subscription.width, 52);
    assert_eq!(accounts.agy_pane.width, 52);
    assert_eq!(accounts.agy_pane.x, accounts.subscription.x);
    assert_eq!(accounts.agy_pane.y, accounts.subscription.bottom());
    let wide_agy = pane_text(&wide, accounts.agy_pane);
    assert!(wide_agy.contains("Antigravity plan"), "{wide_agy}");
    assert!(wide_agy.contains("Gemini Models"), "{wide_agy}");
    assert!(wide_agy.contains("Claude and GPT models"), "{wide_agy}");
    let five_pos = wide_agy.find("5h").unwrap();
    let week_pos = wide_agy.find("weekly").unwrap();
    assert!(five_pos < week_pos, "{wide_agy}");
    assert!(
        wide_agy.contains("0.0%") && wide_agy.contains("25.0%"),
        "{wide_agy}"
    );
    assert!(
        wide_agy.contains("reset -") || wide_agy.contains("0.0% -"),
        "{wide_agy}"
    );

    let narrow = crate::tui::tests::draw(100, 26, |frame| {
        accounts.render_at(frame, frame.area(), &snapshot, now, jiff::tz::TimeZone::UTC);
    });
    assert_eq!(accounts.agy_pane.x, accounts.subscription.x);
    assert_eq!(accounts.agy_pane.width, 100);
    assert_eq!(accounts.agy_pane.y, accounts.subscription.bottom());
    let narrow_agy = pane_text(&narrow, accounts.agy_pane);
    assert!(narrow_agy.contains("Antigravity plan"), "{narrow_agy}");
    assert!(narrow_agy.contains("Gemini Models"), "{narrow_agy}");

    let stale = crate::tui::tests::draw(190, 30, |frame| {
        accounts.render_at(
            frame,
            frame.area(),
            &snapshot,
            now + Duration::from_secs(900),
            jiff::tz::TimeZone::UTC,
        );
    });
    let stale_agy = pane_text(&stale, accounts.agy_pane);
    assert!(stale_agy.contains("Stale Antigravity plan"), "{stale_agy}");
    assert!(stale_agy.contains("stale 15m00s"), "{stale_agy}");
    assert!(
        !stale_agy.contains("25.0%") && !stale_agy.contains("Gemini Models"),
        "{stale_agy}"
    );

    let many = sample_groups(now, 6);
    accounts.live = Some(
        live_usage::LiveUsage::new(
            |_, _| Err(LiveFailure::SignedOut),
            |_, _, _| Err(LiveFailure::NotAvailable),
            |_| Err(LiveChatGptFailure::NotConfigured.into()),
        )
        .with_agy(
            || Some(PathBuf::from("/fake/agy")),
            move |_, _| Ok(many.clone()),
        ),
    );
    accounts
        .live
        .as_mut()
        .unwrap()
        .open(&[], &Default::default(), now);
    pump_agy(&mut accounts, now);
    let short = crate::tui::tests::draw(190, 9, |frame| {
        accounts.render_at(frame, frame.area(), &snapshot, now, jiff::tz::TimeZone::UTC);
    });
    let short_agy = pane_text(&short, accounts.agy_pane);
    assert!(short_agy.contains("4 more"), "{short_agy}");

    for (failure, expected) in [
        (LiveAgyFailure::TimedOut, "unknown · timed out"),
        (LiveAgyFailure::Failed, "unknown · failed"),
        (LiveAgyFailure::OutputTooLarge, "unknown · output too large"),
        (LiveAgyFailure::InvalidOutput, "unknown · invalid output"),
    ] {
        accounts.live = Some(
            live_usage::LiveUsage::new(
                |_, _| Err(LiveFailure::SignedOut),
                |_, _, _| Err(LiveFailure::NotAvailable),
                |_| Err(LiveChatGptFailure::NotConfigured.into()),
            )
            .with_agy(
                || Some(PathBuf::from("/fake/agy")),
                move |_, _| Err(failure),
            ),
        );
        accounts
            .live
            .as_mut()
            .unwrap()
            .open(&[], &Default::default(), now);
        pump_agy(&mut accounts, now);
        let failed = crate::tui::tests::draw(190, 20, |frame| {
            accounts.render_at(frame, frame.area(), &snapshot, now, jiff::tz::TimeZone::UTC);
        });
        let failed_agy = pane_text(&failed, accounts.agy_pane);
        assert!(failed_agy.contains(expected), "{failed_agy}");
    }
}

#[test]
fn pane_focus_persists_across_reload_and_open_and_drops_when_agy_disappears() {
    use std::sync::atomic::AtomicBool;
    let now = SystemTime::now();
    let agy_present = Arc::new(AtomicBool::new(true));
    let lookup_flag = agy_present.clone();
    let sample = sample_groups(now, 2);
    let mut accounts = Accounts::new(true);
    accounts.live = Some(
        live_usage::LiveUsage::new(
            |_, _| Err(LiveFailure::SignedOut),
            |_, _, _| Err(LiveFailure::NotAvailable),
            |_| Err(LiveChatGptFailure::NotConfigured.into()),
        )
        .with_agy(
            move || {
                lookup_flag
                    .load(Ordering::SeqCst)
                    .then(|| PathBuf::from("/fake/agy"))
            },
            move |_, _| Ok(sample.clone()),
        ),
    );

    accounts.enter();
    assert_eq!(accounts.focus, 0);

    let state: crate::monitor::snapshot::MonitorSnapshot = crate::monitor::mock_state().into();
    let mut app = crate::tui::mouse_tests::app_for_accounts_test(accounts);
    app.usage_open = false;
    let press = |app: &mut crate::tui::MonitorApp, code| {
        app.handle_key(KeyEvent::new(code, KeyModifiers::NONE), &state);
    };

    press(&mut app, KeyCode::Char('2'));
    assert_eq!(app.accounts.focus, 0);
    let base_len = app.accounts.names.len();
    assert!(base_len >= 1);

    app.accounts.focus = base_len;
    press(&mut app, KeyCode::Char('r'));
    assert_eq!(app.accounts.focus, app.accounts.names.len());
    press(&mut app, KeyCode::Char('2'));
    assert_eq!(app.accounts.focus, app.accounts.names.len());
    for code in [
        KeyCode::Enter,
        KeyCode::Char('l'),
        KeyCode::Char('d'),
        KeyCode::Char('s'),
    ] {
        press(&mut app, code);
        assert!(!app.accounts.confirming());
    }

    app.accounts.focus = app.accounts.names.len() + 1;
    press(&mut app, KeyCode::Char('r'));
    assert_eq!(app.accounts.focus, app.accounts.names.len() + 1);
    press(&mut app, KeyCode::Char('1'));
    press(&mut app, KeyCode::Char('2'));
    assert_eq!(app.accounts.focus, app.accounts.names.len() + 1);

    press(&mut app, KeyCode::Char('1'));
    agy_present.store(false, Ordering::SeqCst);
    press(&mut app, KeyCode::Char('2'));
    assert!(!app.accounts.agy_visible());
    assert_eq!(app.accounts.focus, app.accounts.names.len());
}

#[test]
fn wide_full_usage_render_shows_saved_and_selected_notes_with_fresh_live_panes() {
    use crate::providers::codex::live_usage::LiveChatGptWindow;
    let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000);
    let now_secs = 1_800_000_000;
    let chat = LiveChatGptUsage {
        primary: Some(LiveChatGptWindow {
            used_percent: Some(42.0),
            window_seconds: 18_000,
            reset_at: now_secs + 3_600,
        }),
        secondary: Some(LiveChatGptWindow {
            used_percent: Some(18.0),
            window_seconds: 604_800,
            reset_at: now_secs + 86_400,
        }),
        observed_at: now,
        account_tag: "acct".into(),
    };
    let agy = sample_groups(now, 2);
    let mut accounts = Accounts::new(true);
    accounts.names = vec!["default".into()];
    accounts.selected = "default".into();
    accounts.focus = 0;
    accounts.live = Some(
        live_usage::LiveUsage::new(
            |_, _| Err(LiveFailure::SignedOut),
            |_, _, _| Err(LiveFailure::NotAvailable),
            move |_| Ok(chat.clone()),
        )
        .with_agy(
            || Some(PathBuf::from("/fake/agy")),
            move |_, _| Ok(agy.clone()),
        ),
    );
    accounts
        .live
        .as_mut()
        .unwrap()
        .open(&[], &Default::default(), now);
    pump_agy(&mut accounts, now);
    for _ in 0..1000 {
        accounts.live.as_mut().unwrap().tick(now);
        if matches!(
            accounts.live.as_ref().unwrap().chatgpt_fresh(None, now),
            live_usage::Row::Fresh(..)
        ) {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    let mut snapshot: crate::monitor::snapshot::MonitorSnapshot =
        crate::monitor::mock_state().into();
    snapshot.codex_quota = None;
    let mut app = crate::tui::mouse_tests::app_for_accounts_test(accounts);
    let screen = crate::tui::tests::draw(190, 36, |frame| {
        crate::tui::render_at(frame, &mut app, &snapshot, now, jiff::tz::TimeZone::UTC);
    });
    let chat_text = pane_text(&screen, app.accounts.subscription);
    let agy_text = pane_text(&screen, app.accounts.agy_pane);
    assert!(
        chat_text.contains("42.0%") && chat_text.contains("18.0%"),
        "{chat_text}"
    );
    assert!(chat_text.contains("Saved: default"), "{chat_text}");
    assert!(
        chat_text.contains("Selected for next launch"),
        "{chat_text}"
    );
    assert!(agy_text.contains("Antigravity plan"), "{agy_text}");
    assert!(agy_text.contains("Gemini Models"), "{agy_text}");
    assert!(agy_text.contains("Claude and GPT models"), "{agy_text}");
}

#[test]
fn short_agy_pane_omits_state_line_to_show_groups() {
    use crate::tui::agy_usage::{AgyPaneView, render};
    use crate::tui::usage_limits::display::UsageDisplay;
    let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000);

    let two_view = AgyPaneView::Fresh(sample_groups(now, 2), now);
    let buf = crate::tui::tests::draw(52, 4, |frame| {
        render(
            frame,
            frame.area(),
            &two_view,
            now,
            jiff::tz::TimeZone::UTC,
            UsageDisplay::Used,
            false,
        );
    });
    let text = crate::tui::tests::buffer_text(&buf);
    assert!(!text.contains("Last reported"), "{text}");
    assert!(text.contains("Gemini Models"), "{text}");
    assert!(text.contains("Claude"), "{text}");

    let three_view = AgyPaneView::Fresh(sample_groups(now, 3), now);
    let buf = crate::tui::tests::draw(52, 4, |frame| {
        render(
            frame,
            frame.area(),
            &three_view,
            now,
            jiff::tz::TimeZone::UTC,
            UsageDisplay::Used,
            false,
        );
    });
    let text = crate::tui::tests::buffer_text(&buf);
    assert!(!text.contains("Last reported"), "{text}");
    assert!(text.contains("Gemini Models"), "{text}");
    assert!(text.contains("… 2 more"), "{text}");

    let one_view = AgyPaneView::Fresh(sample_groups(now, 1), now);
    let buf = crate::tui::tests::draw(52, 3, |frame| {
        render(
            frame,
            frame.area(),
            &one_view,
            now,
            jiff::tz::TimeZone::UTC,
            UsageDisplay::Used,
            false,
        );
    });
    let text = crate::tui::tests::buffer_text(&buf);
    assert!(!text.contains("Last reported"), "{text}");
    assert!(text.contains("Gemini Models"), "{text}");

    let buf = crate::tui::tests::draw(52, 3, |frame| {
        render(
            frame,
            frame.area(),
            &two_view,
            now,
            jiff::tz::TimeZone::UTC,
            UsageDisplay::Used,
            false,
        );
    });
    let text = crate::tui::tests::buffer_text(&buf);
    assert!(!text.contains("Last reported"), "{text}");
    assert!(text.contains("… 2 more"), "{text}");
}

#[test]
fn two_lines_mode_wraps_long_window_lines_without_clipping() {
    use crate::tui::agy_usage::{AgyPaneView, render};
    let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000);
    let usage = LiveAgyUsage {
        observed_at: now,
        groups: vec![LiveAgyGroup {
            name: "Claude and GPT models".into(),
            five_hour: Some(LiveAgyWindow {
                used_percent: 100.0,
                reset_at: Some(now + Duration::from_secs(10 * 3600 + 59 * 60)),
            }),
            weekly: Some(LiveAgyWindow {
                used_percent: 100.0,
                reset_at: Some(now + Duration::from_secs(23 * 3600 + 59 * 60)),
            }),
        }],
    };
    let view = AgyPaneView::Fresh(usage, now);
    let buf = crate::tui::tests::draw(28, 7, |frame| {
        render(
            frame,
            frame.area(),
            &view,
            now,
            jiff::tz::TimeZone::UTC,
            crate::tui::usage_limits::display::UsageDisplay::Used,
            false,
        );
    });
    let text = crate::tui::tests::buffer_text(&buf);
    assert!(text.contains("10h59m") && text.contains("23h59m"), "{text}");
}

#[test]
fn pane_focus_persists_after_failed_initial_roster_load() {
    let now = SystemTime::now();
    let sample = sample_groups(now, 2);
    let mut accounts = Accounts::new(true);
    accounts.live = Some(
        live_usage::LiveUsage::new(
            |_, _| Err(LiveFailure::SignedOut),
            |_, _, _| Err(LiveFailure::NotAvailable),
            |_| Err(LiveChatGptFailure::NotConfigured.into()),
        )
        .with_agy(
            || Some(PathBuf::from("/fake/agy")),
            move |_, _| Ok(sample.clone()),
        ),
    );
    accounts
        .live
        .as_mut()
        .unwrap()
        .open(&[], &Default::default(), now);
    assert!(accounts.agy_visible());

    accounts.load_roster_with(true, || Err(anyhow::anyhow!("boom")));
    assert!(accounts.entered);
    assert!(accounts.names.is_empty());
    assert_eq!(accounts.focus, 0);

    accounts.down();
    assert_eq!(accounts.focus, 1);

    accounts.load_roster_with(true, || Err(anyhow::anyhow!("boom")));
    assert_eq!(accounts.focus, 1);

    accounts.load_roster_with(false, || {
        Ok((
            vec!["default".into(), "backup".into()],
            Default::default(),
            "default".into(),
            false,
        ))
    });
    assert_eq!(accounts.focus, 3);
}
