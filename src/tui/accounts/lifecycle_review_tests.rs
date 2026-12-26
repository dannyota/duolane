use super::*;
use crate::account_store::store;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

#[test]
fn login_handoff_within_cooldown_refreshes_and_reconcile_clears_signed_out() {
    let t0 = SystemTime::now();
    let backup_mode = Arc::new(Mutex::new(None::<String>));
    let backup_reads = Arc::new(AtomicUsize::new(0));
    let mode_check = backup_mode.clone();
    let reads_clone = backup_reads.clone();
    let live = live_usage::LiveUsage::new(
        move |name, _| {
            if name == "backup" {
                match mode_check.lock().unwrap().clone() {
                    Some(email) => Ok(account(&email)),
                    None => Err(LiveFailure::SignedOut),
                }
            } else {
                Ok(account("default@example.test"))
            }
        },
        move |name, _, _| {
            if name == "backup" {
                let count = reads_clone.fetch_add(1, Ordering::SeqCst) + 1;
                Ok(claude_usage(SystemTime::now(), (count as u8) * 10))
            } else {
                Ok(claude_usage(SystemTime::now(), 5))
            }
        },
        |_| Err(LiveChatGptFailure::NotConfigured.into()),
    );
    let mut app = in_memory_app(&["default", "backup"], "default", live);
    app.usage_open = true;
    app.accounts.open();
    wait_until(|| {
        app.accounts.refresh_if_due_at(t0);
        matches!(
            app.accounts.live.as_ref().unwrap().fresh("backup", t0),
            live_usage::Row::Failed(LiveFailure::SignedOut)
        )
    });
    assert_eq!(backup_reads.load(Ordering::SeqCst), 0);

    *backup_mode.lock().unwrap() = Some("signed-in@example.test".into());
    app.accounts.focus = 1;
    app.accounts.read_details();
    app.accounts.action_key('l');
    crate::tui::tests::draw(80, 24, |frame| {
        app.accounts.render_action(frame, frame.area());
    });
    app.accounts.confirm_action_with(
        Some((vec!["default".into(), "backup".into()], "default".into())),
        |_, _| panic!("login is a handoff"),
    );
    app.accounts
        .run_handoff_with(|_, _| {
            Ok(Finished {
                ok: true,
                warned: false,
                summary: "signed in".into(),
            })
        })
        .unwrap();
    wait_until(|| {
        app.accounts.refresh_if_due_at(SystemTime::now());
        matches!(
            app.accounts
                .live
                .as_ref()
                .unwrap()
                .fresh("backup", SystemTime::now()),
            live_usage::Row::Fresh(_, ref acct, _) if acct.email == "signed-in@example.test"
        )
    });
    assert_eq!(backup_reads.load(Ordering::SeqCst), 1);

    app.accounts.live.as_mut().unwrap().expire_cooldowns();
    app.accounts
        .live
        .as_mut()
        .unwrap()
        .shift_next(Duration::from_secs(300));
    wait_until(|| {
        let now = SystemTime::now();
        app.accounts.refresh_if_due_at(now);
        backup_reads.load(Ordering::SeqCst) == 2
            && matches!(
                app.accounts.live.as_ref().unwrap().fresh("backup", now),
                live_usage::Row::Fresh(..)
            )
    });

    *backup_mode.lock().unwrap() = Some("replaced@example.test".into());
    app.accounts.focus = 1;
    app.accounts.read_details();
    app.accounts.action_key('l');
    crate::tui::tests::draw(80, 24, |frame| {
        app.accounts.render_action(frame, frame.area());
    });
    app.accounts.confirm_action_with(
        Some((vec!["default".into(), "backup".into()], "default".into())),
        |_, _| panic!("login is a handoff"),
    );
    app.accounts
        .run_handoff_with(|_, _| {
            Ok(Finished {
                ok: true,
                warned: false,
                summary: "signed in again".into(),
            })
        })
        .unwrap();
    wait_until(|| {
        app.accounts.refresh_if_due_at(SystemTime::now());
        matches!(
            app.accounts
                .live
                .as_ref()
                .unwrap()
                .fresh("backup", SystemTime::now()),
            live_usage::Row::Fresh(_, ref acct, _) if acct.email == "replaced@example.test"
        )
    });
    assert_eq!(backup_reads.load(Ordering::SeqCst), 3);

    *backup_mode.lock().unwrap() = None;
    app.accounts.live.as_mut().unwrap().expire_cooldowns();
    app.accounts.live.as_mut().unwrap().refresh(
        &app.accounts.names,
        &app.accounts.identities,
        SystemTime::now(),
    );
    wait_until(|| {
        app.accounts.refresh_if_due_at(SystemTime::now());
        matches!(
            app.accounts
                .live
                .as_ref()
                .unwrap()
                .fresh("backup", SystemTime::now()),
            live_usage::Row::Failed(LiveFailure::SignedOut)
        )
    });
    let newer = crate::tui::account_details::next_sequence();
    app.accounts.live.as_mut().unwrap().reconcile_account(
        "backup",
        Some(&account("external@example.test")),
        newer,
    );
    assert!(matches!(
        app.accounts
            .live
            .as_ref()
            .unwrap()
            .fresh("backup", SystemTime::now()),
        live_usage::Row::Unknown
    ));
    app.accounts.shutdown();
}

