use std::io::{self, Read, Write};
use std::os::fd::AsFd;
use std::os::unix::fs::MetadataExt;
use std::path::PathBuf;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU8, Ordering},
};
use std::time::Duration;

use anyhow::{Result, anyhow, bail};
use clap::Subcommand;
use serde_json::Value;

use super::{
    hub::{Request, ReviewPolicy},
    local,
    local::Workspace,
    mcp, notify,
    printable::{safe_text, write_json},
    wait,
};
use crate::tui::Tty;

#[derive(Debug, clap::Args)]
pub struct Args {
    #[arg(
        long,
        global = true,
        value_name = "PATH",
        help = "Workspace directory (default: current directory)"
    )]
    workspace: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    #[command(about = "Run the Antigravity bridge")]
    Serve {
        #[arg(long, help = "Review each permission request on this terminal")]
        review: bool,
        #[arg(long, value_parser = clap::value_parser!(u64).range(0..=86400), help = "Default turn timeout in seconds (0 means unlimited)")]
        turn_timeout_secs: Option<u64>,
        #[arg(long, value_parser = clap::value_parser!(u64).range(0..=86400), help = "Turn timeout ceiling in seconds (0 means unlimited)")]
        max_turn_timeout_secs: Option<u64>,
    },
    #[command(about = "List workspace sessions")]
    List {
        #[arg(long, help = "Continue from a session-list cursor")]
        cursor: Option<String>,
    },
    #[command(about = "Create a workspace session")]
    Create,
    #[command(about = "Load a saved session")]
    Load { session_id: String },
    #[command(about = "Resume a saved session")]
    Resume { session_id: String },
    #[command(about = "Send a message read from stdin")]
    Send {
        session_id: String,
        #[arg(long, help = "Select an advertised session model")]
        model: Option<String>,
        #[arg(
            long,
            value_name = "LEVEL",
            help = "Select reasoning effort; ranked levels automatically downgrade to an offered lower level, never upgrade"
        )]
        effort: Option<String>,
        #[arg(long, help = "Turn timeout in seconds")]
        timeout: Option<u64>,
        #[arg(long, help = "Display events until the turn finishes")]
        wait: bool,
        #[arg(long, help = "Reject permission requests during this review turn")]
        review_turn: bool,
    },
    #[command(about = "Read task events and status")]
    Status {
        task_id: String,
        #[arg(long, help = "Continue from an event cursor")]
        cursor: Option<u64>,
        #[arg(long, value_parser = clap::value_parser!(u64).range(0..=60), help = "Wait for task progress in seconds")]
        wait_secs: Option<u64>,
        #[arg(long, help = "Omit events and wait for completion")]
        no_events: bool,
        #[arg(long, help = "Include the initial prompt once sent")]
        include_prompt: bool,
    },
    #[command(about = "Wait for a task to finish")]
    Wait {
        task_id: String,
        #[arg(
            long,
            value_name = "N",
            value_parser = clap::value_parser!(u64).range(1..=86400),
            help = "Stop waiting after this many seconds"
        )]
        timeout_secs: Option<u64>,
    },
    #[command(about = "Report the end of a task from a Claude Code hook")]
    Notify {
        #[arg(
            long,
            value_name = "N",
            value_parser = clap::value_parser!(u64).range(1..=86400),
            help = "Stop waiting after this many seconds"
        )]
        timeout_secs: Option<u64>,
    },
    #[command(about = "Cancel a task")]
    Cancel { task_id: String },
    #[command(about = "Run the stdio MCP adapter")]
    Mcp,
}

fn print_json(value: &Value) -> Result<()> {
    write_json(io::stdout().lock(), value)
}

