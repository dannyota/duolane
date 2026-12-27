use super::*;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::process::Command;

fn fake_claude_fixture() -> bool {
    let Some(dir) = std::env::var_os("TEST_FAKE_CLAUDE_DIR") else {
        return false;
    };
    std::env::var_os("PATH").as_ref() == Some(&dir)
        && std::path::Path::new(&dir).join("claude").is_file()
}

#[test]
#[ignore]
fn claude_default_config_probe() {
    if !fake_claude_fixture() {
        return;
    }
    let status = claude_command(None).status().unwrap();
    assert!(status.success());
}

#[test]
fn claude_default_config_ignores_inherited_override() {
    let root = tempfile::tempdir().unwrap();
    let fake = root.path().join("claude");
    std::fs::write(
        &fake,
        "#!/bin/sh\n[ -z \"${CLAUDE_CONFIG_DIR+x}\" ] && [ -z \"${DUOLANE_LAUNCH+x}\" ]\n",
    )
    .unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert!(
        Command::new(std::env::current_exe().unwrap())
            .env_clear()
            .env("TEST_ENV_SCRUBBED", "1")
            .env("HOME", root.path())
            .env("PATH", root.path())
            .env("TEST_FAKE_CLAUDE_DIR", root.path())
            .env("CLAUDE_CONFIG_DIR", root.path().join("other"))
            .env("DUOLANE_LAUNCH", "0123456789abcdef0123456789abcdef")
            .args([
                "--exact",
                "--ignored",
                "claude_accounts::unix::tests::claude_default_config_probe"
            ])
            .status()
            .unwrap()
            .success()
    );
}

#[test]
#[ignore]
fn claude_accounts_selector_compare_probe() {
    unsafe {
        std::env::set_var(
            "DUOLANE_CONFIG_DIR",
            std::env::var_os("TEST_CONFIG").unwrap(),
        );
    }
    select(Some("backup".into())).unwrap();
    let roster = monitor_roster().unwrap();
    assert_eq!(roster.names, ["default", "backup"]);
    assert_eq!(roster.selected, "backup");
    assert!(!roster.overridden);
    assert!(save_selection("default", Some("default")).is_err());
    assert_eq!(current_selection().unwrap(), "backup");
    save_selection("default", Some("backup")).unwrap();
    assert_eq!(current_selection().unwrap(), "default");
}