#[test]
fn only_a_finished_claude_sign_in_is_asked_at_once() {
    let now = SystemTime::now();
    let checks = Arc::new(AtomicUsize::new(0));
    let count = checks.clone();
    let live = live_usage::LiveUsage::new(
        move |name, _| {
            if name == "backup" {
                count.fetch_add(1, Ordering::SeqCst);
                return Err(LiveFailure::SignedOut);
            }
            Ok(account("default@example.test"))
        },
        move |_, _, _| Ok(claude_usage(now, 5)),
        |_| Err(LiveChatGptFailure::NotConfigured.into()),
    );
    let mut app = in_memory_app(&["default", "backup"], "default", live);
    app.usage_open = true;
    app.accounts.open();
    settle_accounts(&mut app.accounts, now);
    for (ok, wanted) in [(false, 1), (true, 2)] {
        app.accounts.focus = 1;
        app.accounts.read_details();
        app.accounts.action_key('l');
        crate::tui::tests::draw(80, 24, |frame| {
            app.accounts.render_action(frame, frame.area());
        });
        app.accounts.confirm_action_with(
            Some((vec!["default".into(), "backup".into()], "default".into())),
            |_, _| panic!("login is a handoff"),
        );
        let finished = Finished {
            ok,
            warned: false,
            summary: "toy result".into(),
        };
        app.accounts.run_handoff_with(|_, _| Ok(finished)).unwrap();
        settle_accounts(&mut app.accounts, now);
        assert_eq!(checks.load(Ordering::SeqCst), wanted);
    }
    app.accounts.shutdown();
}

#[test]
fn monotonic_due_ignores_wall_clock_steps_and_pauses_during_handoff() {
    let t0 = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let claude_reads = Arc::new(AtomicUsize::new(0));
    let chat_reads = Arc::new(AtomicUsize::new(0));
    let (reads_clone, chats_clone) = (claude_reads.clone(), chat_reads.clone());
    let mut live = live_usage::LiveUsage::new(
        |_, _| Ok(account("default@example.test")),
        move |_, _, _| {
            reads_clone.fetch_add(1, Ordering::SeqCst);
            Ok(claude_usage(t0, 15))
        },
        move |_| {
            chats_clone.fetch_add(1, Ordering::SeqCst);
            Ok(chat_usage(t0))
        },
    );
    let ids = test_identities(&["default"]);

    live.start_overview(Some("default"), &ids, t0);
    wait_until(|| {
        live.tick(t0);
        claude_reads.load(Ordering::SeqCst) == 1
            && chat_reads.load(Ordering::SeqCst) == 1
            && matches!(live.fresh("default", t0), live_usage::Row::Fresh(..))
            && matches!(live.chatgpt_fresh(None, t0), live_usage::Row::Fresh(..))
    });

    live.expire_cooldowns();
    settle_live(&mut live, t0 + Duration::from_secs(3600));
    assert_eq!(claude_reads.load(Ordering::SeqCst), 1);
    assert_eq!(chat_reads.load(Ordering::SeqCst), 1);

    live.shift_next(Duration::from_secs(300));
    let backwards = t0 - Duration::from_secs(3600);
    wait_until(|| {
        live.tick(backwards);
        claude_reads.load(Ordering::SeqCst) == 2
            && chat_reads.load(Ordering::SeqCst) == 2
            && matches!(live.fresh("default", t0), live_usage::Row::Fresh(..))
            && matches!(live.chatgpt_fresh(None, t0), live_usage::Row::Fresh(..))
    });

    live.pause();
    live.shift_paused_at(Duration::from_secs(20));
    live.resume(Some("default"), &[], &ids, t0);
    settle_live(&mut live, t0);
    assert_eq!(claude_reads.load(Ordering::SeqCst), 2);
    assert_eq!(chat_reads.load(Ordering::SeqCst), 2);

    live.expire_cooldowns();
    live.shift_next(Duration::from_secs(300));
    settle_live(&mut live, t0);
    assert_eq!(claude_reads.load(Ordering::SeqCst), 2);
    assert_eq!(chat_reads.load(Ordering::SeqCst), 2);

    live.shift_next(Duration::from_secs(18));
    settle_live(&mut live, t0);
    assert_eq!(claude_reads.load(Ordering::SeqCst), 2);
    assert_eq!(chat_reads.load(Ordering::SeqCst), 2);

    live.shift_next(Duration::from_secs(3));
    wait_until(|| {
        live.tick(t0);
        claude_reads.load(Ordering::SeqCst) == 3
            && chat_reads.load(Ordering::SeqCst) == 3
            && matches!(live.fresh("default", t0), live_usage::Row::Fresh(..))
            && matches!(live.chatgpt_fresh(None, t0), live_usage::Row::Fresh(..))
    });
    live.shutdown();
}

