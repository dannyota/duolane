use super::*;
use crate::claude_accounts::live_usage::LiveFailure;
use crate::providers::codex::live_usage::LiveChatGptUsage;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, SystemTime};

#[path = "provider_click_test.rs"]
mod click_test;

#[test]
fn focus_order_chat_click_refresh_and_overlay_guards() {
    let now = SystemTime::now();
    let claude_calls = Arc::new(AtomicUsize::new(0));
    let chat_calls = Arc::new(AtomicUsize::new(0));
    let (c_calls, g_calls) = (claude_calls.clone(), chat_calls.clone());
    let mut accounts = Accounts::new(true);
    accounts.names = vec!["default".into(), "backup".into()];
    accounts.selected = "default".into();
    accounts.identities = [
        ("default".into(), "id-1".into()),
        ("backup".into(), "id-2".into()),
    ]
    .into();
    accounts.live = Some(live_usage::LiveUsage::new(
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
    ));
    accounts
        .live
        .as_mut()
        .unwrap()
        .open(&accounts.names, &accounts.identities, now);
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
    assert_eq!(app.accounts.focus, 2);
    press(&mut app, KeyCode::Down);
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
    let screen = crate::tui::tests::draw(190, 32, |frame| {
        crate::tui::render_at(frame, &mut app, &state, now, jiff::tz::TimeZone::UTC);
    });
    for label in ["[Enter Use]", "[L Sign in]", "[D Remove]", "[S Switch]"] {
        let (column, row) = crate::tui::tests::placeholder_position(&screen, label).unwrap();
        assert_eq!(screen[(column, row)].fg, crate::tui::SEPARATOR);
    }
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

    click_test::left_click(&mut app, &state, now, chat_pos);
    assert_eq!(app.accounts.focus, 2);
    assert_eq!(chat_calls.load(Ordering::SeqCst), 1);

    app.accounts.live.as_mut().unwrap().expire_cooldowns();
    click_test::left_click(&mut app, &state, now, chat_pos);
    for _ in 0..1000 {
        app.accounts.live.as_mut().unwrap().tick(now);
        if chat_calls.load(Ordering::SeqCst) == 2 {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(chat_calls.load(Ordering::SeqCst), 2);
    assert_eq!(claude_calls.load(Ordering::SeqCst), 2);

    app.accounts.live.as_mut().unwrap().expire_cooldowns();
    app.show_help = true;
    click_test::left_click(&mut app, &state, now, chat_pos);
    assert_eq!(app.accounts.focus, 2);
    assert_eq!(chat_calls.load(Ordering::SeqCst), 2);
    app.show_help = false;

    app.accounts.focus = 1;
    press(&mut app, KeyCode::Enter);
    assert!(app.accounts.confirming());
    click_test::left_click(&mut app, &state, now, chat_pos);
    assert_eq!(app.accounts.focus, 1);
}

#[test]
fn chat_focus_survives_roster_failure_and_reload() {
    let mut accounts = Accounts::new(true);
    accounts.load_roster_with(true, || Err(anyhow::anyhow!("unavailable")));
    accounts.down();
    assert_eq!(accounts.focus, 0);
    accounts.load_roster_with(false, || {
        Ok((
            vec!["default".into(), "backup".into()],
            Default::default(),
            "default".into(),
            false,
        ))
    });
    assert_eq!(accounts.focus, 2);
    accounts.load_roster_with(true, || {
        Ok((
            vec!["default".into()],
            Default::default(),
            "default".into(),
            false,
        ))
    });
    assert_eq!(accounts.focus, 1);
}
