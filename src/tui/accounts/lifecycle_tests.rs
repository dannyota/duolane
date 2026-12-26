use super::*;
use crate::claude_accounts::limits::UseStamp;
use crate::claude_accounts::live_usage::{LiveAccount, LiveClaudeUsage, LiveFailure, LiveWindow};
use crate::providers::codex::live_usage::{LiveChatGptFailure, LiveChatGptUsage};
use crate::tui::actions::Finished;
use crate::tui::{MonitorApp, UiSession};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant, SystemTime};

#[path = "lifecycle_lock_tests.rs"]
mod lock_tests;

#[path = "lifecycle_review_tests.rs"]
mod review_tests;

const WATCHDOG: Duration = crate::test_watchdog::TEST_WATCHDOG;

fn account(email: &str) -> LiveAccount {
    LiveAccount {
        email: email.into(),
        organization: "org".into(),
    }
}

fn claude_usage(now: SystemTime, used_percent: u8) -> LiveClaudeUsage {
    let seconds = now
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    LiveClaudeUsage {
        observed: jiff::Timestamp::from_second(seconds).unwrap(),
        five_hour: Some(LiveWindow {
            used_percent,
            resets_at: Some(jiff::Timestamp::from_second(seconds + 3600).unwrap()),
        }),
        seven_day: None,
    }
}

fn chat_usage(now: SystemTime) -> LiveChatGptUsage {
    LiveChatGptUsage {
        primary: None,
        secondary: None,
        observed_at: now,
        account_tag: "acct".into(),
    }
}

fn test_identities(names: &[&str]) -> BTreeMap<String, String> {
    names
        .iter()
        .map(|name| ((*name).to_owned(), format!("id-{name}")))
        .collect()
}

fn count_for(counts: &Arc<Mutex<HashMap<String, usize>>>, name: &str) -> usize {
    *counts.lock().unwrap().get(name).unwrap_or(&0)
}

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