#[test]
fn opening_usage_after_five_seconds_during_an_overview_check_forces_new_read() {
    let t0 = SystemTime::now();
    let reads = Arc::new(AtomicUsize::new(0));
    let two_checking = Arc::new(AtomicBool::new(false));
    let release_two = Arc::new(AtomicBool::new(false));
    let (reads_clone, seen_two, gate_two) =
        (reads.clone(), two_checking.clone(), release_two.clone());
    let mut live = live_usage::LiveUsage::new(
        move |name, cancel| {
            if name == "two" {
                seen_two.store(true, Ordering::SeqCst);
                while !gate_two.load(Ordering::SeqCst) && !cancel.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(2));
                }
            }
            Ok(account("shared@example.test"))
        },
        move |_, _, _| {
            let count = reads_clone.fetch_add(1, Ordering::SeqCst) + 1;
            Ok(claude_usage(t0, (count as u8) * 10))
        },
        |_| Err(LiveChatGptFailure::NotConfigured.into()),
    );
    let ids = test_identities(&["one", "two"]);

    live.start_overview(Some("one"), &ids, t0);
    wait_until(|| {
        live.tick(t0);
        reads.load(Ordering::SeqCst) == 1
            && matches!(live.fresh("one", t0), live_usage::Row::Fresh(..))
    });

    live.set_overview_profile(Some("two"), &ids, t0 + Duration::from_secs(5));
    wait_until(|| {
        live.tick(t0 + Duration::from_secs(5));
        two_checking.load(Ordering::SeqCst)
    });

    live.age_asks(Duration::from_secs(6));
    live.open(&["two".into()], &ids, t0 + Duration::from_secs(6));
    release_two.store(true, Ordering::SeqCst);
    wait_until(|| {
        live.tick(t0 + Duration::from_secs(6));
        reads.load(Ordering::SeqCst) == 2
            && matches!(live.fresh("two", t0), live_usage::Row::Fresh(..))
    });
    let live_usage::Row::Fresh(usage, ..) = live.fresh("two", t0) else {
        panic!("expected fresh usage for two");
    };
    assert_eq!(usage.five_hour.unwrap().used_percent, 20);
    live.shutdown();
}