#[test]
fn claude_accounts_selector_compare_preserves_external_choice() {
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("config");
    let profile = store::checked_dir(&config.join("claude-accounts/backup"), true)
        .unwrap()
        .unwrap();
    store::private_replace(&profile, ".duolane-ready", b"ready\n").unwrap();
    assert!(
        Command::new(std::env::current_exe().unwrap())
            .env_clear()
            .env("HOME", root.path())
            .env("TEST_CONFIG", &config)
            .args([
                "--exact",
                "--ignored",
                "claude_accounts::unix::tests::claude_accounts_selector_compare_probe"
            ])
            .status()
            .unwrap()
            .success()
    );
}
#[test]
fn claude_accounts_cwd_changes_are_refused() {
    assert!(
        Command::new(std::env::current_exe().unwrap())
            .env_clear()
            .stdin(std::process::Stdio::null())
            .args([
                "--exact",
                "--ignored",
                "claude_accounts::unix::tests::claude_accounts_cwd_probe",
            ])
            .status()
            .unwrap()
            .success()
    );
}
#[test]
#[ignore]
fn claude_accounts_cwd_probe() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path().canonicalize().unwrap();
    let work = root.join("work");
    let moved = root.join("moved");
    let profile_dir = root.join("profile");
    std::fs::create_dir(&work).unwrap();
    std::fs::create_dir(&profile_dir).unwrap();
    std::fs::set_permissions(&profile_dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::env::set_current_dir(&work).unwrap();
    let mut profile = Profile::test_profile(&profile_dir);
    profile.cwd = Some(work.clone());
    assert!(profile.recheck().is_ok());
    std::fs::rename(&work, &moved).unwrap();
    assert!(profile.recheck().is_err());
    std::env::set_current_dir(&root).unwrap();
}
#[test]
#[ignore]
fn claude_accounts_lock_child_probe() {
    println!("ready");
    std::io::stdout().flush().unwrap();
    let mut buf = String::new();
    std::io::stdin().read_line(&mut buf).unwrap();
}
#[test]
fn claude_accounts_login_child_retains_lock() {
    use std::process::Stdio;
    let root = tempfile::tempdir().unwrap();
    let dir = File::open(root.path()).unwrap();
    let guard = store::try_lock(&dir).unwrap();
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .args([
            "--exact",
            "--ignored",
            "--nocapture",
            "claude_accounts::unix::tests::claude_accounts_lock_child_probe",
        ]);
    inherit_login_lock(&mut command, &guard).unwrap();
    let mut child = command.spawn().unwrap();
    drop(command);
    drop(guard);
    let mut line = String::new();
    let mut out = std::io::BufReader::new(child.stdout.take().unwrap());
    while !line.contains("ready") {
        line.clear();
        assert_ne!(out.read_line(&mut line).unwrap(), 0);
    }
    let blocked = store::try_lock(&dir).is_err();
    drop(child.stdin.take());
    assert!(child.wait().unwrap().success());
    assert!(blocked);
    assert!(store::try_lock(&dir).is_ok());
}
fn recorded_sign_in(name: &str) -> bool {
    limits::read_signed_in(&crate::paths::state_dir(), limits::now()).contains_key(name)
}
#[test]
#[ignore]
fn claude_accounts_login_probe() {
    if !fake_claude_fixture() {
        return;
    }
    unsafe {
        std::env::set_var(
            "DUOLANE_CONFIG_DIR",
            std::env::var_os("TEST_CONFIG").unwrap(),
        );
    }
    let success = std::env::var("SUCCESS").unwrap() == "1";
    assert_eq!(login(None, None, false).is_ok(), success);
    assert_eq!(recorded_sign_in("backup"), success);
}
#[test]
fn claude_accounts_login_unlocks_after_descendant_survives() {
    use std::process::Stdio;
    let root = tempfile::tempdir().unwrap();
    let bin = root.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let fake = bin.join("claude");
    std::fs::write(&fake, "#!/bin/sh\n/bin/sleep 30 </dev/null >/dev/null 2>&1 &\nprintf '%s' $! > \"$PID_FILE\"\nexit \"$EXIT_CODE\"\n").unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o700)).unwrap();
    for success in [true, false] {
        let config = root.path().join(if success { "ok" } else { "failed" });
        let pid_file = root.path().join("pid");
        let mut child = Command::new(std::env::current_exe().unwrap())
            .env_clear()
            .env("HOME", root.path())
            .env("PATH", &bin)
            .env("TEST_FAKE_CLAUDE_DIR", &bin)
            .env("TEST_CONFIG", &config)
            .env("PID_FILE", &pid_file)
            .env("EXIT_CODE", if success { "0" } else { "1" })
            .env("SUCCESS", if success { "1" } else { "0" })
            .stdin(Stdio::piped())
            .args([
                "--exact",
                "--ignored",
                "claude_accounts::unix::tests::claude_accounts_login_probe",
            ])
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(b"backup\n").unwrap();
        let status = child.wait().unwrap();
        let pid = std::fs::read_to_string(&pid_file).unwrap();
        let path = config.join("claude-accounts/backup");
        let dir = File::open(config.join("claude-accounts")).unwrap();
        let unlocked = store::lock(&dir, ".profile-backup.lock", false).is_ok();
        let alive = Command::new("/bin/kill")
            .args(["-0", &pid])
            .status()
            .unwrap()
            .success();
        let killed = Command::new("/bin/kill")
            .args(["-TERM", &pid])
            .status()
            .unwrap()
            .success();
        assert!(status.success() && alive && killed && unlocked);
        assert_eq!(path.join(".duolane-ready").exists(), success);
    }
}
#[test]
#[ignore]
fn claude_accounts_default_login_probe() {
    unsafe {
        std::env::set_var("HOME", std::env::var_os("TEST_HOME").unwrap());
        std::env::set_var(
            "DUOLANE_CONFIG_DIR",
            std::env::var_os("TEST_CONFIG").unwrap(),
        );
    }
    let expected = std::env::var("EXPECTED_IDENTITY").ok();
    let expected = Confirmed::from_args(expected, Some("unreadable".into()));
    let absent = std::env::var_os("EXPECT_ABSENT").is_some();
    let result = login(Some("default".into()), expected, absent);
    match std::env::var("EXPECTED").unwrap().as_str() {
        "ok" => {
            assert_eq!(result.ok().as_deref(), Some("default"));
            assert!(recorded_sign_in("default"));
        }
        reason => assert_eq!(
            result.err().map(|error| error.to_string()).as_deref(),
            Some(reason)
        ),
    }
}
#[test]
fn claude_accounts_default_login_runs_claude_without_a_profile() {
    let root = tempfile::tempdir().unwrap();
    let bin = root.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let fake = bin.join("claude");
    std::fs::write(
        &fake,
        "#!/bin/sh\nprintf '%s|%s' \"$*\" \"${CLAUDE_CONFIG_DIR-unset}\" > \"$ARGS_FILE\"\nexit \"$EXIT_CODE\"\n",
    )
    .unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o700)).unwrap();
    let config = root.path().join("config");
    let args_file = root.path().join("args");
    let run = |expected: &str, extra: &[(&str, &str)]| {
        let _ = std::fs::remove_file(&args_file);
        let status = Command::new(std::env::current_exe().unwrap())
            .env_clear()
            .env("TEST_ENV_SCRUBBED", "1")
            .env("HOME", root.path())
            .env("TEST_HOME", root.path())
            .env("PATH", &bin)
            .env("TEST_CONFIG", &config)
            .env("ARGS_FILE", &args_file)
            .env("EXIT_CODE", "0")
            .env("EXPECTED", expected)
            .envs(extra.iter().copied())
            .stdin(std::process::Stdio::null())
            .args([
                "--exact",
                "--ignored",
                "claude_accounts::unix::tests::claude_accounts_default_login_probe",
            ])
            .status()
            .unwrap();
        assert!(status.success());
        std::fs::read_to_string(&args_file).ok()
    };
    assert_eq!(
        run(
            "profile changed or identity unknown; reload and retry",
            &[("EXPECTED_IDENTITY", "unknown")]
        ),
        None
    );
    let default_dir = root.path().join(".claude");
    std::fs::create_dir(&default_dir).unwrap();
    let default_id = identity(&File::open(&default_dir).unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(
        run("ok", &[("EXPECTED_IDENTITY", &default_id)]).as_deref(),
        Some("auth login --claudeai|unset")
    );
    assert_eq!(
        run("ok", &[("CLAUDE_CONFIG_DIR", "explicit")]).as_deref(),
        Some("auth login --claudeai|unset")
    );
    assert_eq!(
        run("Claude login failed", &[("EXIT_CODE", "1")]).as_deref(),
        Some("auth login --claudeai|unset")
    );
    assert_eq!(
        run(
            "profile changed or identity unknown; reload and retry",
            &[("EXPECTED_IDENTITY", "default")]
        ),
        None
    );
    assert_eq!(
        run(
            "profile already exists; reload and retry",
            &[("EXPECT_ABSENT", "1")]
        ),
        None
    );
    assert_eq!(
        run(
            "authentication override set: ANTHROPIC_API_KEY",
            &[("ANTHROPIC_API_KEY", "toy")]
        ),
        None
    );
    let dir = File::open(config.join("claude-accounts")).unwrap();
    let held = store::lock(&dir, ".profile-default.lock", false).unwrap();
    assert_eq!(
        run(
            "private store lock is busy",
            &[("EXPECTED_IDENTITY", "default")]
        ),
        None
    );
    drop(held);
    assert!(!config.join("claude-accounts/default").exists());
}
#[test]
#[ignore]
fn claude_accounts_launch_probe() {
    unsafe {
        std::env::set_var("HOME", std::env::var_os("TEST_HOME").unwrap());
        std::env::set_var(
            "DUOLANE_CONFIG_DIR",
            std::env::var_os("TEST_CONFIG").unwrap(),
        );
        std::env::set_var("DUOLANE_STATE_DIR", std::env::var_os("TEST_STATE").unwrap());
    }
    let expected_profile = std::env::var("EXPECTED_PROFILE").ok();
    let expected_identity = std::env::var("EXPECTED_IDENTITY").ok();
    let result = prepare_launch(
        expected_profile
            .as_deref()
            .map(|name| (name, expected_identity.as_deref())),
        18766,
    );
    match std::env::var("EXPECTED").unwrap().as_str() {
        "none" => assert!(matches!(result, Ok((None, _, _)))),
        "some" => assert!(matches!(result, Ok((Some(_), None, _)))),
        reason => assert_eq!(
            result.err().map(|error| error.to_string()).as_deref(),
            Some(reason)
        ),
    }
}
#[test]
fn claude_accounts_launch_precedence_and_rejections() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path().canonicalize().unwrap();
    let config = root.join("config");
    let state = root.join("state");
    std::fs::create_dir(&config).unwrap();
    let run_in = |cwd: &Path, expected: &str, extra: &[(&str, &str)]| {
        let mut cmd = Command::new(std::env::current_exe().unwrap());
        cmd.env_clear()
        .env("TEST_ENV_SCRUBBED", "1")
            .stdin(std::process::Stdio::null())
            .current_dir(cwd)
            .env("TEST_HOME", &root)
            .env("TEST_CONFIG", &config)
            .env("TEST_STATE", &state)
            .env("EXPECTED", expected)
            .envs(extra.iter().copied())
            .args([
                "--exact",
                "--ignored",
                "claude_accounts::unix::tests::claude_accounts_launch_probe",
            ]);
        assert!(cmd.status().unwrap().success());
    };
    let run = |expected: &str, extra: &[(&str, &str)]| run_in(&root, expected, extra);
    run("none", &[]);
    assert!(!root.join(".claude").exists());
    let path = config.join("claude-accounts/backup");
    let dir = store::checked_dir(&path, true).unwrap().unwrap();
    store::private_replace(&dir, ".duolane-ready", b"ready\n").unwrap();
    let selector = store::checked_dir(&config.join("claude-accounts"), false)
        .unwrap()
        .unwrap();
    store::private_replace(&selector, ".selected", b"default\n").unwrap();
    run("none", &[]);
    assert!(!root.join(".claude").exists());
    store::private_replace(&selector, ".selected", b"backup\n").unwrap();
    run("none", &[("CLAUDE_CONFIG_DIR", "explicit")]);
    assert!(!root.join(".claude").exists());
    assert!(!path.join("projects").exists());
    run(
        "authentication override set: ANTHROPIC_API_KEY",
        &[("ANTHROPIC_API_KEY", "toy")],
    );
    run(
        "selection changed; expected copy, nothing was launched",
        &[("EXPECTED_PROFILE", "copy")],
    );
    run(
        "profile changed or identity unknown; reload and retry",
        &[
            ("EXPECTED_PROFILE", "backup"),
            ("EXPECTED_IDENTITY", "stale"),
        ],
    );

    std::fs::create_dir(root.join(".claude")).unwrap();
    std::fs::write(root.join(".claude/settings.json"), b"{\"model\":\"opus\"}\n").unwrap();
    std::fs::write(path.join("settings.json"), b"{\"model\":\"old\"}\n").unwrap();
    std::fs::write(path.join("plans"), b"not-a-dir").unwrap();
    run("unexpected file type at plans", &[]);
    assert!(!path.join(".duolane-config").exists());
    assert!(!path.join("projects").exists());
    std::fs::remove_file(path.join("plans")).unwrap();
    std::fs::remove_file(path.join("settings.json")).unwrap();
    std::fs::remove_file(root.join(".claude/settings.json")).unwrap();
    std::fs::remove_dir(root.join(".claude")).unwrap();

    run("some", &[("EXPECTED_PROFILE", "backup")]);
    for item in session_data::SHARED_SESSION_DIRS {
        assert_eq!(
            std::fs::read_link(path.join(item)).unwrap(),
            root.join(".claude").join(item)
        );
    }

    let non_ascii = root.join("café-project");
    std::fs::create_dir(&non_ascii).unwrap();
    run_in(&non_ascii, "some", &[]);

    let mut long_dir = root.clone();
    while long_dir.as_os_str().len() <= 210 {
        long_dir.push("segment-0123456789abcdef");
    }
    std::fs::create_dir_all(&long_dir).unwrap();
    run_in(&long_dir, "some", &[]);

    run("some", &[("CLAUDE_CODE_PROJECT_DIR_NAME", "custom")]);
}
#[test]
#[ignore]
fn claude_accounts_resolve_probe() {
    unsafe {
        std::env::set_var(
            "DUOLANE_CONFIG_DIR",
            std::env::var_os("TEST_CONFIG").unwrap(),
        );
        std::env::set_var("DUOLANE_STATE_DIR", std::env::var_os("TEST_STATE").unwrap());
    }
    let expected = std::env::var("EXPECTED").unwrap();
    if expected == "changed" {
        assert!(resolve_named_selection("backup").is_err());
        return;
    }
    let result = selected_profile();
    match expected.as_str() {
        "none" => assert!(matches!(result, Ok((None, _)))),
        "some" => assert!(matches!(result, Ok((Some(_), None)))),
        "error" => assert!(result.is_err()),
        _ => panic!("invalid expectation"),
    }
}
#[test]
fn claude_accounts_resolution_precedence_and_lock() {
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("config");
    let other = root.path().join("other");
    let state = root.path().join("state");
    std::fs::create_dir(&other).unwrap();
    let run = |config: &Path, expected: &str, explicit: bool| {
        let mut cmd = Command::new(std::env::current_exe().unwrap());
        cmd.env_clear()
        .env("TEST_ENV_SCRUBBED", "1")
            .env("HOME", root.path())
            .env("TEST_CONFIG", config)
            .env("TEST_STATE", &state)
            .env("EXPECTED", expected)
            .args([
                "--exact",
                "--ignored",
                "claude_accounts::unix::tests::claude_accounts_resolve_probe",
            ]);
        if explicit {
            cmd.env("CLAUDE_CONFIG_DIR", "explicit");
        }
        assert!(cmd.status().unwrap().success());
    };
    run(&config, "none", false);
    assert!(!config.exists() && !state.exists());
    std::fs::create_dir(&config).unwrap();
    let alias = root.path().join("alias");
    symlink(&config, &alias).unwrap();
    run(&alias, "none", false);
    run(&config, "none", false);
    let profile_path = config.join("claude-accounts/backup");
    let dir = store::checked_dir(&profile_path, true).unwrap().unwrap();
    store::private_replace(&dir, ".duolane-ready", b"ready\n").unwrap();
    let selector_dir = config.join("claude-accounts");
    let selector = store::checked_dir(&selector_dir, false).unwrap().unwrap();
    store::private_replace(&selector, ".selected", b"backup\n").unwrap();
    run(&alias, "some", false);
    store::private_replace(&selector, ".selected", b"default\n").unwrap();
    run(&config, "changed", false);
    store::private_replace(&selector, ".selected", b"backup\n").unwrap();
    run(&config, "some", false);
    #[cfg(target_os = "macos")]
    {
        let case_alias = root.path().join("CONFIG");
        if case_alias.exists() {
            run(&case_alias, "some", false);
        }
    }
    symlink("missing", config.join("claude-accounts/bad")).unwrap();
    store::private_replace(&selector, ".selected", b"bad\n").unwrap();
    run(&config, "error", false);
    store::private_replace(&selector, ".selected", b"backup\n").unwrap();
    run(&other, "none", false);
    let lock = store::lock(&selector, ".profile-backup.lock", false).unwrap();
    run(&config, "error", false);
    drop(lock);
    store::private_replace(&selector, ".selected", &[b'x'; 65]).unwrap();
    run(&config, "error", false);
    run(&config, "none", true);
    std::fs::remove_file(selector_dir.join(".selected")).unwrap();
    symlink("missing", selector_dir.join(".selected")).unwrap();
    run(&config, "error", false);
    std::fs::remove_file(selector_dir.join(".selected")).unwrap();
    std::fs::write(selector_dir.join(".selected"), b"stale\n").unwrap();
    std::fs::set_permissions(
        selector_dir.join(".selected"),
        std::fs::Permissions::from_mode(0o600),
    )
    .unwrap();
    run(&config, "error", false);
    store::private_replace(&selector, ".selected", b"backup\n").unwrap();
    std::fs::remove_dir_all(&config).unwrap();
    run(&config, "none", false);
}
#[test]
#[ignore]
fn claude_accounts_expect_absent_probe() {
    unsafe {
        std::env::set_var(
            "DUOLANE_CONFIG_DIR",
            std::env::var_os("TEST_CONFIG").unwrap(),
        );
    }
    drop(
        profile_expected("leftover", true, None, true, false)
            .unwrap()
            .unwrap(),
    );
    let profile = profile_expected("leftover", true, None, true, false)
        .unwrap()
        .unwrap();
    store::private_replace(&profile.dir, ".duolane-ready", b"ready\n").unwrap();
    drop(profile);
    assert!(profile_expected("leftover", true, None, true, false).is_err());
}
#[test]
fn claude_accounts_expect_absent_reuses_only_a_profile_that_never_became_ready() {
    let root = tempfile::tempdir().unwrap();
    assert!(
        Command::new(std::env::current_exe().unwrap())
            .env_clear()
            .env("TEST_CONFIG", root.path().join("config"))
            .args([
                "--exact",
                "--ignored",
                "claude_accounts::unix::tests::claude_accounts_expect_absent_probe"
            ])
            .status()
            .unwrap()
            .success()
    );
}

