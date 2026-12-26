use super::*;
use crate::tui::input::script::{Script, interrupt, key};

#[test]
fn handoff_and_exit_turn_off_the_modes_that_reentry_turns_on() {
    let mut output = Vec::new();
    leave_dashboard(&mut output).unwrap();
    assert!(output.starts_with(b"\x1b[?2004l\x1b[?1004l"));
    assert!(output.ends_with(b"\x1b[?1049l"));
    output.clear();
    enter_dashboard(&mut output).unwrap();
    assert!(output.starts_with(b"\x1b[?1049h"));
    assert!(output.ends_with(b"\x1b[?1004h\x1b[?2004h"));
    output.clear();
    crate::tui::input::restore_screen(&mut output, true);
    assert!(output.ends_with(b"\x1b[?25h\x1b[?1049l"));
    assert!(output.starts_with(b"\x1b[?2004l\x1b[?1004l"));
}

#[test]
fn copy_failure_closes_sequence_requests_redraw_and_is_not_retried() {
    struct Partial {
        bytes: Vec<u8>,
        failed: bool,
    }
    impl std::io::Write for Partial {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            if !self.failed && !self.bytes.is_empty() {
                self.failed = true;
                return Err(std::io::Error::other("write failure"));
            }
            let count = if self.failed {
                bytes.len()
            } else {
                bytes.len().min(3)
            };
            self.bytes.extend_from_slice(&bytes[..count]);
            Ok(count)
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut selection = crate::tui::monitor_selection::MonitorSelection::default();
    selection.pending = Some("hello".into());
    let mut output = Partial {
        bytes: Vec::new(),
        failed: false,
    };
    assert!(selection.send_pending(&mut output));
    assert_eq!(output.bytes, b"\x1b]5\x1b\\");
    assert_eq!(selection.notice(), Some("Copy request failed"));
    assert!(!selection.send_pending(&mut output));
    assert_eq!(output.bytes, b"\x1b]5\x1b\\");
}

#[test]
fn foreground_errors_remain_identifiable_when_wrapped_in_io_error() {
    let error = std::io::Error::other("foreground unavailable");
    let error = anyhow::Error::from(std::io::Error::other(HandoffError::Terminal(error)));
    assert!(matches!(
        handoff_error(&error),
        Some(HandoffError::Terminal(_))
    ));
    let error = anyhow::Error::from(unless_stopped(|| true, || Ok(())).unwrap_err());
    assert!(matches!(handoff_error(&error), Some(HandoffError::Stopped)));
    assert!(handoff_error(&anyhow::anyhow!("other error")).is_none());
}

#[test]
fn a_signal_right_after_the_check_does_not_end_the_handoff_in_raw_mode() {
    let mut reads = [false, true].into_iter();
    let result = unless_stopped(|| reads.next().unwrap(), || panic!("left raw mode"));
    assert!(result.is_ok());
    let mut left = false;
    let leave = || {
        left = true;
        Ok(())
    };
    assert!(unless_stopped(|| true, leave).is_err() && left);
}

#[cfg(unix)]
#[test]
fn handoff_restores_attributes_before_returning_or_reporting_foreground_failure() {
    struct Fake {
        steps: Vec<&'static str>,
        fail_take: bool,
    }
    impl TerminalOps for Fake {
        type Saved = ();
        fn save(&mut self) -> std::io::Result<()> {
            self.steps.push("save");
            Ok(())
        }
        fn give(&mut self) -> std::io::Result<()> {
            self.steps.push("give");
            Ok(())
        }
        fn wait(&mut self) -> Finished {
            self.steps.push("wait");
            Finished::failed("done")
        }
        fn take(&mut self) -> std::io::Result<()> {
            self.steps.push("take");
            if self.fail_take {
                Err(std::io::Error::other("take failed"))
            } else {
                Ok(())
            }
        }
        fn restore(&mut self, _: ()) -> std::io::Result<()> {
            self.steps.push("restore");
            Ok(())
        }
    }
    for fail_take in [false, true] {
        let mut terminal = Fake {
            steps: Vec::new(),
            fail_take,
        };
        let result = terminal_handoff(&mut terminal);
        assert_eq!(result.is_err(), fail_take);
        assert_eq!(terminal.steps, ["save", "give", "wait", "take", "restore"]);
    }
}

fn done(ok: bool, warned: bool) -> Finished {
    Finished {
        ok,
        warned,
        summary: "done".into(),
    }
}

fn shown(finished: &Finished, returns_on_success: bool, input: &mut Script) -> (bool, bool) {
    shown_until(finished, returns_on_success, input, false)
}

fn shown_until(
    finished: &Finished,
    returns_on_success: bool,
    input: &mut Script,
    signalled: bool,
) -> (bool, bool) {
    let signal = AtomicBool::new(signalled);
    let mode = HandoffMode {
        returns_on_success,
        ..Default::default()
    };
    let mut output = Vec::new();
    let interrupted = show_result(&mut output, "Remove", finished, mode, &signal, input).unwrap();
    let text = String::from_utf8(output).unwrap();
    assert!(text.starts_with("\u{1b}[?2004h") && text.contains("Remove: "));
    (text.contains("Press Enter"), interrupted)
}

#[test]
fn handoff_result_needs_a_new_key_unless_a_success_returns() {
    use crossterm::event::KeyCode::{Char, Enter};
    for (finished, returns, asks) in [
        (done(true, false), true, false),
        (done(true, true), true, true),
        (done(false, false), true, true),
        (done(true, false), false, true),
    ] {
        let early = [0, 0, 100].map(|at| (at, key(Enter)));
        let later = [(400, key(Char('x'))), (500, key(Enter))];
        let mut input = Script::new(early.into_iter().chain(later));
        assert_eq!(shown(&finished, returns, &mut input), (asks, false));
        assert_eq!(input.left(), if asks { 0 } else { 2 });
    }
}

#[test]
fn interrupt_at_the_end_of_a_handoff_is_kept() {
    use crossterm::event::KeyCode::Enter;
    for (finished, at) in [
        (done(true, false), 0),
        (done(false, false), 0),
        (done(false, false), 900),
    ] {
        let mut input = Script::new([(0, key(Enter)), (at, interrupt())]);
        assert!(shown(&finished, true, &mut input).1);
    }
}

#[test]
fn flood_at_the_end_of_a_handoff_cannot_dismiss_its_result() {
    use crossterm::event::KeyCode::Enter;
    let flood = || (0..2500).map(|at| (at, key(Enter)));
    let later = [(2600, key(Enter)), (3000, key(Enter)), (3100, key(Enter))];
    let mut input = Script::new(flood().chain(later));
    assert_eq!(shown(&done(false, false), true, &mut input), (true, false));
    assert_eq!(input.left(), 1);

    let mut input = Script::new(flood().take(1500).chain([(1500, interrupt())]));
    assert_eq!(shown(&done(false, false), true, &mut input), (false, true));

    let mut input = Script::new(flood());
    let stopped = shown_until(&done(false, false), true, &mut input, true);
    assert_eq!(stopped, (false, true));
    assert!(input.elapsed() <= Duration::from_millis(1010));
    let stopped = shown_until(&done(false, false), true, &mut Script::new([]), true);
    assert_eq!(stopped, (true, true));
}

#[cfg(unix)]
#[test]
fn only_the_named_exit_status_is_a_warning() {
    let mode = HandoffMode {
        warning: Some((3, "skipped")),
        ..Default::default()
    };
    let read = |mode: HandoffMode, code| {
        let finished = mode.finish(Some(code));
        (finished.ok, finished.warned)
    };
    assert_eq!(read(mode, 3), (true, true));
    assert_eq!(read(mode, 0), (true, false));
    assert_eq!(read(mode, 1), (false, false));
    assert_eq!(read(HandoffMode::default(), 3), (false, false));
}

#[test]
fn output_loses_escape_sequences_and_control_characters() {
    let text = clean(b"\x1b[32mgreen\x1b[0m\r\nnext\x07\tok\xe2\x80\xae\n\xff");
    assert_eq!(text, "green\nnextok\n\u{fffd}");
}

#[cfg(unix)]
fn shell(script: &str, timeout: Duration) -> Finished {
    capture(
        Path::new("/bin/sh"),
        &["-c".into(), script.into()],
        timeout,
        &AtomicBool::new(false),
    )
}

#[cfg(unix)]
#[test]
fn capture_reports_success_and_failure_with_the_last_line() {
    let ok = shell("printf 'first\\nRemoved backup.\\n'", CAPTURE_TIMEOUT);
    assert_eq!(
        ok,
        Finished {
            ok: true,
            warned: false,
            summary: "Removed backup.".into()
        }
    );
    let failed = shell(
        "printf 'out\\n'; printf 'Error: \\033[31mkept\\n' >&2; exit 3",
        CAPTURE_TIMEOUT,
    );
    assert!(!failed.ok);
    assert_eq!(failed.summary, "kept");
    let missing = capture(
        Path::new("/nonexistent/duolane"),
        &[],
        CAPTURE_TIMEOUT,
        &AtomicBool::new(false),
    );
    assert!(!missing.ok && missing.summary.starts_with("could not start"));
}

#[cfg(unix)]
#[test]
fn a_captured_command_keeps_its_children_in_the_group_the_monitor_kills() {
    let marked = shell("printf %s \"$DUOLANE_HANDOFF\"", CAPTURE_TIMEOUT);
    assert!(marked.ok && marked.summary == std::process::id().to_string());
}

#[cfg(unix)]
#[test]
fn capture_stops_a_command_that_hangs_or_floods() {
    let started = std::time::Instant::now();
    let hung = shell("sleep 30 & sleep 30", Duration::from_millis(200));
    assert_eq!(hung.summary, "timed out after 0s");
    assert!(!hung.ok && started.elapsed() < Duration::from_secs(10));
    let flood = shell("yes 0123456789abcdef", CAPTURE_TIMEOUT);
    assert_eq!(flood.summary, "stopped after 64 KiB of output");
    assert!(!flood.ok);
}

#[cfg(unix)]
#[test]
fn capture_times_out_when_an_escaped_descendant_holds_output() {
    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("escaped");
    let script = format!(
        "/usr/bin/perl -MPOSIX -e 'pipe(R,W); if (fork) {{ sysread(R,$x,1); exit }} POSIX::setsid(); open(my $f,\">\",$ARGV[0]) or die; print $f $$; close($f); syswrite(W,chr(120)); sleep 20' '{}'",
        marker.display()
    );
    let started = std::time::Instant::now();
    let result = shell(&script, Duration::from_secs(2));
    let elapsed = started.elapsed();
    let pid = std::fs::read_to_string(&marker)
        .ok()
        .and_then(|s| s.trim().parse::<libc::pid_t>().ok());
    if let Some(pid) = pid {
        unsafe {
            libc::kill(pid, libc::SIGKILL);
        }
    }
    assert!(
        pid.is_some(),
        "escaped descendant did not start before timeout"
    );
    assert!(!result.ok);
    assert_eq!(result.summary, "timed out after 2s");
    assert!(elapsed < Duration::from_secs(10));
}

#[cfg(unix)]
#[test]
fn capture_rejects_excess_output_from_exited_child() {
    let result = shell("head -c 65537 /dev/zero", CAPTURE_TIMEOUT);
    assert!(!result.ok);
}

#[cfg(unix)]
#[test]
fn capture_reaches_a_member_that_joins_after_the_first_kill() {
    let late = crate::process_group::probe::LateMembers::join(1);
    assert!(shell("exit 0", CAPTURE_TIMEOUT).ok);
    late.assert_killed();
}

#[cfg(unix)]
const NEVER: Duration = Duration::from_secs(3600);

#[cfg(unix)]
fn wait_for(script: &str, closed: bool, signals: usize, grace: Duration) -> String {
    use crate::tui::{Stop, StopSignals};
    let mut command = std::process::Command::new("/bin/sh");
    command.args(["-c", script]);
    let mut child = crate::process_group::Children::of_process()
        .spawn(command.stdout(std::process::Stdio::piped()))
        .unwrap();
    let mut stdout = child.stdout().unwrap();
    std::io::Read::read_exact(&mut stdout, &mut [0; 6]).unwrap();
    let pid = rustix::process::Pid::from_raw(child.id() as i32).unwrap();
    let (send, done) = mpsc::channel();
    std::thread::spawn(move || {
        let received = StopSignals::new();
        for _ in 0..signals {
            received.signal(Stop::Asked);
        }
        let watch = Watch {
            closed: &|| closed,
            signals: &received,
            grace,
        };
        let finished = continue_until_exit(pid, HandoffMode::default(), &watch);
        send.send((finished.summary, received.requested.into_inner()))
    });
    let (summary, requested) = done
        .recv_timeout(crate::test_watchdog::TEST_WATCHDOG)
        .unwrap();
    assert_eq!(requested, closed || signals > 0);
    summary
}

#[cfg(unix)]
#[test]
fn handoff_wait_continues_a_stopped_child() {
    let summary = wait_for("echo ready; kill -STOP $$; exit 3", false, 0, NEVER);
    assert_eq!(summary, "failed with exit status 3");
}

#[cfg(unix)]
#[test]
fn a_first_signal_asks_the_child_and_anything_more_ends_the_wait() {
    let obeys = "trap 'exit 4' TERM; echo ready; while :; do sleep 0.01; done";
    let ignores = "trap '' TERM; echo ready; exec sleep 90";
    assert_eq!(
        wait_for(obeys, false, 1, NEVER),
        "failed with exit status 4"
    );
    let brief = Duration::from_millis(1);
    for (closed, signals, grace) in [(false, 1, brief), (false, 2, NEVER), (true, 0, NEVER)] {
        assert_eq!(
            wait_for(ignores, closed, signals, grace),
            "stopped with the proxy"
        );
    }
}

#[cfg(unix)]
#[test]
fn stopping_runner_stops_and_reaps_child() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("pid");
    let script = format!(
        "printf '%s' $$ > '{0}.tmp' && /bin/mv '{0}.tmp' '{0}' && exec sleep 30",
        path.display()
    );
    let mut runner = Runner::default();
    assert!(runner.start("sleep".into(), move |cancel| capture(
        Path::new("/bin/sh"),
        &["-c".into(), script],
        CAPTURE_TIMEOUT,
        &cancel
    )));
    let start = std::time::Instant::now();
    while !path.exists() && start.elapsed() < crate::test_watchdog::TEST_WATCHDOG {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(path.exists(), "child did not start");
    let pid: i32 = std::fs::read_to_string(path).unwrap().parse().unwrap();
    let started = std::time::Instant::now();
    runner.stop();
    assert!(started.elapsed() < Duration::from_secs(2));
    let exists = unsafe { libc::kill(pid, 0) } == 0;
    if exists {
        unsafe { libc::kill(-pid, libc::SIGKILL) };
    }
    assert!(!exists);
}

#[test]
fn runner_runs_one_action_at_a_time_and_returns_its_result() {
    let mut runner = Runner::default();
    let (release, gate) = mpsc::channel::<()>();
    assert!(runner.start("Remove backup".into(), move |_| {
        let _ = gate.recv();
        Finished {
            ok: true,
            warned: false,
            summary: "done".into(),
        }
    }));
    assert_eq!(runner.running(), Some("Remove backup"));
    assert!(!runner.start("Remove other".into(), |_| panic!("second action started")));
    assert!(runner.poll().is_none());
    release.send(()).unwrap();
    let finished = loop {
        if let Some(finished) = runner.poll() {
            break finished;
        }
        std::thread::sleep(Duration::from_millis(2));
    };
    assert_eq!(finished.0, "Remove backup");
    assert!(finished.1.ok && runner.running().is_none());
}

#[test]
fn unavailable_terminal_refuses_before_leaving_dashboard() {
    let result = with_terminal(
        || Err::<(), _>(std::io::Error::other("no terminal")),
        |_| panic!("dashboard left"),
    )
    .unwrap()
    .0;
    assert!(!result.ok && result.summary.contains("terminal unavailable"));
}

#[cfg(unix)]
#[test]
#[ignore]
fn handoff_terminal_probe() {
    use std::os::fd::AsFd;
    use std::os::unix::fs::MetadataExt;
    let given = open_terminal().unwrap().metadata().unwrap().rdev();
    let alias = std::fs::metadata("/dev/tty").unwrap().rdev();
    let stdout = std::io::stdout().as_fd().try_clone_to_owned().unwrap();
    assert!(given != alias && given == std::fs::File::from(stdout).metadata().unwrap().rdev());
}

#[cfg(unix)]
#[test]
#[ignore]
fn handoff_kill_probe() {
    let late = crate::process_group::probe::LateMembers::join_after_exit(1);
    let terminal = open_terminal().unwrap();
    let finished = handoff(
        Path::new("/bin/sh"),
        &["-c".into(), "exit 0".into()],
        &terminal,
        HandoffMode::default(),
    )
    .unwrap();
    assert!(finished.ok);
    assert_eq!(late.count(), 1);
    late.assert_killed();
}

#[cfg(unix)]
#[test]
#[ignore]
fn handoff_stderr_probe() {
    use std::io::IsTerminal;
    let terminal = open_terminal().unwrap();
    let on_terminal = |terminal_stderr| {
        let mode = HandoffMode {
            terminal_stderr,
            ..Default::default()
        };
        let args = ["-c".into(), "test -t 0 && test -t 2".into()];
        let finished = handoff(Path::new("/bin/sh"), &args, &terminal, mode);
        finished.unwrap().ok
    };
    assert!(!std::io::stderr().is_terminal());
    assert!(on_terminal(true) && !on_terminal(false));
}

#[cfg(unix)]
#[test]
#[ignore]
fn background_restore_probe() {
    use rustix::termios::{LocalModes, tcgetattr, tcsetpgrp};
    let terminal = std::io::stdin();
    let canonical = || {
        let modes = tcgetattr(&terminal).unwrap();
        modes.local_modes.contains(LocalModes::ICANON)
    };
    crossterm::terminal::enable_raw_mode().unwrap();
    assert!(!canonical());
    let other = crate::process_group::Children::of_process()
        .spawn(std::process::Command::new("/bin/sleep").arg("90"))
        .unwrap();
    let foreground = |id: u32| {
        let _blocked = SigttouGuard::new();
        tcsetpgrp(
            &terminal,
            rustix::process::Pid::from_raw(id as i32).unwrap(),
        )
        .unwrap();
    };
    foreground(other.id());
    crate::tui::input::restore_terminal(&mut Vec::new(), true);
    let restored = canonical();
    foreground(std::process::id());
    assert!(restored);
}

#[cfg(unix)]
#[test]
fn a_dashboard_in_the_background_restores_the_terminal() {
    run_handoff_terminal_probe("background_restore_probe", false, false);
}

#[cfg(unix)]
#[test]
fn handoff_kills_the_group_before_reaping() {
    run_handoff_terminal_probe("handoff_kill_probe", false, false);
}

#[cfg(unix)]
#[test]
fn handoff_gives_the_terminal_device_instead_of_the_dev_tty_alias() {
    run_handoff_terminal_probe("handoff_terminal_probe", false, false);
}

#[cfg(unix)]
#[test]
fn handoff_skips_stdin_opened_through_dev_tty() {
    run_handoff_terminal_probe("handoff_terminal_probe", true, false);
}

#[cfg(unix)]
pub(in crate::tui) fn run_handoff_terminal_probe(
    probe: &str,
    alias_stdin: bool,
    stderr_elsewhere: bool,
) {
    use std::io::Read;
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::process::CommandExt;
    let (master, slave) = unsafe {
        let mut master = -1;
        let mut slave = -1;
        assert_eq!(
            libc::openpty(
                &mut master,
                &mut slave,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            ),
            0
        );
        let master = std::fs::File::from_raw_fd(master);
        let slave = std::fs::File::from_raw_fd(slave);
        assert_eq!(
            libc::fcntl(master.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC),
            0
        );
        assert_eq!(
            libc::fcntl(slave.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC),
            0
        );
        (master, slave)
    };
    let mut command = std::process::Command::new(std::env::current_exe().unwrap());
    command
        .env_clear()
        .args(["--exact", "--ignored"])
        .arg(format!("tui::actions::tests::{probe}"));
    unsafe {
        command.pre_exec(move || {
            if libc::setsid() < 0 {
                return Err(std::io::Error::last_os_error());
            }
            let fd = slave.as_raw_fd();
            if libc::ioctl(fd, libc::TIOCSCTTY as _, 0) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            for target in 0..3 {
                if libc::dup2(fd, target) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
            }
            if alias_stdin {
                let alias = libc::open(c"/dev/tty".as_ptr(), libc::O_RDWR);
                if alias < 0 || libc::dup2(alias, 0) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
            }
            if stderr_elsewhere {
                let null = libc::open(c"/dev/null".as_ptr(), libc::O_WRONLY);
                if null < 0 || libc::dup2(null, 2) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
            }
            Ok(())
        });
    }
    let mut child = command.spawn().unwrap();
    drop(command);
    let drain = std::thread::spawn(move || {
        let mut master = master;
        let _ = master.read_to_end(&mut Vec::new());
    });
    let status = child.wait().unwrap();
    drop(drain);
    assert!(status.success());
}