fn create_ready_profile(config: &Path, name: &str) {
    let _selector = store::checked_dir(&config.join("claude-accounts"), true)
        .unwrap()
        .unwrap();
    let profile = store::checked_dir(&config.join("claude-accounts").join(name), true)
        .unwrap()
        .unwrap();
    store::private_replace(&profile, ".duolane-ready", b"ready\n").unwrap();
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

#[test]
#[ignore]
fn deleted_profile_overview_probe() {
    let Some(dir) = std::env::var_os("TEST_DELETED_OVERVIEW_ROOT") else {
        return;
    };
    let root = PathBuf::from(dir);
    let config = root.join("config");
    unsafe {
        std::env::set_var("HOME", &root);
        std::env::set_var("DUOLANE_CONFIG_DIR", &config);
    }
    let t0 = SystemTime::now();
    create_ready_profile(&config, "work");
    write_selected(&config, "default");
    crate::claude_accounts::limits::record(
        Some("gone"),
        http::StatusCode::OK,
        &http::HeaderMap::new(),
    );

    let mut accounts = Accounts::new(true);
    accounts.details.use_real_runner();
    accounts.live = Some(live_usage::LiveUsage::new(
        |_, _| Err(LiveFailure::NotAvailable),
        |_, _, _| Err(LiveFailure::NotAvailable),
        |_| Err(LiveChatGptFailure::NotConfigured.into()),
    ));
    let mut app = MonitorApp {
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
    };
    app.accounts.enter();
    app.after_frame_at(t0);
    wait_until(|| {
        app.accounts.refresh_if_due_at(t0);
        !app.accounts.details.checking() && read_calls(&root) == vec!["default"]
    });

    let _ = std::fs::remove_file(root.join("calls.log"));
    app.accounts.expire_overview_details_cooldown();
    settle_accounts(&mut app.accounts, t0 + Duration::from_secs(35));
    assert!(read_calls(&root).is_empty());

    crate::claude_accounts::limits::record(
        Some("gone"),
        http::StatusCode::OK,
        &http::HeaderMap::new(),
    );
    app.accounts.expire_overview_details_cooldown();
    settle_accounts(&mut app.accounts, t0 + Duration::from_secs(70));
    assert!(read_calls(&root).is_empty());

    app.accounts.expire_overview_details_cooldown();
    settle_accounts(&mut app.accounts, t0 + Duration::from_secs(105));
    assert!(read_calls(&root).is_empty());

    write_selected(&config, "work");
    press_key(&mut app, 'r');
    wait_until(|| {
        app.accounts
            .refresh_if_due_at(t0 + Duration::from_secs(110));
        !app.accounts.details.checking() && read_calls(&root) == vec!["work"]
    });
    assert_eq!(app.accounts.selected, "work");

    write_selected(&config, "default");
    std::fs::remove_dir_all(config.join("claude-accounts/work")).unwrap();
    let _ = std::fs::remove_file(root.join("calls.log"));
    app.accounts.identity_checked = Some(Instant::now() - Duration::from_secs(5));
    app.accounts.expire_overview_details_cooldown();
    wait_until(|| {
        app.accounts
            .refresh_if_due_at(t0 + Duration::from_secs(145));
        app.accounts.selected == "default" && !app.accounts.names.iter().any(|name| name == "work")
    });
    assert!(read_calls(&root).is_empty());

    app.accounts.expire_overview_details_cooldown();
    settle_accounts(&mut app.accounts, t0 + Duration::from_secs(180));
    assert!(read_calls(&root).is_empty());
    app.accounts.shutdown();
}

#[test]
fn deleted_profile_in_used_stops_polling_and_deleted_card_reloads_roster() {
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
        "#!/bin/sh\nif [ \"$1\" = auth ] && [ \"$2\" = status ]; then\n  if [ -z \"$CLAUDE_CONFIG_DIR\" ]; then\n    profile=default\n  else\n    profile=$(/usr/bin/basename \"$CLAUDE_CONFIG_DIR\")\n  fi\n  printf '%s\\n' \"$profile\" >> '{root_str}/calls.log'\n  printf '{{\"loggedIn\":true,\"email\":\"%s@example.test\",\"orgId\":\"org\"}}' \"$profile\"\n  exit 0\nfi\nexit 1\n"
    );
    std::fs::write(&fake, script).unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o700)).unwrap();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .env_clear()
        .env("HOME", root.path())
        .env("PATH", &bin)
        .env("TEST_FAKE_CLAUDE_DIR", &bin)
        .env("TEST_DELETED_OVERVIEW_ROOT", root.path())
        .args([
            "--exact",
            "--ignored",
            "tui::accounts::lifecycle_tests::review_tests::deleted_profile_overview_probe",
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
