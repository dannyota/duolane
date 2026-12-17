use super::*;
use serde_json::json;
use std::os::unix::fs::PermissionsExt;

fn fake_agy(dir: &Path, body: &str) -> PathBuf {
    let program = dir.join("agy");
    std::fs::write(&program, body).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    program
}

#[test]
fn parses_bounded_groups_and_independent_bucket_values() {
    let groups: Vec<_> = (0..10).map(|n| json!({
        "name": format!("Group {n}"),
        "buckets": [
            {"window":"5h", "remaining_fraction":1.5, "reset_time":"2027-01-15T13:00:00+01:00"},
            {"window":"weekly", "remaining_fraction":0.5, "reset_time":"1970-01-01T00:00:00Z"},
            {"window":"weekly", "remaining_fraction":0.2},
            {"window":"monthly", "remaining_fraction":0.8, "reset_time":null},
            {"window":"ignored", "remaining_fraction":0.1}
        ]
    })).collect();
    let payload = json!({"status":"SUCCESS", "num_turns":0, "command":{"name":"usage", "data":{"groups":groups}}});
    let usage = parse_usage(payload.to_string().as_bytes(), SystemTime::now()).unwrap();
    assert_eq!(usage.groups.len(), 8);
    let buckets = &usage.groups[0].buckets;
    assert_eq!(buckets.len(), 3);
    assert_eq!(buckets[0].remaining_fraction, None);
    assert!(buckets[0].reset_at.is_some());
    assert_eq!(buckets[1].remaining_fraction, Some(0.5));
    assert_eq!(buckets[1].reset_at, None);
    assert_eq!(buckets[2].reset_at, None);
}

#[test]
fn accepts_only_valid_window_names() {
    let payload = json!({"status":"SUCCESS", "num_turns":0, "command":{"data":{"groups":[
        {"name":"group", "buckets":[
            {"window":"bad window"}, {"window":"valid-1_2"}, {"window":"valid-1_2"}, {"window":""}
        ]}
    ]}}});
    let snapshot = parse_usage(payload.to_string().as_bytes(), SystemTime::now()).unwrap();
    assert_eq!(snapshot.groups[0].buckets.len(), 1);
    assert_eq!(snapshot.groups[0].buckets[0].window, "valid-1_2");
}

#[test]
fn rejects_empty_names_wrong_status_and_nonzero_turns() {
    let observed = SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000);
    for payload in [
        json!({
            "status": "SUCCESS",
            "num_turns": 0,
            "command": {"data": {"groups": [
                {"name": "", "buckets": []},
                {"name": "\x1b[31m\u{202e}\u{200b}\n\t", "buckets": []}
            ]}}
        }),
        json!({
            "status": "ERROR",
            "num_turns": 0,
            "command": {"data": {"groups": [{"name": "Gemini", "buckets": []}]}}
        }),
        json!({
            "status": "SUCCESS",
            "num_turns": 1,
            "command": {"data": {"groups": [{"name": "Gemini", "buckets": []}]}}
        }),
    ] {
        assert_eq!(
            parse_usage(payload.to_string().as_bytes(), observed),
            Err(LiveAgyFailure::InvalidOutput)
        );
    }
}

#[test]
fn rejects_invalid_group_names_and_skips_duplicate_groups() {
    let payload = json!({
        "status": "SUCCESS", "num_turns": 0,
        "command": {"data": {"groups": [
            {"name": "Gemini"}, {"name": "Gemini"}, {"name": "bad\u{200b}name"}
        ]}}
    });
    let usage = parse_usage(payload.to_string().as_bytes(), SystemTime::now()).unwrap();
    assert_eq!(usage.groups.len(), 1);
    assert_eq!(usage.groups[0].name, "Gemini");
}

#[test]
fn rejects_unexpected_command_name() {
    let payload = json!({
        "status": "SUCCESS",
        "num_turns": 0,
        "command": {"name": "other", "data": {"groups": [{"name": "Gemini"}]}}
    });
    assert_eq!(
        parse_usage(payload.to_string().as_bytes(), SystemTime::now()),
        Err(LiveAgyFailure::InvalidOutput)
    );
}

#[test]
fn find_program_uses_only_absolute_path_entries() {
    let root = tempfile::tempdir().unwrap();
    let abs = root.path().join("bin");
    std::fs::create_dir(&abs).unwrap();
    let script = fake_agy(&abs, "#!/bin/sh\nexit 0\n");
    let joined = std::env::join_paths([Path::new("relative-dir"), abs.as_path()]).unwrap();
    assert_eq!(
        crate::agy::local::find_program(&joined),
        Some(std::fs::canonicalize(&script).unwrap())
    );
    assert_eq!(
        crate::agy::local::find_program(std::ffi::OsStr::new("relative-only")),
        None
    );
}