async fn wait_for_task(workspace: &Workspace, task_id: String) -> Result<()> {
    let mut cursor = None;
    loop {
        let result = local::request(
            workspace,
            Request::Status {
                task_id: task_id.clone(),
                cursor,
                wait_secs: None,
                include_events: None,
                include_prompt: None,
            },
        )
        .await?;
        if result.get("truncated").and_then(Value::as_bool) == Some(true) {
            eprintln!("Earlier events were truncated");
        }
        if let Some(events) = result.get("events").and_then(Value::as_array) {
            for event in events {
                if let Some(text) = event.get("text").and_then(Value::as_str) {
                    print!("{}", safe_text(text));
                } else {
                    println!("{}", safe_text(&event.to_string()));
                }
            }
            io::stdout().flush()?;
        }
        cursor = result.get("next_cursor").and_then(Value::as_u64);
        let status = result
            .get("status")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("invalid task status"))?;
        if matches!(
            status,
            "completed" | "cancelled" | "timed_out" | "failed" | "cancellation_unconfirmed"
        ) {
            println!("\n{}", safe_text(&result.to_string()));
            if status != "completed" {
                bail!("task did not complete successfully");
            }
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

pub fn run(args: Args, tty: &Tty) -> Result<()> {
    if let Command::Serve {
        review,
        turn_timeout_secs,
        max_turn_timeout_secs,
    } = args.command
    {
        if args.workspace.is_some() {
            bail!("serve does not take --workspace");
        }
        let limits =
            super::limits::Limits::parse(turn_timeout_secs, max_turn_timeout_secs, |name| {
                std::env::var_os(name)
            })?;
        return serve(tty, review, limits);
    }
    if let Command::Wait {
        task_id,
        timeout_secs,
    } = args.command
    {
        let code = wait::run_wait(args.workspace, task_id, timeout_secs);
        if code != 0 {
            std::process::exit(i32::from(code));
        }
        return Ok(());
    }
    if let Command::Notify { timeout_secs } = args.command {
        let code = notify::run_notify(args.workspace, timeout_secs);
        if code != 0 {
            std::process::exit(i32::from(code));
        }
        return Ok(());
    }
    let path = args
        .workspace
        .or_else(|| {
            if matches!(args.command, Command::Mcp) {
                std::env::var_os("CLAUDE_PROJECT_DIR")
                    .filter(|value| !value.is_empty())
                    .map(PathBuf::from)
            } else {
                None
            }
        })
        .map_or_else(std::env::current_dir, Ok)?;
    let workspace = Workspace::resolve(&path)?;
    let command = args.command;
    if matches!(command, Command::Mcp) {
        return mcp::run(workspace, |name| std::env::var_os(name));
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    let (request, wait) = match command {
        Command::List { cursor } => (Request::List { cursor }, false),
        Command::Create => (Request::Create, false),
        Command::Load { session_id } => (Request::Load { session_id }, false),
        Command::Resume { session_id } => (Request::Resume { session_id }, false),
        Command::Send {
            session_id,
            model,
            effort,
            timeout,
            wait,
            review_turn,
        } => {
            let mut bytes = Vec::new();
            io::stdin().lock().take(65537).read_to_end(&mut bytes)?;
            if bytes.len() > 65536 {
                bail!("message exceeds 64 KiB");
            }
            let message = String::from_utf8(bytes).map_err(|_| anyhow!("message must be UTF-8"))?;
            (
                if review_turn {
                    Request::SendReview {
                        session_id,
                        message,
                        model,
                        effort,
                        timeout_secs: timeout,
                        review_policy: Some(ReviewPolicy::ReadOnly),
                    }
                } else {
                    Request::Send {
                        session_id,
                        message,
                        model,
                        effort,
                        timeout_secs: timeout,
                    }
                },
                wait,
            )
        }
        Command::Status {
            task_id,
            cursor,
            wait_secs,
            no_events,
            include_prompt,
        } => (
            Request::Status {
                task_id,
                cursor,
                wait_secs,
                include_events: no_events.then_some(false),
                include_prompt: include_prompt.then_some(true),
            },
            false,
        ),
        Command::Cancel { task_id } => (Request::Cancel { task_id }, false),
        Command::Mcp | Command::Serve { .. } | Command::Wait { .. } | Command::Notify { .. } => {
            unreachable!()
        }
    };
    runtime.block_on(async {
        let result = local::request(&workspace, request).await?;
        if wait {
            let task_id = result
                .get("task_id")
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow!("invalid task handle"))?;
            wait_for_task(&workspace, task_id.to_owned()).await
        } else {
            print_json(&result)
        }
    })
}

fn foreground(terminal: impl AsFd) -> bool {
    rustix::termios::tcgetpgrp(terminal).ok() == Some(rustix::process::getpgrp())
}

fn enable_screen(
    bridge: &super::Bridge,
    interactive: bool,
    foreground_now: impl FnOnce() -> bool,
) -> bool {
    let enabled = interactive && foreground_now();
    if enabled {
        bridge.set_interactive(true);
    }
    enabled
}

fn bind_screen<T, U>(
    bind: impl FnOnce() -> Result<T>,
    setup: impl FnOnce(&T) -> U,
    bridge: impl FnOnce(&T) -> super::Bridge,
    interactive: bool,
    foreground_now: impl FnOnce() -> bool,
) -> Result<(T, U, bool)> {
    let service = bind()?;
    let state = setup(&service);
    let interactive = enable_screen(&bridge(&service), interactive, foreground_now);
    Ok((service, state, interactive))
}

fn bind_service(
    runtime: &tokio::runtime::Runtime,
    review: bool,
    config: local::BindConfig,
    limits: super::limits::Limits,
) -> Result<Arc<local::Service>> {
    runtime
        .block_on(local::Service::bind(review, config, limits))
        .map(Arc::new)
}

fn same_terminal(first: &std::fs::Metadata, second: &std::fs::Metadata) -> bool {
    first.dev() == second.dev() && first.ino() == second.ino()
}

const RUNNING: u8 = 0;
const FINISHED: u8 = 1;
const EXPIRED: u8 = 2;

fn watchdog(
    begun: impl Fn() -> bool,
    state: (&AtomicU8, &AtomicBool),
    kill: impl Fn(),
    restore: impl FnOnce() + Send + 'static,
    exit: impl Fn(),
    bound: Duration,
    poll: Duration,
) {
    let mut started = None;
    loop {
        if state.0.load(Ordering::Acquire) != RUNNING {
            return;
        }
        if begun() {
            started.get_or_insert_with(std::time::Instant::now);
        }
        if started.is_some_and(|at| at.elapsed() >= bound) {
            if state
                .0
                .compare_exchange(RUNNING, EXPIRED, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
            {
                kill();
                state.1.store(true, Ordering::Release);
                let (sender, receiver) = std::sync::mpsc::channel();
                let _ = std::thread::Builder::new().spawn(move || {
                    unsafe {
                        let mut signals = std::mem::zeroed();
                        libc::sigemptyset(&mut signals);
                        libc::sigaddset(&mut signals, libc::SIGTTOU);
                        libc::pthread_sigmask(libc::SIG_BLOCK, &signals, std::ptr::null_mut());
                    }
                    restore();
                    let _ = sender.send(());
                });
                let _ = receiver.recv_timeout(Duration::from_millis(500));
                exit();
            }
            return;
        }
        std::thread::sleep(poll);
    }
}

fn on_own_terminal(tty: &Tty) -> Result<bool> {
    let (stdin, stdout) = (io::stdin(), io::stdout());
    let metadata = |fd: std::os::fd::BorrowedFd<'_>| -> io::Result<_> {
        Ok(std::fs::File::from(fd.try_clone_to_owned()?)
            .metadata()
            .ok())
    };
    if !tty.is_input() || !tty.is_output() {
        return Ok(false);
    }
    let same = metadata(stdin.as_fd())?
        .zip(metadata(stdout.as_fd())?)
        .is_some_and(|(input, output)| same_terminal(&input, &output));
    let ours = std::fs::File::open("/dev/tty").is_err()
        || rustix::termios::tcgetsid(&stdin)
            .ok()
            .zip(rustix::process::getsid(None).ok())
            .is_some_and(|(tty, process)| tty == process);
    Ok(same && (ours || tty.closed()))
}

fn serve(tty: &Tty, review: bool, limits: super::limits::Limits) -> Result<()> {
    let interactive = on_own_terminal(tty)?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    let (mut interrupt, mut terminate, mut hangup) = {
        let _entered = runtime.enter();
        use tokio::signal::unix::{SignalKind, signal};
        (
            signal(SignalKind::interrupt())?,
            signal(SignalKind::terminate())?,
            signal(SignalKind::hangup())?,
        )
    };
    if !interactive {
        let notice = if review {
            "Starting Antigravity bridge. Permission requests are rejected without a terminal."
        } else {
            "Starting Antigravity bridge. Permission requests are approved automatically."
        };
        let _ = writeln!(io::stderr().lock(), "{notice}");
    }
    let (service, (stop, entered, reader_stop, outcome, watchdog_thread, signal_task), interactive) =
        bind_screen(
            || {
                bind_service(
                    &runtime,
                    review,
                    local::BindConfig::from_environment(),
                    limits,
                )
            },
            |service| {
                let stop = Arc::new(AtomicBool::new(false));
                let signal_stop = stop.clone();
                let signal_hub = service.bridge();
                let watch_hub = service.bridge();
                let outcome = Arc::new(AtomicU8::new(RUNNING));
                let watch_outcome = outcome.clone();
                let entered = Arc::new(AtomicBool::new(false));
                let watch_entered = entered.clone();
                let reader_stop = Arc::new(AtomicBool::new(false));
                let watch_reader_stop = reader_stop.clone();
                let watchdog_thread = std::thread::spawn(move || {
                    watchdog(
                        || watch_hub.shutdown_begun(),
                        (&watch_outcome, &watch_reader_stop),
                        || watch_hub.kill_children(),
                        move || crate::tui::agy_bridge::restore_terminal(&watch_entered),
                        || unsafe { libc::_exit(1) },
                        Duration::from_secs(30),
                        Duration::from_millis(100),
                    );
                });
                let signal_task = runtime.spawn(async move {
                tokio::select! { _ = interrupt.recv() => (), _ = terminate.recv() => (), _ = hangup.recv() => () }
                signal_hub.begin_shutdown();
                signal_stop.store(true, Ordering::Release);
                std::future::pending::<()>().await;
            });
                (
                    stop,
                    entered,
                    reader_stop,
                    outcome,
                    watchdog_thread,
                    signal_task,
                )
            },
            |service| service.bridge(),
            interactive,
            || foreground(io::stdin()) || tty.closed(),
        )?;
    let result = if interactive {
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            crate::tui::run_agy_bridge(service.bridge(), &stop, &entered, reader_stop)
        })) {
            Ok(result) => result,
            Err(_) => Err(anyhow!("Antigravity bridge screen failed")),
        }
    } else {
        while !stop.load(Ordering::Acquire) {
            std::thread::sleep(Duration::from_millis(50));
        }
        Ok(())
    };
    runtime.block_on(service.stop());
    if outcome
        .compare_exchange(RUNNING, FINISHED, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        loop {
            std::thread::park();
        }
    }
    signal_task.abort();
    runtime.shutdown_background();
    let _ = watchdog_thread.join();
    result
}

