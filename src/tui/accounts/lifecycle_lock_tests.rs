use super::*;
use crate::account_store::store;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

fn make_store_profile(root: &Path, name: &str) -> std::fs::File {
    let selector_path = root.join("claude-accounts");
    let selector = store::checked_dir(&selector_path, true).unwrap().unwrap();
    let profile = store::checked_dir(&selector_path.join(name), true)
        .unwrap()
        .unwrap();
    store::private_replace(&profile, ".duolane-ready", b"ready\n").unwrap();
    selector
}

fn live_launch(state: &Path, id: &str, profile: &str, session: &str) -> std::fs::File {
    let launches = state.join("launches");
    let dir = launches.join(id);
    std::fs::create_dir_all(&dir).unwrap();
    for path in [&launches, &dir] {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    for (name, text) in [
        ("session", session),
        ("profile", profile),
        ("liveness.lock", ""),
    ] {
        let path = dir.join(name);
        std::fs::write(&path, text).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    let lock = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(dir.join("liveness.lock"))
        .unwrap();
    rustix::fs::flock(&lock, rustix::fs::FlockOperation::NonBlockingLockExclusive).unwrap();
    lock
}

fn start_locked_backup_app(
    selector_path: std::path::PathBuf,
    backup_locked: Arc<AtomicBool>,
    backup_reaped: Arc<AtomicBool>,
    work_cancelled: Arc<AtomicBool>,
    work_release: Arc<AtomicBool>,
) -> MonitorApp {
    let live = live_usage::LiveUsage::new(
        |name, _| Ok(account(&format!("{name}@example.test"))),
        move |name, _, cancel| {
            if name == "backup" {
                let selector = store::checked_dir(&selector_path, false).unwrap().unwrap();
                let shared = store::lock_profile_for_test(&selector, "backup", true).unwrap();
                let mut child = std::process::Command::new("/bin/sleep")
                    .arg("10")
                    .env_clear()
                    .spawn()
                    .unwrap();
                backup_locked.store(true, Ordering::SeqCst);
                while !cancel.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(2));
                }
                child.kill().unwrap();
                let _ = child.wait();
                drop(shared);
                backup_reaped.store(true, Ordering::SeqCst);
                Err(LiveFailure::NotAvailable)
            } else if name == "work" {
                while !work_release.load(Ordering::SeqCst) && !cancel.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(2));
                }
                if cancel.load(Ordering::SeqCst) {
                    work_cancelled.store(true, Ordering::SeqCst);
                }
                Ok(claude_usage(SystemTime::now(), 10))
            } else {
                Ok(claude_usage(SystemTime::now(), 5))
            }
        },
        |_| Err(LiveChatGptFailure::NotConfigured.into()),
    );
    let mut app = in_memory_app(&["default", "backup", "work"], "default", live);
    app.usage_open = true;
    app.accounts.open();
    app
}