fn settle_live(live: &mut live_usage::LiveUsage, now: SystemTime) {
    for _ in 0..25 {
        live.tick(now);
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn settle_accounts(accounts: &mut Accounts, now: SystemTime) {
    for _ in 0..25 {
        accounts.refresh_if_due_at(now);
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn in_memory_app(names: &[&str], selected: &str, live: live_usage::LiveUsage) -> MonitorApp {
    let mut accounts = Accounts::new(true);
    accounts.test_roster = quick::TestRoster::InMemory;
    accounts.names = names.iter().map(|name| (*name).to_owned()).collect();
    accounts.selected = selected.to_owned();
    accounts.identities = test_identities(names);
    accounts.identity_checked = Some(Instant::now() + Duration::from_secs(3600));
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

fn press_key(app: &mut MonitorApp, key: char) {
    let state = crate::monitor::mock_state().into();
    app.handle_key(
        KeyEvent::new(KeyCode::Char(key), KeyModifiers::NONE),
        &state,
    );
    app.accounts.identity_checked = Some(Instant::now() + Duration::from_secs(3600));
}

#[test]
fn per_source_due_times_are_independent_and_fire_after_five_minutes() {
    let t0 = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let claude_reads = Arc::new(Mutex::new(HashMap::<String, usize>::new()));
    let chat_reads = Arc::new(AtomicUsize::new(0));
    let reads_clone = claude_reads.clone();
    let chats_clone = chat_reads.clone();
    let mut live = live_usage::LiveUsage::new(
        |name, _| Ok(account(&format!("{name}@example.test"))),
        move |name, _, _| {
            *reads_clone
                .lock()
                .unwrap()
                .entry(name.to_owned())
                .or_default() += 1;
            Ok(claude_usage(t0, 20))
        },
        move |_| {
            chats_clone.fetch_add(1, Ordering::SeqCst);
            Ok(chat_usage(t0))
        },
    );
    let names = vec!["one".to_owned(), "two".to_owned()];
    let ids = test_identities(&["one", "two"]);

    live.open(&names, &ids, t0);
    wait_until(|| {
        live.tick(t0);
        count_for(&claude_reads, "one") == 1
            && count_for(&claude_reads, "two") == 1
            && chat_reads.load(Ordering::SeqCst) == 1
            && matches!(live.fresh("one", t0), live_usage::Row::Fresh(..))
            && matches!(live.fresh("two", t0), live_usage::Row::Fresh(..))
            && matches!(live.chatgpt_fresh(None, t0), live_usage::Row::Fresh(..))
    });

    live.expire_cooldowns();
    live.shift_next(Duration::from_secs(120));
    live.refresh_chat(t0);
    wait_until(|| {
        live.tick(t0);
        chat_reads.load(Ordering::SeqCst) == 2
            && matches!(live.chatgpt_fresh(None, t0), live_usage::Row::Fresh(..))
    });
    assert_eq!(count_for(&claude_reads, "one"), 1);
    assert_eq!(count_for(&claude_reads, "two"), 1);

    live.expire_cooldowns();
    live.shift_next(Duration::from_secs(178));
    settle_live(&mut live, t0);
    assert_eq!(count_for(&claude_reads, "one"), 1);
    assert_eq!(count_for(&claude_reads, "two"), 1);
    assert_eq!(chat_reads.load(Ordering::SeqCst), 2);

    live.shift_next(Duration::from_secs(3));
    wait_until(|| {
        live.tick(t0);
        count_for(&claude_reads, "one") == 2
            && count_for(&claude_reads, "two") == 2
            && matches!(live.fresh("one", t0), live_usage::Row::Fresh(..))
            && matches!(live.fresh("two", t0), live_usage::Row::Fresh(..))
    });
    settle_live(&mut live, t0);
    assert_eq!(chat_reads.load(Ordering::SeqCst), 2);

    live.expire_cooldowns();
    live.shift_next(Duration::from_secs(117));
    settle_live(&mut live, t0);
    assert_eq!(chat_reads.load(Ordering::SeqCst), 2);

    live.shift_next(Duration::from_secs(3));
    wait_until(|| {
        live.tick(t0);
        chat_reads.load(Ordering::SeqCst) == 3
            && matches!(live.chatgpt_fresh(None, t0), live_usage::Row::Fresh(..))
    });
    assert_eq!(count_for(&claude_reads, "one"), 2);
    assert_eq!(count_for(&claude_reads, "two"), 2);

    live.expire_cooldowns();
    live.shift_next(Duration::from_secs(30));
    live.set_overview_profile(Some("one"), &ids, t0);
    wait_until(|| {
        live.tick(t0);
        count_for(&claude_reads, "one") == 3
            && matches!(live.fresh("one", t0), live_usage::Row::Fresh(..))
    });
    assert_eq!(count_for(&claude_reads, "two"), 2);

    live.expire_cooldowns();
    live.shift_next(Duration::from_secs(147));
    settle_live(&mut live, t0);
    assert_eq!(count_for(&claude_reads, "one"), 3);
    assert_eq!(count_for(&claude_reads, "two"), 2);

    live.shift_next(Duration::from_secs(4));
    wait_until(|| {
        live.tick(t0);
        count_for(&claude_reads, "two") == 3
            && matches!(live.fresh("two", t0), live_usage::Row::Fresh(..))
    });
    settle_live(&mut live, t0);
    assert_eq!(count_for(&claude_reads, "one"), 3);

    live.expire_cooldowns();
    live.shift_next(Duration::from_secs(152));
    wait_until(|| {
        live.tick(t0);
        count_for(&claude_reads, "one") == 4
            && matches!(live.fresh("one", t0), live_usage::Row::Fresh(..))
    });
    assert_eq!(count_for(&claude_reads, "two"), 3);
    live.shutdown();
}

#[test]
fn monitor_start_and_ticks_refresh_only_active_view_sources() {
    let t0 = SystemTime::now();
    let claude_reads = Arc::new(Mutex::new(HashMap::<String, usize>::new()));
    let chat_reads = Arc::new(AtomicUsize::new(0));
    let reads_clone = claude_reads.clone();
    let chats_clone = chat_reads.clone();
    let live = live_usage::LiveUsage::new(
        |name, _| Ok(account(&format!("{name}@example.test"))),
        move |name, _, _| {
            *reads_clone
                .lock()
                .unwrap()
                .entry(name.to_owned())
                .or_default() += 1;
            Ok(claude_usage(SystemTime::now(), 15))
        },
        move |_| {
            chats_clone.fetch_add(1, Ordering::SeqCst);
            Ok(chat_usage(SystemTime::now()))
        },
    );
    let mut app = in_memory_app(&["default", "backup"], "default", live);

    app.accounts.enter();
    settle_accounts(&mut app.accounts, t0);
    assert_eq!(app.accounts.live_active_workers(), 0);
    assert_eq!(count_for(&claude_reads, "default"), 0);
    assert_eq!(count_for(&claude_reads, "backup"), 0);
    assert_eq!(chat_reads.load(Ordering::SeqCst), 0);

    app.after_frame_at(t0);
    wait_until(|| {
        app.accounts.refresh_if_due_at(t0);
        count_for(&claude_reads, "default") == 1
            && chat_reads.load(Ordering::SeqCst) == 1
            && matches!(
                app.accounts.live.as_ref().unwrap().fresh("default", t0),
                live_usage::Row::Fresh(..)
            )
            && matches!(
                app.accounts.live.as_ref().unwrap().chatgpt_fresh(None, t0),
                live_usage::Row::Fresh(..)
            )
    });
    assert_eq!(count_for(&claude_reads, "backup"), 0);

    app.after_frame_at(t0 + Duration::from_secs(1));
    settle_accounts(&mut app.accounts, t0 + Duration::from_secs(1));
    assert_eq!(count_for(&claude_reads, "default"), 1);
    assert_eq!(chat_reads.load(Ordering::SeqCst), 1);

    app.accounts.live.as_mut().unwrap().expire_cooldowns();
    app.accounts
        .live
        .as_mut()
        .unwrap()
        .shift_next(Duration::from_secs(298));
    settle_accounts(&mut app.accounts, t0);
    assert_eq!(count_for(&claude_reads, "default"), 1);
    assert_eq!(count_for(&claude_reads, "backup"), 0);
    assert_eq!(chat_reads.load(Ordering::SeqCst), 1);

    app.accounts
        .live
        .as_mut()
        .unwrap()
        .shift_next(Duration::from_secs(3));
    wait_until(|| {
        app.accounts.refresh_if_due_at(t0);
        count_for(&claude_reads, "default") == 2
            && chat_reads.load(Ordering::SeqCst) == 2
            && matches!(
                app.accounts.live.as_ref().unwrap().fresh("default", t0),
                live_usage::Row::Fresh(..)
            )
            && matches!(
                app.accounts.live.as_ref().unwrap().chatgpt_fresh(None, t0),
                live_usage::Row::Fresh(..)
            )
    });
    assert_eq!(count_for(&claude_reads, "backup"), 0);

    press_key(&mut app, 'r');
    settle_accounts(&mut app.accounts, t0);
    assert_eq!(count_for(&claude_reads, "default"), 2);
    assert_eq!(chat_reads.load(Ordering::SeqCst), 2);

    app.accounts.live.as_mut().unwrap().expire_cooldowns();
    press_key(&mut app, 'r');
    wait_until(|| {
        let now = SystemTime::now();
        app.accounts.refresh_if_due_at(now);
        count_for(&claude_reads, "default") == 3
            && chat_reads.load(Ordering::SeqCst) == 3
            && matches!(
                app.accounts.live.as_ref().unwrap().fresh("default", now),
                live_usage::Row::Fresh(..)
            )
            && matches!(
                app.accounts.live.as_ref().unwrap().chatgpt_fresh(None, now),
                live_usage::Row::Fresh(..)
            )
    });
    assert_eq!(count_for(&claude_reads, "backup"), 0);

    app.accounts.live.as_mut().unwrap().expire_cooldowns();
    let t_open = SystemTime::now();
    app.usage_open = true;
    app.accounts
        .live
        .as_mut()
        .unwrap()
        .open(&app.accounts.names, &app.accounts.identities, t_open);
    wait_until(|| {
        app.accounts.refresh_if_due_at(t_open);
        count_for(&claude_reads, "default") == 4
            && count_for(&claude_reads, "backup") == 1
            && chat_reads.load(Ordering::SeqCst) == 4
            && matches!(
                app.accounts.live.as_ref().unwrap().fresh("default", t_open),
                live_usage::Row::Fresh(..)
            )
            && matches!(
                app.accounts.live.as_ref().unwrap().fresh("backup", t_open),
                live_usage::Row::Fresh(..)
            )
            && matches!(
                app.accounts
                    .live
                    .as_ref()
                    .unwrap()
                    .chatgpt_fresh(None, t_open),
                live_usage::Row::Fresh(..)
            )
    });

    app.accounts.live.as_mut().unwrap().expire_cooldowns();
    app.accounts
        .live
        .as_mut()
        .unwrap()
        .shift_next(Duration::from_secs(100));
    app.accounts.live.as_mut().unwrap().refresh_overview(
        Some("default"),
        &app.accounts.identities,
        t_open,
    );
    wait_until(|| {
        app.accounts.refresh_if_due_at(t_open);
        count_for(&claude_reads, "default") == 5
            && chat_reads.load(Ordering::SeqCst) == 5
            && matches!(
                app.accounts.live.as_ref().unwrap().fresh("default", t_open),
                live_usage::Row::Fresh(..)
            )
            && matches!(
                app.accounts
                    .live
                    .as_ref()
                    .unwrap()
                    .chatgpt_fresh(None, t_open),
                live_usage::Row::Fresh(..)
            )
    });

    app.accounts.live.as_mut().unwrap().expire_cooldowns();
    app.accounts
        .live
        .as_mut()
        .unwrap()
        .shift_next(Duration::from_secs(198));
    settle_accounts(&mut app.accounts, t_open);
    assert_eq!(count_for(&claude_reads, "backup"), 1);

    app.accounts
        .live
        .as_mut()
        .unwrap()
        .shift_next(Duration::from_secs(3));
    wait_until(|| {
        app.accounts.refresh_if_due_at(t_open);
        count_for(&claude_reads, "backup") == 2
            && matches!(
                app.accounts.live.as_ref().unwrap().fresh("backup", t_open),
                live_usage::Row::Fresh(..)
            )
    });
    settle_accounts(&mut app.accounts, t_open);
    assert_eq!(count_for(&claude_reads, "default"), 5);
    assert_eq!(chat_reads.load(Ordering::SeqCst), 5);
    app.accounts.shutdown();
}

#[test]
fn summary_profile_change_refreshes_new_profile_and_respects_floor() {
    let t0 = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let claude_reads = Arc::new(Mutex::new(HashMap::<String, usize>::new()));
    let chat_reads = Arc::new(AtomicUsize::new(0));
    let reads_clone = claude_reads.clone();
    let chats_clone = chat_reads.clone();
    let live = live_usage::LiveUsage::new(
        |name, _| Ok(account(&format!("{name}@example.test"))),
        move |name, _, _| {
            *reads_clone
                .lock()
                .unwrap()
                .entry(name.to_owned())
                .or_default() += 1;
            Ok(claude_usage(t0, 22))
        },
        move |_| {
            chats_clone.fetch_add(1, Ordering::SeqCst);
            Ok(chat_usage(t0))
        },
    );
    let mut app = in_memory_app(&["default", "work"], "default", live);

    app.after_frame_at(t0);
    wait_until(|| {
        app.accounts.refresh_if_due_at(t0);
        count_for(&claude_reads, "default") == 1 && chat_reads.load(Ordering::SeqCst) == 1
    });
    assert_eq!(count_for(&claude_reads, "work"), 0);

    app.accounts
        .used
        .insert("work".into(), UseStamp { at: 100, seq: 1 });
    assert_eq!(app.accounts.summary_profile().as_deref(), Some("work"));
    let t5 = t0 + Duration::from_secs(5);
    wait_until(|| {
        app.accounts.refresh_if_due_at(t5);
        count_for(&claude_reads, "work") == 1
            && matches!(
                app.accounts.live.as_ref().unwrap().fresh("work", t5),
                live_usage::Row::Fresh(..)
            )
    });
    assert_eq!(count_for(&claude_reads, "default"), 1);
    assert_eq!(chat_reads.load(Ordering::SeqCst), 1);

    app.accounts
        .used
        .insert("default".into(), UseStamp { at: 105, seq: 2 });
    settle_accounts(&mut app.accounts, t0 + Duration::from_secs(10));
    assert_eq!(count_for(&claude_reads, "default"), 1);

    app.accounts
        .used
        .insert("work".into(), UseStamp { at: 110, seq: 3 });
    settle_accounts(&mut app.accounts, t0 + Duration::from_secs(15));
    assert_eq!(count_for(&claude_reads, "work"), 1);

    app.accounts.live.as_mut().unwrap().expire_cooldowns();
    app.accounts
        .used
        .insert("default".into(), UseStamp { at: 140, seq: 4 });
    let t40 = t0 + Duration::from_secs(40);
    wait_until(|| {
        app.accounts.refresh_if_due_at(t40);
        count_for(&claude_reads, "default") == 2
    });
    assert_eq!(count_for(&claude_reads, "work"), 1);
    app.accounts.shutdown();
}

#[test]
fn closing_usage_cancels_non_card_and_keeps_card_and_chatgpt() {
    let t0 = SystemTime::now();
    let backup_started = Arc::new(AtomicBool::new(false));
    let card_started = Arc::new(AtomicBool::new(false));
    let chat_started = Arc::new(AtomicBool::new(false));
    let card_release = Arc::new(AtomicBool::new(false));
    let chat_release = Arc::new(AtomicBool::new(false));
    let card_cancelled = Arc::new(AtomicBool::new(false));
    let chat_cancelled = Arc::new(AtomicBool::new(false));
    let (reaped_tx, reaped_rx) = mpsc::channel();
    let reaped_tx = Arc::new(Mutex::new(reaped_tx));

    let (b_start, c_start, g_start) = (
        backup_started.clone(),
        card_started.clone(),
        chat_started.clone(),
    );
    let (c_rel, g_rel, c_can, g_can) = (
        card_release.clone(),
        chat_release.clone(),
        card_cancelled.clone(),
        chat_cancelled.clone(),
    );
    let live = live_usage::LiveUsage::new(
        |name, _| Ok(account(&format!("{name}@example.test"))),
        move |name, _, cancel| {
            if name == "backup" {
                let mut child = std::process::Command::new("/bin/sleep")
                    .arg("10")
                    .env_clear()
                    .spawn()
                    .unwrap();
                b_start.store(true, Ordering::SeqCst);
                while !cancel.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(2));
                }
                child.kill().unwrap();
                let _ = reaped_tx.lock().unwrap().send(child.wait().unwrap());
                Ok(claude_usage(t0, 99))
            } else {
                c_start.store(true, Ordering::SeqCst);
                while !c_rel.load(Ordering::SeqCst) && !cancel.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(2));
                }
                if cancel.load(Ordering::SeqCst) {
                    c_can.store(true, Ordering::SeqCst);
                }
                Ok(claude_usage(t0, 33))
            }
        },
        move |mut cancel| {
            g_start.store(true, Ordering::SeqCst);
            while !g_rel.load(Ordering::SeqCst) {
                if *cancel.borrow_and_update() || cancel.has_changed().is_err() {
                    g_can.store(true, Ordering::SeqCst);
                    return Err(LiveChatGptFailure::TimedOut.into());
                }
                std::thread::sleep(Duration::from_millis(2));
            }
            Ok(chat_usage(t0))
        },
    );
    let mut app = in_memory_app(&["default", "backup"], "default", live);
    app.after_frame_at(t0);
    app.usage_open = true;
    app.accounts.open();

    wait_until(|| {
        app.accounts.refresh_if_due_at(t0);
        backup_started.load(Ordering::SeqCst)
            && card_started.load(Ordering::SeqCst)
            && chat_started.load(Ordering::SeqCst)
    });

    app.usage_open = false;
    app.accounts.close();

    assert!(
        reaped_rx
            .recv_timeout(crate::test_watchdog::TEST_WATCHDOG)
            .is_ok()
    );
    assert!(!card_cancelled.load(Ordering::SeqCst));
    assert!(!chat_cancelled.load(Ordering::SeqCst));

    card_release.store(true, Ordering::SeqCst);
    chat_release.store(true, Ordering::SeqCst);
    wait_until(|| {
        app.accounts.refresh_if_due_at(t0);
        matches!(
            app.accounts.live.as_ref().unwrap().fresh("default", t0),
            live_usage::Row::Fresh(..)
        ) && matches!(
            app.accounts.live.as_ref().unwrap().chatgpt_fresh(None, t0),
            live_usage::Row::Fresh(..)
        )
    });
    assert!(matches!(
        app.accounts.live.as_ref().unwrap().fresh("backup", t0),
        live_usage::Row::Unknown
    ));
    app.accounts.shutdown();
}

#[test]
fn closing_usage_keeps_shared_account_attempt_for_card() {
    let t0 = SystemTime::now();
    let release = Arc::new(AtomicBool::new(false));
    let backup_reading = Arc::new(AtomicBool::new(false));
    let cancelled_read = Arc::new(AtomicBool::new(false));
    let default_checked = Arc::new(AtomicBool::new(false));
    let (wait_read, seen_check) = (backup_reading.clone(), default_checked.clone());
    let (gate, seen_read, saw_cancel) = (
        release.clone(),
        backup_reading.clone(),
        cancelled_read.clone(),
    );
    let live = live_usage::LiveUsage::new(
        move |name, cancel| {
            if name == "default" {
                while !wait_read.load(Ordering::SeqCst) && !cancel.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(2));
                }
                seen_check.store(true, Ordering::SeqCst);
            }
            Ok(account("shared@example.test"))
        },
        move |name, _, cancel| {
            assert_eq!(name, "backup");
            seen_read.store(true, Ordering::SeqCst);
            while !gate.load(Ordering::SeqCst) && !cancel.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(2));
            }
            if cancel.load(Ordering::SeqCst) {
                saw_cancel.store(true, Ordering::SeqCst);
                Err(LiveFailure::NotAvailable)
            } else {
                Ok(claude_usage(t0, 41))
            }
        },
        |_| Err(LiveChatGptFailure::NotConfigured.into()),
    );
    let mut app = in_memory_app(&["backup", "default"], "default", live);
    app.usage_open = true;
    app.accounts.open();
    wait_until(|| {
        app.accounts.refresh_if_due_at(t0);
        backup_reading.load(Ordering::SeqCst) && default_checked.load(Ordering::SeqCst)
    });
    settle_accounts(&mut app.accounts, t0);
    app.usage_open = false;
    app.accounts.close();
    assert!(!cancelled_read.load(Ordering::SeqCst));
    release.store(true, Ordering::SeqCst);
    wait_until(|| {
        app.accounts.refresh_if_due_at(t0);
        matches!(
            app.accounts.live.as_ref().unwrap().fresh("default", t0),
            live_usage::Row::Fresh(..)
        )
    });
    assert!(!cancelled_read.load(Ordering::SeqCst));
    app.accounts.shutdown();
}