#[cfg(test)]
mod tests {
    use super::same_terminal;

    #[test]
    fn watchdog_kills_before_exit_only_if_shutdown_exceeds_bound() {
        use std::sync::{
            Arc, Mutex,
            atomic::{AtomicBool, Ordering},
        };
        use std::time::Duration;
        let begun = Arc::new(AtomicBool::new(false));
        let finished = Arc::new(std::sync::atomic::AtomicU8::new(super::RUNNING));
        let events = Arc::new(Mutex::new(Vec::new()));
        let (b, f, e) = (begun.clone(), finished.clone(), events.clone());
        let worker = std::thread::spawn(move || {
            super::watchdog(
                || b.load(Ordering::Acquire),
                (&f, &AtomicBool::new(false)),
                || e.lock().unwrap().push("kill"),
                || {},
                || e.lock().unwrap().push("exit"),
                Duration::from_millis(20),
                Duration::from_millis(2),
            )
        });
        std::thread::sleep(Duration::from_millis(30));
        assert!(events.lock().unwrap().is_empty());
        begun.store(true, Ordering::Release);
        worker.join().unwrap();
        assert_eq!(*events.lock().unwrap(), ["kill", "exit"]);
        let calls = std::cell::Cell::new(0);
        super::watchdog(
            || true,
            (
                &std::sync::atomic::AtomicU8::new(super::FINISHED),
                &std::sync::atomic::AtomicBool::new(false),
            ),
            || calls.set(calls.get() + 1),
            || {},
            || calls.set(calls.get() + 1),
            Duration::ZERO,
            Duration::from_millis(1),
        );
        assert_eq!(calls.get(), 0);
    }