#[test]
fn runner_enforces_timeout_output_cap_and_exit_status() {
    let root = tempfile::tempdir().unwrap();
    let cancel = AtomicBool::new(false);

    let ok_script = fake_agy(
        root.path(),
        r##"#!/bin/sh
if [ "$1" != "usage" ] || [ "$2" != "--json" ]; then exit 2; fi
if [ -n "$(ls -A .)" ]; then exit 3; fi
printf '%s' '{"status":"SUCCESS","num_turns":0,"command":{"data":{"groups":[{"name":"Gemini Models","buckets":[{"window":"5h","remaining_fraction":0.6,"reset_time":"1970-01-01T00:00:00Z"}]}]}}}'
"##,
    );
    let usage = run_usage_with_timeout(&ok_script, Duration::from_secs(5), &cancel).unwrap();
    assert_eq!(usage.groups[0].name, "Gemini Models");
    assert!(
        (usage.display_usage().groups[0]
            .five_hour
            .unwrap()
            .used_percent
            - 40.0)
            .abs()
            < 1e-9
    );

    let fail_script = fake_agy(root.path(), "#!/bin/sh\nexit 1\n");
    assert_eq!(
        run_usage_with_timeout(&fail_script, Duration::from_secs(5), &cancel),
        Err(LiveAgyFailure::Failed)
    );

    let marker = root.path().join("grandchild-alive");
    let timeout_pid = root.path().join("timeout-grandchild.pid");
    let timeout_script = fake_agy(
        root.path(),
        &format!(
            "#!/bin/sh\n( /bin/sleep 30; /usr/bin/touch '{}' ) >/dev/null 2>&1 &\necho $! > '{}.tmp' && mv '{}.tmp' '{}'\n/bin/sleep 60\n",
            marker.display(),
            timeout_pid.display(),
            timeout_pid.display(),
            timeout_pid.display(),
        ),
    );
    let started = Instant::now();
    assert_eq!(
        run_usage_with_timeout(&timeout_script, Duration::from_millis(500), &cancel),
        Err(LiveAgyFailure::TimedOut)
    );
    assert!(started.elapsed() < Duration::from_secs(2));
    let gpid: libc::pid_t = std::fs::read_to_string(&timeout_pid)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert!(wait_process_gone(gpid));
    assert!(!marker.exists());

    let cap_script = fake_agy(
        root.path(),
        "#!/bin/sh\n/usr/bin/python3 -c 'import sys; sys.stdout.write(\"a\" * 65537)'\n",
    );
    assert_eq!(
        run_usage_with_timeout(&cap_script, Duration::from_secs(5), &cancel),
        Err(LiveAgyFailure::OutputTooLarge)
    );
}

#[test]
#[ignore]
fn bridge_env_and_closed_stdin_probe() {
    let program = PathBuf::from(std::env::var_os("TEST_AGY_PROGRAM").unwrap());
    let cancel = AtomicBool::new(false);
    let usage = run_usage_with_timeout(&program, Duration::from_secs(5), &cancel).unwrap();
    assert_eq!(usage.groups[0].name, "EnvOk");
}

