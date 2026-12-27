use super::*;
use crate::process_group::probe::LateMembers;
use serde_json::json;
use std::os::unix::fs::PermissionsExt;

fn fake_agy(dir: &Path, body: &str) -> PathBuf {
    let program = dir.join("agy");
    std::fs::write(&program, body).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    program
}

const WATCHDOG: Duration = Duration::from_secs(60);

fn grandchild_agy(dir: &Path, after_ready: &str) -> (PathBuf, PathBuf) {
    let ready = dir.join("grandchild.pid");
    let path = ready.display();
    let program = fake_agy(
        dir,
        &format!(
            "#!/bin/sh\n/bin/sleep 90 &\necho $! > '{path}.tmp' && /bin/mv '{path}.tmp' '{path}'\n{after_ready}\nwait\n"
        ),
    );
    (program, ready)
}

fn read_pid(path: &Path) -> libc::pid_t {
    std::fs::read_to_string(path)
        .unwrap()
        .trim()
        .parse()
        .unwrap()
}

fn wait_ready<T>(ready: &Path, worker: &std::thread::JoinHandle<T>) -> libc::pid_t {
    let started = Instant::now();
    while !ready.exists() {
        assert!(!worker.is_finished(), "run ended before the grandchild");
        assert!(started.elapsed() < WATCHDOG, "grandchild did not start");
        std::thread::sleep(Duration::from_millis(10));
    }
    read_pid(ready)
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
fn usage_runs_usage_json_in_an_empty_directory() {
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
    let usage = run_usage_with_timeout(&ok_script, WATCHDOG, &cancel).unwrap();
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
}

#[test]
fn nonzero_exit_fails_the_run() {
    let root = tempfile::tempdir().unwrap();
    let cancel = AtomicBool::new(false);
    let fail_script = fake_agy(
        root.path(),
        r##"#!/bin/sh
printf '%s' '{"status":"SUCCESS","num_turns":0,"command":{"data":{"groups":[{"name":"Gemini"}]}}}'
exit 1
"##,
    );
    assert_eq!(
        run_usage_with_timeout(&fail_script, WATCHDOG, &cancel),
        Err(LiveAgyFailure::Failed)
    );
}

#[test]
fn expired_run_times_out_and_kills_the_process_group() {
    let root = tempfile::tempdir().unwrap();
    let cancel = AtomicBool::new(false);
    let shutdown = AtomicBool::new(false);
    let children = Default::default();
    let (script, ready) = grandchild_agy(root.path(), "");
    let now = || {
        let skip = if ready.exists() {
            WATCHDOG * 2
        } else {
            Duration::ZERO
        };
        Instant::now() + skip
    };
    let hooks = Hooks {
        now: &now,
        ..Hooks::REAL
    };
    let started = Instant::now();
    assert_eq!(
        run_usage_with(&script, WATCHDOG, &cancel, &shutdown, &children, hooks),
        Err(LiveAgyFailure::TimedOut)
    );
    assert!(started.elapsed() < WATCHDOG);
    assert!(wait_process_gone(read_pid(&ready)));
}

fn finished_run(late: impl FnOnce() -> LateMembers) {
    let root = tempfile::tempdir().unwrap();
    let cancel = AtomicBool::new(false);
    let script = fake_agy(
        root.path(),
        r##"#!/bin/sh
printf '%s' '{"status":"SUCCESS","num_turns":0,"command":{"data":{"groups":[{"name":"Gemini"}]}}}'
"##,
    );
    let late = late();
    run_usage_with_timeout(&script, WATCHDOG, &cancel).unwrap();
    late.assert_killed();
}

#[test]
fn finished_run_reaches_a_member_that_joins_after_the_first_kill() {
    finished_run(|| LateMembers::join(1));
}

#[test]
fn finished_run_kills_again_after_the_leader_exits() {
    finished_run(|| LateMembers::join_after_exit(1));
}

#[test]
fn output_over_cap_fails_and_kills_the_process_group() {
    let root = tempfile::tempdir().unwrap();
    let cancel = AtomicBool::new(false);
    let (script, ready) = grandchild_agy(
        root.path(),
        "/usr/bin/python3 -c 'import sys; sys.stdout.write(\"a\" * 65537)'",
    );
    assert_eq!(
        run_usage_with_timeout(&script, WATCHDOG, &cancel),
        Err(LiveAgyFailure::OutputTooLarge)
    );
    assert!(wait_process_gone(read_pid(&ready)));
}

#[test]
fn cancel_fails_the_run_and_kills_the_process_group() {
    let root = tempfile::tempdir().unwrap();
    let (script, ready) = grandchild_agy(root.path(), "");
    let cancel = std::sync::Arc::new(AtomicBool::new(false));
    let worker_cancel = cancel.clone();
    let worker =
        std::thread::spawn(move || run_usage_with_timeout(&script, WATCHDOG, &worker_cancel));
    let grandchild = wait_ready(&ready, &worker);
    cancel.store(true, Ordering::Release);
    assert_eq!(worker.join().unwrap(), Err(LiveAgyFailure::Failed));
    assert!(wait_process_gone(grandchild));
}

#[test]
#[ignore]
fn bridge_env_and_closed_stdin_probe() {
    let program = PathBuf::from(std::env::var_os("TEST_AGY_PROGRAM").unwrap());
    let cancel = AtomicBool::new(false);
    let usage = run_usage_with_timeout(&program, WATCHDOG, &cancel).unwrap();
    assert_eq!(usage.groups[0].name, "EnvOk");
}

#[test]
fn runner_uses_bridge_env_and_closed_stdin() {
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
    let inherited_stdin = root.path().join("stdin");
    std::fs::write(&inherited_stdin, "must-not-be-read").unwrap();
    let status = Command::new(std::env::current_exe().unwrap())
        .env_clear()
        .env("HOME", root.path())
        .env("TMPDIR", root.path())
        .env("PATH", &joined_path)
        .env("UNRELATED_SECRET", "must-not-leak")
        .env("TEST_AGY_PROGRAM", &env_script)
        .stdin(std::fs::File::open(&inherited_stdin).unwrap())
        .args([
            "--exact",
            "--ignored",
            "agy::live_usage::tests::bridge_env_and_closed_stdin_probe",
        ])
        .status()
        .unwrap();
    assert!(status.success());
}

#[test]
fn output_of_exactly_64_kib_is_accepted() {
    let root = tempfile::tempdir().unwrap();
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
    let usage = run_usage_with_timeout(&exact_cap_script, WATCHDOG, &cancel).unwrap();
    assert_eq!(usage.groups[0].name, "Exact64K");
}

#[test]
fn proc_stat_state_reads_state_after_last_paren() {
    assert_eq!(proc_stat_state("12345 (sh) Z 1 12344 12344"), Some('Z'));
    assert_eq!(proc_stat_state("12345 (a (b) c) Z 1 12344"), Some('Z'));
    assert_eq!(proc_stat_state("12345 (sleep) S 1 12344"), Some('S'));
    assert_eq!(proc_stat_state("malformed"), None);
}

#[test]
fn expired_deadline_fails_before_setup() {
    let cancel = AtomicBool::new(false);
    let shutdown = AtomicBool::new(false);
    let children = Default::default();
    let set_up = std::cell::Cell::new(false);
    let after_setup = || set_up.set(true);
    let hooks = Hooks {
        after_setup: &after_setup,
        ..Hooks::REAL
    };
    assert_eq!(
        run_usage_with(
            Path::new("/nonexistent-agy-binary"),
            Duration::ZERO,
            &cancel,
            &shutdown,
            &children,
            hooks,
        ),
        Err(LiveAgyFailure::TimedOut)
    );
    assert!(!set_up.get());
}

#[test]
fn deadline_passing_during_setup_prevents_the_spawn() {
    let cancel = AtomicBool::new(false);
    let shutdown = AtomicBool::new(false);
    let children = Default::default();
    let start = Instant::now();
    let skip = std::cell::Cell::new(Duration::ZERO);
    let spawned = std::cell::Cell::new(false);
    let now = || start + skip.get();
    let after_setup = || skip.set(WATCHDOG * 2);
    let before_spawn = || spawned.set(true);
    let hooks = Hooks {
        now: &now,
        after_setup: &after_setup,
        before_spawn: &before_spawn,
    };
    assert_eq!(
        run_usage_with(
            Path::new("/nonexistent-agy-binary"),
            WATCHDOG,
            &cancel,
            &shutdown,
            &children,
            hooks,
        ),
        Err(LiveAgyFailure::TimedOut)
    );
    assert!(!spawned.get());
}

#[test]
fn shutdown_during_setup_prevents_the_spawn() {
    let cancel = AtomicBool::new(false);
    let shutdown = AtomicBool::new(false);
    let children = Default::default();
    let spawned = std::cell::Cell::new(false);
    let after_setup = || shutdown.store(true, Ordering::Release);
    let before_spawn = || spawned.set(true);
    let hooks = Hooks {
        after_setup: &after_setup,
        before_spawn: &before_spawn,
        ..Hooks::REAL
    };
    assert_eq!(
        run_usage_with(
            Path::new("/nonexistent-agy-binary"),
            WATCHDOG,
            &cancel,
            &shutdown,
            &children,
            hooks,
        ),
        Err(LiveAgyFailure::Failed)
    );
    assert!(!spawned.get());
}

#[test]
fn killing_bridge_children_ends_a_running_usage() {
    let root = tempfile::tempdir().unwrap();
    let (script, ready) = grandchild_agy(root.path(), "");
    let bridge = crate::agy::Bridge::new(script.clone(), false, true);
    let children = bridge.children();
    let worker = std::thread::spawn(move || {
        let cancel = AtomicBool::new(false);
        let shutdown = AtomicBool::new(false);
        run_usage_with(
            &script,
            WATCHDOG,
            &cancel,
            &shutdown,
            &children,
            Hooks::REAL,
        )
    });
    let grandchild = wait_ready(&ready, &worker);
    bridge.kill_children();
    assert_eq!(worker.join().unwrap(), Err(LiveAgyFailure::Failed));
    assert!(wait_process_gone(grandchild));
}

#[test]
fn usage_started_after_children_are_killed_fails() {
    let root = tempfile::tempdir().unwrap();
    let cancel = AtomicBool::new(false);
    let shutdown = AtomicBool::new(false);
    let script = fake_agy(root.path(), "#!/bin/sh\nexec /bin/sleep 90\n");
    let bridge = crate::agy::Bridge::new(script.clone(), false, true);
    bridge.kill_children();
    assert_eq!(
        run_usage_with(
            &script,
            WATCHDOG,
            &cancel,
            &shutdown,
            &bridge.children(),
            Hooks::REAL,
        ),
        Err(LiveAgyFailure::Failed)
    );
    let waited = unsafe { libc::waitpid(-1, std::ptr::null_mut(), libc::WNOHANG) };
    let error = std::io::Error::last_os_error().raw_os_error();
    assert_eq!((waited, error), (-1, Some(libc::ECHILD)));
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

#[test]
fn standalone_usage_joins_one_child_for_overlapping_callers() {
    let dir = tempfile::tempdir().unwrap();
    let count = dir.path().join("count");
    let payload = json!({
        "status": "SUCCESS",
        "num_turns": 0,
        "command": {"name": "usage", "data": {"groups": [
            {"name": "Gemini Models", "buckets": [{"window": "5h", "remaining_fraction": 0.5}]}
        ]}}
    });
    let script = fake_agy(
        dir.path(),
        &format!(
            "#!/bin/sh\necho run >> '{}'\n/bin/sleep 0.2\nprintf '%s' '{}'\n",
            count.display(),
            payload
        ),
    );
    let first = {
        let script = script.clone();
        std::thread::spawn(move || run_usage_standalone(&script))
    };
    let deadline = Instant::now() + Duration::from_secs(5);
    while !count.exists() {
        assert!(Instant::now() < deadline, "fake agy did not start");
        std::thread::sleep(Duration::from_millis(5));
    }
    let second = run_usage_standalone(&script);
    let first = first.join().unwrap();
    assert!(first.is_ok() && second.is_ok());
    let runs = std::fs::read_to_string(&count).unwrap();
    assert_eq!(runs.lines().count(), 1);
    assert_eq!(first.unwrap().groups[0].name, "Gemini Models");
}