    #[test]
    fn watchdog_does_not_fire_if_completion_wins_during_poll() {
        let outcome = std::sync::atomic::AtomicU8::new(super::RUNNING);
        let called = std::cell::Cell::new(false);
        super::watchdog(
            || {
                outcome.store(super::FINISHED, std::sync::atomic::Ordering::Release);
                true
            },
            (&outcome, &std::sync::atomic::AtomicBool::new(false)),
            || called.set(true),
            || {},
            || called.set(true),
            std::time::Duration::ZERO,
            std::time::Duration::from_millis(1),
        );
        assert!(!called.get());
        outcome.store(super::RUNNING, std::sync::atomic::Ordering::Release);
        super::watchdog(
            || true,
            (&outcome, &std::sync::atomic::AtomicBool::new(false)),
            || {},
            || {},
            || {},
            std::time::Duration::ZERO,
            std::time::Duration::from_millis(1),
        );
        assert!(
            outcome
                .compare_exchange(
                    super::RUNNING,
                    super::FINISHED,
                    std::sync::atomic::Ordering::AcqRel,
                    std::sync::atomic::Ordering::Acquire
                )
                .is_err()
        );
    }

    #[test]
    fn watchdog_exits_when_terminal_restore_blocks() {
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        let (exit_tx, exit_rx) = std::sync::mpsc::channel();
        let thread = std::thread::spawn(move || {
            let outcome = std::sync::atomic::AtomicU8::new(super::RUNNING);
            super::watchdog(
                || true,
                (&outcome, &std::sync::atomic::AtomicBool::new(false)),
                || {},
                move || {
                    let _ = release_rx.recv();
                },
                || {
                    let _ = exit_tx.send(());
                },
                std::time::Duration::ZERO,
                std::time::Duration::from_millis(1),
            );
        });
        let started = std::time::Instant::now();
        let exited = exit_rx
            .recv_timeout(crate::test_watchdog::TEST_WATCHDOG)
            .is_ok();
        let elapsed = started.elapsed();
        let _ = release_tx.send(());
        thread.join().unwrap();
        assert!(exited);
        assert!(elapsed < std::time::Duration::from_secs(5));
    }