#[test]
fn runner_uses_bridge_env_closed_stdin_and_exact_64kib_cap() {
    let root = tempfile::tempdir().unwrap();
    let bin = root.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let env_script = fake_agy(
        &bin,
        r##"#!/bin/sh
if [ -n "${UNRELATED_SECRET:-}" ]; then exit 11; fi
case ":${PATH:-}:" in
  *:relative-entry:*) exit 12 ;;
esac
if [ -t 0 ]; then exit 13; fi
if [ -n "$(/bin/cat)" ]; then exit 14; fi
printf '%s' '{"status":"SUCCESS","num_turns":0,"command":{"data":{"groups":[{"name":"EnvOk","buckets":[]}]}}}'
"##,
    );
    let joined_path = std::env::join_paths([
        Path::new("relative-entry"),
        Path::new("/usr/bin"),
        Path::new("/bin"),
    ])
    .unwrap();
    let status = Command::new(std::env::current_exe().unwrap())
        .env_clear()
        .env("HOME", root.path())
        .env("TMPDIR", root.path())
        .env("PATH", &joined_path)
        .env("UNRELATED_SECRET", "must-not-leak")
        .env("TEST_AGY_PROGRAM", &env_script)
        .args([
            "--exact",
            "--ignored",
            "agy::live_usage::tests::bridge_env_and_closed_stdin_probe",
        ])
        .status()
        .unwrap();
    assert!(status.success());

    let exact_cap_script = fake_agy(
        root.path(),
        r##"#!/bin/sh
/usr/bin/python3 -c '
import sys
body = "{\"status\":\"SUCCESS\",\"num_turns\":0,\"command\":{\"data\":{\"groups\":[{\"name\":\"Exact64K\",\"buckets\":[]}]}}}"
sys.stdout.write(body + " " * (65536 - len(body)))
'
"##,
    );
    let cancel = AtomicBool::new(false);
    let usage = run_usage_with_timeout(&exact_cap_script, Duration::from_secs(5), &cancel).unwrap();
    assert_eq!(usage.groups[0].name, "Exact64K");

    let cap_marker = root.path().join("cap-grandchild-alive");
    let cap_pid = root.path().join("cap-grandchild.pid");
    let cap_grandchild = fake_agy(
        root.path(),
        &format!(
            "#!/bin/sh\n( /bin/sleep 30; /usr/bin/touch '{}' ) >/dev/null 2>&1 &\necho $! > '{}'\n/usr/bin/python3 -c 'import sys; sys.stdout.write(\"a\" * 65537)'\n/bin/sleep 60\n",
            cap_marker.display(),
            cap_pid.display(),
        ),
    );
    assert_eq!(
        run_usage_with_timeout(&cap_grandchild, Duration::from_secs(5), &cancel),
        Err(LiveAgyFailure::OutputTooLarge)
    );
    let gpid: libc::pid_t = std::fs::read_to_string(&cap_pid)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert!(wait_process_gone(gpid));
    assert!(!cap_marker.exists());

    let cancel_marker = root.path().join("cancel-grandchild-alive");
    let cancel_pid = root.path().join("cancel-grandchild.pid");
    let cancel_script = fake_agy(
        root.path(),
        &format!(
            "#!/bin/sh\n( /bin/sleep 30; /usr/bin/touch '{}' ) >/dev/null 2>&1 &\necho $! > '{}.tmp' && mv '{}.tmp' '{}'\n/bin/sleep 60\n",
            cancel_marker.display(),
            cancel_pid.display(),
            cancel_pid.display(),
            cancel_pid.display(),
        ),
    );
    let flag = std::sync::Arc::new(AtomicBool::new(false));
    let worker_flag = flag.clone();
    let script_path = cancel_script.clone();
    let handle = std::thread::spawn(move || {
        run_usage_with_timeout(&script_path, Duration::from_secs(10), &worker_flag)
    });
    let wait_deadline = Instant::now() + Duration::from_secs(5);
    let mut gpid = None;
    while Instant::now() < wait_deadline {
        if let Some(pid) = std::fs::read_to_string(&cancel_pid)
            .ok()
            .and_then(|s| s.trim().parse::<libc::pid_t>().ok())
        {
            gpid = Some(pid);
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let gpid = gpid.expect("cancel grandchild did not start");
    flag.store(true, Ordering::Relaxed);
    assert_eq!(handle.join().unwrap(), Err(LiveAgyFailure::Failed));
    assert!(wait_process_gone(gpid));
    assert!(!cancel_marker.exists());
}

#[test]
fn proc_stat_state_reads_state_after_last_paren() {
    assert_eq!(proc_stat_state("12345 (sh) Z 1 12344 12344"), Some('Z'));
    assert_eq!(proc_stat_state("12345 (a (b) c) Z 1 12344"), Some('Z'));
    assert_eq!(proc_stat_state("12345 (sleep) S 1 12344"), Some('S'));
    assert_eq!(proc_stat_state("malformed"), None);
}

#[test]
fn usage_registers_in_children_aborts_on_shutdown_and_bounds_setup_deadline() {
    let root = tempfile::tempdir().unwrap();
    let cancel = AtomicBool::new(false);
    let shutdown = AtomicBool::new(false);
    let children = super::super::children::Children::new();

    assert_eq!(
        run_usage_with(
            Path::new("/nonexistent-agy-binary"),
            Duration::ZERO,
            &cancel,
            &shutdown,
            &children,
            || {},
        ),
        Err(LiveAgyFailure::TimedOut)
    );

    let marker = root.path().join("spawned");
    let mark_script = fake_agy(
        root.path(),
        &format!(
            "#!/bin/sh\n/usr/bin/touch '{}'\nprintf '%s' '{{\"status\":\"SUCCESS\",\"num_turns\":0,\"command\":{{\"data\":{{\"groups\":[{{\"name\":\"Ok\",\"buckets\":[]}}]}}}}}}'\n",
            marker.display()
        ),
    );

    assert_eq!(
        run_usage_with(
            &mark_script,
            Duration::from_millis(20),
            &cancel,
            &shutdown,
            &children,
            || std::thread::sleep(Duration::from_millis(40)),
        ),
        Err(LiveAgyFailure::TimedOut)
    );
    assert!(!marker.exists());

    let shutdown_during_setup = AtomicBool::new(false);
    assert_eq!(
        run_usage_with(
            &mark_script,
            Duration::from_secs(5),
            &cancel,
            &shutdown_during_setup,
            &children,
            || shutdown_during_setup.store(true, Ordering::Release),
        ),
        Err(LiveAgyFailure::Failed)
    );
    assert!(!marker.exists());

    let ok = run_usage(&mark_script, &cancel, &shutdown, &children).unwrap();
    assert_eq!(ok.groups[0].name, "Ok");
    assert!(marker.exists());

    let watchdog_marker = root.path().join("watchdog-grandchild-alive");
    let watchdog_pid = root.path().join("watchdog-grandchild.pid");
    let sleep_script = fake_agy(
        root.path(),
        &format!(
            "#!/bin/sh\n( /bin/sleep 30; /usr/bin/touch '{}' ) >/dev/null 2>&1 &\necho $! > '{}.tmp' && mv '{}.tmp' '{}'\n/bin/sleep 60\n",
            watchdog_marker.display(),
            watchdog_pid.display(),
            watchdog_pid.display(),
            watchdog_pid.display(),
        ),
    );
    let bridge = crate::agy::Bridge::new(sleep_script.clone(), false, true);
    let bridge_children = bridge.children();
    let bridge_shutdown = bridge.shutdown_flag();
    let worker_script = sleep_script.clone();
    let handle = std::thread::spawn(move || {
        let cancel = AtomicBool::new(false);
        run_usage(&worker_script, &cancel, &bridge_shutdown, &bridge_children)
    });
    let wait_deadline = Instant::now() + Duration::from_secs(5);
    let mut gpid = None;
    while Instant::now() < wait_deadline {
        if let Some(pid) = std::fs::read_to_string(&watchdog_pid)
            .ok()
            .and_then(|s| s.trim().parse::<libc::pid_t>().ok())
        {
            gpid = Some(pid);
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let gpid = gpid.expect("watchdog grandchild did not start");
    let killed_at = Instant::now();
    bridge.kill_children();
    assert_eq!(handle.join().unwrap(), Err(LiveAgyFailure::Failed));
    assert!(killed_at.elapsed() < Duration::from_secs(2));
    assert!(wait_process_gone(gpid));
    assert!(!watchdog_marker.exists());

    let late_pid = root.path().join("late-grandchild.pid");
    let late_script = fake_agy(
        root.path(),
        &format!(
            "#!/bin/sh\necho $$ > '{}.tmp' && mv '{}.tmp' '{}'\n/bin/sleep 60\n",
            late_pid.display(),
            late_pid.display(),
            late_pid.display(),
        ),
    );
    assert_eq!(
        run_usage(&late_script, &cancel, &shutdown, &bridge.children()),
        Err(LiveAgyFailure::Failed)
    );
    if let Ok(text) = std::fs::read_to_string(&late_pid)
        && let Ok(pid) = text.trim().parse::<libc::pid_t>()
    {
        assert!(wait_process_gone(pid));
    }
}

#[test]
fn duplicate_window_has_no_confirmable_reset() {
    let payload = serde_json::json!({"status":"SUCCESS","num_turns":0,"command":{"data":{"groups":[{"name":"Gemini Models","buckets":[{"window":"5h","reset_time":"2026-12-17T18:02:19Z"},{"window":"5h","reset_time":"2026-12-17T18:02:19Z"}]}]}}});
    let snapshot = parse_usage(payload.to_string().as_bytes(), SystemTime::now()).unwrap();
    assert_eq!(snapshot.groups[0].buckets[0].reset_at, None);
}

#[test]
fn fifth_bucket_cannot_invalidate_first_four() {
    let payload = json!({"status":"SUCCESS","num_turns":0,"command":{"data":{"groups":[
        {"name":"Gemini Models","buckets":[
            {"window":"5h","reset_time":"2027-01-01T00:00:00Z"},
            {"window":"weekly"}, {"window":"monthly"}, {"window":"daily"},
            {"window":"5h","reset_time":"2027-01-01T00:00:00Z"}
        ]}
    ]}}});
    let snapshot = parse_usage(payload.to_string().as_bytes(), SystemTime::UNIX_EPOCH).unwrap();
    assert_eq!(snapshot.groups[0].buckets.len(), 4);
    assert!(snapshot.groups[0].buckets[0].reset_at.is_some());
}