#[test]
#[ignore]
fn claude_auth_status_descendant_probe() {
    if !fake_claude_fixture() {
        return;
    }
    let late = crate::process_group::probe::LateMembers::join(1);
    assert!(super::super::roster::query_timed(
        None,
        &std::sync::atomic::AtomicBool::new(false),
        &std::sync::atomic::AtomicBool::new(false),
    ).is_some());
    late.assert_killed();
}

#[test]
fn claude_auth_status_kills_descendant_after_success() {
    let root = tempfile::tempdir().unwrap();
    let fake = root.path().join("claude");
    std::fs::write(&fake, "#!/bin/sh\nprintf '%s' $$ > \"$GROUP_FILE\"\n( /bin/sleep 2; /usr/bin/touch \"$ALIVE_FILE\" ) >/dev/null 2>&1 &\nprintf '%s' $! > \"$PID_FILE\"\nprintf '%s' '{\"loggedIn\":true}'\n").unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o700)).unwrap();
    let alive = root.path().join("alive");
    let pid_file = root.path().join("pid");
    let group_file = root.path().join("group");
    assert!(Command::new(std::env::current_exe().unwrap())
        .env_clear()
        .env("HOME", root.path())
        .env("PATH", root.path())
        .env("TEST_FAKE_CLAUDE_DIR", root.path())
        .env("ALIVE_FILE", &alive)
        .env("PID_FILE", &pid_file)
        .env("GROUP_FILE", &group_file)
        .args(["--exact", "--ignored", "claude_accounts::unix::tests::claude_auth_status_descendant_probe"])
        .status().unwrap().success());
    let pid: i32 = std::fs::read_to_string(pid_file).unwrap().parse().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(100));
    let running = unsafe { libc::kill(pid, 0) == 0 };
    if running {
        let group: i32 = std::fs::read_to_string(group_file).unwrap().parse().unwrap();
        unsafe { libc::kill(-group, libc::SIGKILL); }
    }
    assert!(!running);
    assert!(!alive.exists());
}

#[test]
#[ignore]
fn default_roster_directory_identity_probe() {
    let Some(home) = std::env::var_os("TEST_HOME") else { return };
    unsafe { std::env::set_var("HOME", &home); }
    let before = monitor_roster().unwrap().identities["default"].clone();
    let path = std::path::PathBuf::from(home).join(".claude");
    std::fs::rename(&path, path.with_extension("old")).unwrap();
    std::fs::create_dir(&path).unwrap();
    let after = monitor_roster().unwrap().identities["default"].clone();
    assert_ne!(before, after);
}

#[test]
fn default_roster_identity_changes_after_directory_replacement() {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join(".claude")).unwrap();
    assert!(Command::new(std::env::current_exe().unwrap())
        .env_clear()
        .env("TEST_ENV_SCRUBBED", "1")
        .env("HOME", root.path())
        .env("TEST_HOME", root.path())
        .env("DUOLANE_CONFIG_DIR", root.path().join("config"))
        .args(["--exact", "--ignored", "claude_accounts::unix::tests::default_roster_directory_identity_probe"])
        .status().unwrap().success());
}

mod lock_mode {
    include!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/src/claude_accounts/lock_mode_tests.rs"
    ));
}