    #[test]
    fn two_terminals_stay_headless_when_the_input_closes() {
        use std::os::fd::{FromRawFd, OwnedFd};
        let pty = || {
            let (mut master, mut slave) = (-1, -1);
            let null = std::ptr::null_mut();
            unsafe {
                let (modes, size) = (std::ptr::null_mut(), std::ptr::null_mut());
                assert_eq!(libc::openpty(&mut master, &mut slave, null, modes, size), 0);
                (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave))
            }
        };
        let ((input_master, input), (_output_master, output)) = (pty(), pty());
        let kept = (
            rustix::io::dup(std::io::stdin()).unwrap(),
            rustix::io::dup(std::io::stdout()).unwrap(),
        );
        rustix::stdio::dup2_stdin(&input).unwrap();
        rustix::stdio::dup2_stdout(&output).unwrap();
        let tty = crate::tui::Tty::remember();
        drop(input_master);
        let interactive = super::on_own_terminal(tty);
        let closed = tty.closed();
        rustix::stdio::dup2_stdin(&kept.0).unwrap();
        rustix::stdio::dup2_stdout(&kept.1).unwrap();
        assert!(closed && !interactive.unwrap());
    }

    #[test]
    fn serve_rejects_workspace() {
        let args = super::Args {
            workspace: Some("/unused".into()),
            command: super::Command::Serve {
                review: false,
                turn_timeout_secs: None,
                max_turn_timeout_secs: None,
            },
        };
        let result = super::run(args, crate::tui::Tty::remember());
        assert_eq!(
            result.unwrap_err().to_string(),
            "serve does not take --workspace"
        );
    }

    #[test]
    fn background_after_bind_keeps_screen_and_review_disabled() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let executable = dir.path().join("agy");
        std::fs::write(&executable, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();
        let phase = std::cell::Cell::new(false);
        let (service, (), enabled) = super::bind_screen(
            || {
                super::bind_service(
                    &runtime,
                    true,
                    super::local::BindConfig {
                        path: dir.path().as_os_str().to_owned(),
                        state_dir: dir.path().join("state"),
                    },
                    super::super::limits::Limits::default(),
                )
            },
            |service| {
                assert!(!service.bridge().interactive());
                phase.set(true);
            },
            |service| service.bridge(),
            true,
            || {
                assert!(phase.get());
                false
            },
        )
        .unwrap();
        assert!(!enabled && !service.bridge().interactive());
        runtime.block_on(service.stop());
    }

    #[test]
    fn watchdog_signals_reader_before_restore() {
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let check = stop.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        super::watchdog(
            || true,
            (&std::sync::atomic::AtomicU8::new(super::RUNNING), &stop),
            || {},
            move || {
                let _ = tx.send(check.load(std::sync::atomic::Ordering::Acquire));
            },
            || {},
            std::time::Duration::ZERO,
            std::time::Duration::from_millis(1),
        );
        assert!(
            rx.recv_timeout(crate::test_watchdog::TEST_WATCHDOG)
                .unwrap()
        );
    }

    #[test]
    fn foreground_rejects_non_terminal() {
        let file = std::fs::File::open("/dev/null").unwrap();
        assert!(!super::foreground(file));
    }

    #[test]
    fn terminal_identity_requires_same_file() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a");
        let b = dir.path().join("b");
        std::fs::write(&a, "").unwrap();
        std::fs::write(&b, "").unwrap();
        let first = std::fs::File::open(&a).unwrap().metadata().unwrap();
        let same = std::fs::File::open(&a).unwrap().metadata().unwrap();
        let other = std::fs::File::open(&b).unwrap().metadata().unwrap();
        assert!(same_terminal(&first, &same));
        assert!(!same_terminal(&first, &other));
    }

    #[test]
    fn serve_parses_timeout_flags() {
        use clap::Parser;
        #[derive(Parser)]
        struct Cli {
            #[command(flatten)]
            args: super::Args,
        }
        let cli = Cli::try_parse_from([
            "agy",
            "serve",
            "--turn-timeout-secs",
            "0",
            "--max-turn-timeout-secs",
            "86400",
        ])
        .unwrap();
        assert!(matches!(
            cli.args.command,
            super::Command::Serve {
                turn_timeout_secs: Some(0),
                max_turn_timeout_secs: Some(86400),
                ..
            }
        ));
        assert!(Cli::try_parse_from(["agy", "serve", "--turn-timeout-secs", "86401"]).is_err());
        assert!(Cli::try_parse_from(["agy", "serve", "--max-turn-timeout-secs", "bad"]).is_err());
    }

    #[test]
    fn send_command_parses_effort_flag() {
        use clap::Parser;
        #[derive(Parser)]
        struct Cli {
            #[command(flatten)]
            args: super::Args,
        }
        let parsed = Cli::try_parse_from([
            "agy",
            "send",
            "session-1",
            "--model",
            "gemini-4-neon",
            "--effort",
            "xhigh",
            "--review-turn",
        ])
        .unwrap();
        match parsed.args.command {
            super::Command::Send {
                session_id,
                model,
                effort,
                review_turn,
                ..
            } => {
                assert_eq!(session_id, "session-1");
                assert_eq!(model.as_deref(), Some("gemini-4-neon"));
                assert_eq!(effort.as_deref(), Some("xhigh"));
                assert!(review_turn);
            }
            _ => panic!("expected send command"),
        }
    }
}