#[test]
fn account_action_and_session_switch_join_running_usage_before_locking() {
    let root = tempfile::tempdir().unwrap();
    let selector = make_store_profile(root.path(), "backup");
    let selector_path = root.path().join("claude-accounts");

    let backup_locked = Arc::new(AtomicBool::new(false));
    let backup_reaped = Arc::new(AtomicBool::new(false));
    let work_cancelled = Arc::new(AtomicBool::new(false));
    let work_release = Arc::new(AtomicBool::new(false));
    let mut app = start_locked_backup_app(
        selector_path.clone(),
        backup_locked.clone(),
        backup_reaped.clone(),
        work_cancelled.clone(),
        work_release.clone(),
    );
    wait_until(|| {
        app.accounts.refresh_if_due();
        backup_locked.load(Ordering::SeqCst)
    });
    assert!(store::lock_profile_for_test(&selector, "backup", false).is_err());

    app.accounts.focus = 1;
    app.accounts.read_details();
    app.accounts.action_key('d');
    crate::tui::tests::draw(80, 24, |frame| {
        app.accounts.render_action(frame, frame.area());
    });
    let acquired = Arc::new(AtomicBool::new(false));
    let acquired_capture = acquired.clone();
    let selector_capture = selector_path.clone();
    app.accounts.confirm_action_with(
        Some((
            vec!["default".into(), "backup".into(), "work".into()],
            "default".into(),
        )),
        move |_, _| {
            let dir = store::checked_dir(&selector_capture, false)
                .unwrap()
                .unwrap();
            let exclusive = store::lock_profile_for_test(&dir, "backup", false);
            acquired_capture.store(exclusive.is_ok(), Ordering::SeqCst);
            Finished {
                ok: true,
                warned: false,
                summary: "removed".into(),
            }
        },
    );
    assert!(backup_reaped.load(Ordering::SeqCst));
    wait_until(|| {
        app.accounts.poll_action();
        !app.accounts.controls.busy()
    });
    assert!(acquired.load(Ordering::SeqCst));
    assert!(!work_cancelled.load(Ordering::SeqCst));
    work_release.store(true, Ordering::SeqCst);
    app.accounts.shutdown();

    let backup_locked = Arc::new(AtomicBool::new(false));
    let backup_reaped = Arc::new(AtomicBool::new(false));
    let work_cancelled = Arc::new(AtomicBool::new(false));
    let work_release = Arc::new(AtomicBool::new(true));
    let mut app = start_locked_backup_app(
        selector_path.clone(),
        backup_locked.clone(),
        backup_reaped.clone(),
        work_cancelled.clone(),
        work_release.clone(),
    );
    wait_until(|| {
        app.accounts.refresh_if_due();
        backup_locked.load(Ordering::SeqCst)
    });
    assert!(store::lock_profile_for_test(&selector, "backup", false).is_err());
    app.accounts.focus = 1;
    app.accounts.read_details();
    app.accounts.action_key('l');
    crate::tui::tests::draw(80, 24, |frame| {
        app.accounts.render_action(frame, frame.area());
    });
    app.accounts.confirm_action_with(
        Some((
            vec!["default".into(), "backup".into(), "work".into()],
            "default".into(),
        )),
        |_, _| panic!("login is a handoff"),
    );
    assert!(backup_reaped.load(Ordering::SeqCst));
    assert!(store::lock_profile_for_test(&selector, "backup", false).is_ok());
    app.accounts.shutdown();

    let state_dir = root.path().join("state");
    std::fs::create_dir(&state_dir).unwrap();
    std::fs::set_permissions(&state_dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    let _launch_lock = live_launch(
        &state_dir,
        "0123456789abcdef0123456789abcdef",
        "default",
        "550e8400-e29b-41d4-a716-446655440000",
    );
    let backup_locked = Arc::new(AtomicBool::new(false));
    let backup_reaped = Arc::new(AtomicBool::new(false));
    let work_cancelled = Arc::new(AtomicBool::new(false));
    let work_release = Arc::new(AtomicBool::new(true));
    let mut app = start_locked_backup_app(
        selector_path,
        backup_locked.clone(),
        backup_reaped.clone(),
        work_cancelled,
        work_release,
    );
    let (pub_tx, pub_rx) = mpsc::channel();
    app.accounts.session_switch.state_dir = Some(state_dir);
    app.accounts.session_switch.answer_wait = Some(Duration::from_millis(50));
    app.accounts.session_switch.on_published = Some(pub_tx);
    let ids = app.accounts.identities.clone();
    app.accounts.session_switch.roster_loader = Some(Arc::new(move || {
        Ok((
            vec!["default".into(), "backup".into(), "work".into()],
            ids.clone(),
            "default".into(),
            false,
        ))
    }));
    wait_until(|| {
        app.accounts.refresh_if_due();
        backup_locked.load(Ordering::SeqCst)
    });
    assert!(store::lock_profile_for_test(&selector, "backup", false).is_err());

    let in_place = super::super::session_switch::InPlace {
        launch: "0123456789abcdef0123456789abcdef".into(),
        session: "550e8400-e29b-41d4-a716-446655440000".into(),
        launch_profile: "default".into(),
        expected_profile: None,
        label: "proj".into(),
        target_identity: app.accounts.identities.get("backup").cloned(),
    };
    app.accounts.send_in_place("backup", in_place);
    assert!(backup_reaped.load(Ordering::SeqCst));
    assert!(store::lock_profile_for_test(&selector, "backup", false).is_ok());
    assert!(
        pub_rx
            .recv_timeout(crate::test_watchdog::TEST_WATCHDOG)
            .is_ok()
    );
    app.accounts.shutdown();
}

#[test]
#[ignore]
fn fake_claude_lock_probe() {
    let Some(dir) = std::env::var_os("TEST_FAKE_CLAUDE_LOCK_DIR") else {
        return;
    };
    let root = std::path::PathBuf::from(dir);
    let config = root.join("config");
    unsafe {
        std::env::set_var("HOME", &root);
        std::env::set_var("DUOLANE_CONFIG_DIR", &config);
    }
    let pid_file = root.join("child.pid");
    let mut accounts = Accounts::new(true);
    accounts.open();
    let deadline = Instant::now() + WATCHDOG;
    while !pid_file.exists() && Instant::now() < deadline {
        accounts.poll_live();
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(pid_file.exists(), "fake claude usage did not start");
    let selector = store::checked_dir(&config.join("claude-accounts"), false)
        .unwrap()
        .unwrap();
    assert!(store::lock_profile_for_test(&selector, "backup", false).is_err());

    let grandchild: libc::pid_t = std::fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let backup_index = accounts
        .names
        .iter()
        .position(|name| name == "backup")
        .unwrap();
    accounts.focus = backup_index;
    accounts.read_details();
    accounts.action_key('d');
    crate::tui::tests::draw(80, 24, |frame| {
        accounts.render_action(frame, frame.area());
    });
    let locked = Arc::new(AtomicBool::new(false));
    let locked_in_action = locked.clone();
    let selector_path = config.join("claude-accounts");
    let roster = (accounts.names.clone(), accounts.selected.clone());
    accounts.confirm_action_with(Some(roster), move |_, _| {
        let dir = store::checked_dir(&selector_path, false).unwrap().unwrap();
        locked_in_action.store(
            store::lock_profile_for_test(&dir, "backup", false).is_ok(),
            Ordering::SeqCst,
        );
        Finished {
            ok: true,
            warned: false,
            summary: "ok".into(),
        }
    });
    wait_until(|| {
        accounts.poll_action();
        !accounts.controls.busy()
    });
    assert!(locked.load(Ordering::SeqCst));
    let reap_deadline = Instant::now() + crate::test_watchdog::TEST_WATCHDOG;
    while unsafe { libc::kill(grandchild, 0) } == 0 && Instant::now() < reap_deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_ne!(unsafe { libc::kill(grandchild, 0) }, 0);
    accounts.shutdown();
}

#[test]
fn fake_claude_live_usage_child_is_killed_and_unlocked_before_remove() {
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("config");
    let _selector = make_store_profile(&config, "backup");
    let bin = root.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let fake = bin.join("claude");
    let pid_tmp = root.path().join("child.pid.tmp");
    let pid_file = root.path().join("child.pid");
    let script = format!(
        "#!/bin/sh\nif [ \"$1\" = auth ]; then\n  case \"$CLAUDE_CONFIG_DIR\" in\n    */backup)\n      printf '%s' '{{\"loggedIn\":true,\"email\":\"backup@example.test\",\"orgId\":\"org\"}}'\n      ;;\n    *)\n      printf '%s' '{{\"loggedIn\":false}}'\n      ;;\n  esac\nelse\n  ( /bin/sleep 90 ) >/dev/null 2>&1 &\n  echo $! > '{}' && /bin/mv '{}' '{}'\n  /bin/sleep 90\nfi\n",
        pid_tmp.display(),
        pid_tmp.display(),
        pid_file.display(),
    );
    std::fs::write(&fake, script).unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o700)).unwrap();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .env_clear()
        .env("HOME", root.path())
        .env("PATH", &bin)
        .env("TEST_FAKE_CLAUDE_DIR", &bin)
        .env("TEST_FAKE_CLAUDE_LOCK_DIR", root.path())
        .args([
            "--exact",
            "--ignored",
            "tui::accounts::lifecycle_tests::lock_tests::fake_claude_lock_probe",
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

#[test]
fn handoff_cancels_all_workers_pauses_due_times_and_resumes_open_view() {
    let t0 = SystemTime::now();
    let reads = Arc::new(Mutex::new(HashMap::<String, usize>::new()));
    let chat_reads = Arc::new(AtomicUsize::new(0));
    let in_flight = Arc::new(AtomicUsize::new(0));
    let block_reads = Arc::new(AtomicBool::new(true));
    let (r_map, c_cnt, flight, gate) = (
        reads.clone(),
        chat_reads.clone(),
        in_flight.clone(),
        block_reads.clone(),
    );
    let flight_chat = in_flight.clone();
    let gate_chat = block_reads.clone();
    let live = live_usage::LiveUsage::new(
        |name, _| Ok(account(&format!("{name}@example.test"))),
        move |name, _, cancel| {
            flight.fetch_add(1, Ordering::SeqCst);
            *r_map.lock().unwrap().entry(name.to_owned()).or_default() += 1;
            while gate.load(Ordering::SeqCst) && !cancel.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(2));
            }
            flight.fetch_sub(1, Ordering::SeqCst);
            if cancel.load(Ordering::SeqCst) {
                Err(LiveFailure::NotAvailable)
            } else {
                Ok(claude_usage(SystemTime::now(), 10))
            }
        },
        move |mut cancel| {
            flight_chat.fetch_add(1, Ordering::SeqCst);
            c_cnt.fetch_add(1, Ordering::SeqCst);
            while gate_chat.load(Ordering::SeqCst) {
                if *cancel.borrow_and_update() || cancel.has_changed().is_err() {
                    flight_chat.fetch_sub(1, Ordering::SeqCst);
                    return Err(LiveChatGptFailure::TimedOut.into());
                }
                std::thread::sleep(Duration::from_millis(2));
            }
            flight_chat.fetch_sub(1, Ordering::SeqCst);
            Ok(chat_usage(SystemTime::now()))
        },
    );
    let mut app = in_memory_app(&["default", "backup"], "default", live);
    app.after_frame_at(t0);
    app.usage_open = true;
    app.accounts.open();
    wait_until(|| {
        app.accounts.refresh_if_due_at(t0);
        count_for(&reads, "default") == 1
            && count_for(&reads, "backup") == 1
            && chat_reads.load(Ordering::SeqCst) == 1
    });
    assert!(app.accounts.live_active_workers() > 0);

    app.accounts.focus = 1;
    app.accounts.read_details();
    app.accounts.action_key('l');
    crate::tui::tests::draw(80, 24, |frame| {
        app.accounts.render_action(frame, frame.area());
    });
    app.accounts.confirm_action_with(
        Some((vec!["default".into(), "backup".into()], "default".into())),
        |_, _| panic!("handoff should not run captured"),
    );

    block_reads.store(false, Ordering::SeqCst);
    let flight_during = in_flight.clone();
    app.accounts
        .run_handoff_with(move |_label, _args| {
            assert_eq!(flight_during.load(Ordering::SeqCst), 0);
            Ok(Finished {
                ok: true,
                warned: false,
                summary: "done".into(),
            })
        })
        .unwrap();

    assert!(!app.accounts.live.as_ref().unwrap().is_paused());
    wait_until(|| {
        app.accounts.refresh_if_due_at(SystemTime::now());
        count_for(&reads, "default") == 2
            && count_for(&reads, "backup") == 2
            && chat_reads.load(Ordering::SeqCst) == 2
    });

    app.accounts.pause_live_usage();
    assert!(app.accounts.live.as_ref().unwrap().is_paused());
    assert_eq!(app.accounts.live_active_workers(), 0);
    app.accounts.live.as_mut().unwrap().expire_cooldowns();
    settle_accounts(&mut app.accounts, t0 + Duration::from_secs(10_000));
    assert_eq!(count_for(&reads, "default"), 2);
    assert_eq!(count_for(&reads, "backup"), 2);
    assert_eq!(chat_reads.load(Ordering::SeqCst), 2);

    app.usage_open = false;
    app.accounts.close();
    app.accounts.live.as_mut().unwrap().resume(
        Some("default"),
        &app.accounts.names,
        &app.accounts.identities,
        SystemTime::now(),
    );
    wait_until(|| {
        app.accounts.refresh_if_due_at(SystemTime::now());
        count_for(&reads, "default") == 3 && chat_reads.load(Ordering::SeqCst) == 3
    });
    settle_accounts(&mut app.accounts, SystemTime::now());
    assert_eq!(count_for(&reads, "backup"), 2);

    app.accounts.live.as_mut().unwrap().expire_cooldowns();
    app.accounts.focus = 1;
    app.accounts.read_details();
    app.accounts.action_key('l');
    crate::tui::tests::draw(80, 24, |frame| {
        app.accounts.render_action(frame, frame.area());
    });
    app.accounts.confirm_action_with(
        Some((vec!["default".into(), "backup".into()], "default".into())),
        |_, _| panic!("handoff should not run captured"),
    );
    let err = app
        .accounts
        .run_handoff_with(|_, _| Err(std::io::Error::other("terminal restore failed")));
    assert!(err.is_err());
    assert!(app.accounts.live.as_ref().unwrap().is_paused());
    settle_accounts(&mut app.accounts, t0 + Duration::from_secs(20_000));
    assert_eq!(count_for(&reads, "default"), 3);
    assert_eq!(count_for(&reads, "backup"), 2);
    assert_eq!(chat_reads.load(Ordering::SeqCst), 3);
    app.accounts.shutdown();
}

#[test]
fn attached_and_demo_monitors_never_create_live_usage() {
    let t0 = SystemTime::now();
    let registry = crate::registry::Registry::with_default_alias();
    let root = tempfile::tempdir().unwrap();
    let auth = root.path().join("auth.json");
    std::fs::write(
        &auth,
        r#"{"tokens":{"access_token":"toy","account_id":"acct"}}"#,
    )
    .unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();

    for mut app in [
        MonitorApp::from_session(UiSession::attached("http://127.0.0.1:0".into())),
        MonitorApp::from_session(UiSession::mock(0, &registry)),
    ] {
        assert!(!app.accounts.has_live_usage());
        app.accounts.configure_chat(Some(ChatContext {
            runtime: runtime.handle().clone(),
            provider: Arc::new(crate::providers::codex::CodexProvider::live_test_provider(
                auth.clone(),
            )),
            sources: vec![crate::config::codex_auth::AuthSource::ChatGpt],
            monitor: crate::monitor::MonitorHandle::default(),
            endpoint: None,
        }));
        assert!(!app.accounts.has_live_usage());
        app.accounts.enter();
        app.after_frame_at(t0);
        app.accounts.refresh_if_due_at(t0);
        press_key(&mut app, 'r');
        press_key(&mut app, '2');
        press_key(&mut app, 'r');
        press_key(&mut app, '1');
        app.accounts.reload();
        app.accounts.reload_overview();
        app.accounts
            .refresh_if_due_at(t0 + Duration::from_secs(10_000));
        assert!(!app.accounts.has_live_usage());
        assert_eq!(app.accounts.live_active_workers(), 0);
    }

    let local = Accounts::new(true);
    assert!(local.has_live_usage());
    assert_eq!(local.live_active_workers(), 0);
}
