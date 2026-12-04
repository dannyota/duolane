use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus};
use std::sync::atomic::{AtomicI32, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};

use super::classify::Classification;
use super::launch::{DeliveryOutcome, Registration, SwitchRequest};
use super::terminal::Terminal;
use crate::claude_accounts::PreparedTarget;

const POLL: Duration = Duration::from_millis(100);
const WAIT_STEP: Duration = Duration::from_millis(25);
const STOP_GRACE: Duration = Duration::from_secs(5);
const SURVIVED: [libc::c_int; 2] = [libc::SIGINT, libc::SIGQUIT];
const SHUTDOWN: [libc::c_int; 2] = [libc::SIGTERM, libc::SIGHUP];

static SHUTDOWN_SIGNAL: AtomicI32 = AtomicI32::new(0);

extern "C" fn ignore_signal(_: libc::c_int) {}

extern "C" fn note_shutdown(signal: libc::c_int) {
    let _ = SHUTDOWN_SIGNAL.compare_exchange(0, signal, Ordering::SeqCst, Ordering::SeqCst);
}

struct PreparedSwitch {
    request_id: String,
    pre_stop_session: String,
    target: PreparedTarget,
    message: String,
}

enum Outcome {
    Exited(ExitStatus),
    Switch(Box<PreparedSwitch>),
}

fn install_handlers() -> Result<()> {
    SHUTDOWN_SIGNAL.store(0, Ordering::SeqCst);
    for signal in SURVIVED {
        unsafe {
            let mut action: libc::sigaction = std::mem::zeroed();
            action.sa_sigaction = ignore_signal as *const () as usize;
            action.sa_flags = libc::SA_RESTART;
            libc::sigemptyset(&mut action.sa_mask);
            if libc::sigaction(signal, &action, std::ptr::null_mut()) != 0 {
                return Err(std::io::Error::last_os_error().into());
            }
        }
    }
    for signal in SHUTDOWN {
        unsafe {
            let mut action: libc::sigaction = std::mem::zeroed();
            action.sa_sigaction = note_shutdown as *const () as usize;
            action.sa_flags = 0;
            libc::sigemptyset(&mut action.sa_mask);
            if libc::sigaction(signal, &action, std::ptr::null_mut()) != 0 {
                return Err(std::io::Error::last_os_error().into());
            }
        }
    }
    Ok(())
}

fn shutdown_signal() -> Option<libc::c_int> {
    let signal = SHUTDOWN_SIGNAL.load(Ordering::SeqCst);
    (signal != 0).then_some(signal)
}

fn shutdown_pending() -> bool {
    shutdown_signal().is_some()
}

fn stop_child(child: &mut Child, signal: libc::c_int) -> Result<ExitStatus> {
    if let Some(status) = child.try_wait()? {
        return Ok(status);
    }
    if let Ok(pid) = i32::try_from(child.id()) {
        unsafe {
            libc::kill(pid, signal);
        }
    }
    let deadline = Instant::now() + STOP_GRACE;
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status);
        }
        let now = Instant::now();
        if now >= deadline {
            break;
        }
        std::thread::sleep(WAIT_STEP.min(deadline.saturating_duration_since(now)));
    }
    if let Some(status) = child.try_wait()? {
        return Ok(status);
    }
    let _ = child.kill();
    Ok(child.wait()?)
}

fn prepare_before_stop(
    registration: &Registration,
    request: &SwitchRequest,
    current: &str,
    original_cwd: Option<&Path>,
    classified: &Classification,
) -> Result<PreparedSwitch> {
    anyhow::ensure!(!shutdown_pending(), "switch interrupted");
    let pre_stop_session = registration
        .session()
        .context("this session has not sent a request through duolane yet")?;
    if let Some(expected) = request.session.as_deref() {
        anyhow::ensure!(
            pre_stop_session == expected,
            "session changed before switching"
        );
    }
    let cwd = original_cwd.context("working directory unavailable")?;
    let preview_args = classified.resume_arguments(&pre_stop_session);
    let install = super::wrapper::prepare_intercept()?;
    super::settings_env::check_non_user_settings(cwd, &preview_args)?;
    let target = PreparedTarget::prepare_before_stop(
        &request.target,
        current,
        request.identity.as_deref(),
        cwd,
        &preview_args,
        install.port,
        &install.password,
    )?;
    let message = format!(
        "Switching to {}; Claude Code restarts and resumes this session.",
        target.target()
    );
    Ok(PreparedSwitch {
        request_id: request.id.clone(),
        pre_stop_session,
        target,
        message,
    })
}

fn supervise(
    child: &mut Child,
    mut registration: Option<&mut Registration>,
    current: &str,
    original_cwd: Option<&Path>,
    classified: &Classification,
) -> Result<Outcome> {
    let mut next_poll = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(Outcome::Exited(status));
        }
        if let Some(signal) = shutdown_signal() {
            let status = stop_child(child, signal)?;
            return Ok(Outcome::Exited(status));
        }
        let now = Instant::now();
        if now >= next_poll {
            next_poll = now + POLL;
            if let Some(registration) = registration.as_deref_mut()
                && let Some(request) = registration.poll_request(|| {
                    shutdown_pending() || child.try_wait().ok().flatten().is_some()
                })
            {
                if let Some(signal) = shutdown_signal() {
                    let status = stop_child(child, signal)?;
                    return Ok(Outcome::Exited(status));
                }
                match prepare_before_stop(registration, &request, current, original_cwd, classified)
                {
                    Ok(prepared) => {
                        if let Some(status) = child.try_wait()? {
                            drop(prepared);
                            return Ok(Outcome::Exited(status));
                        }
                        if let Some(signal) = shutdown_signal() {
                            drop(prepared);
                            let status = stop_child(child, signal)?;
                            return Ok(Outcome::Exited(status));
                        }
                        let mut exited = None;
                        let delivery = registration.accept_and_wait_delivery(
                            &prepared.request_id,
                            &prepared.message,
                            || {
                                if shutdown_pending() {
                                    return true;
                                }
                                if let Ok(Some(status)) = child.try_wait() {
                                    exited = Some(status);
                                    return true;
                                }
                                false
                            },
                        );
                        if let Some(status) = exited {
                            drop(prepared);
                            return Ok(Outcome::Exited(status));
                        }
                        match delivery {
                            DeliveryOutcome::Acknowledged => {
                                if let Some(signal) = shutdown_signal() {
                                    drop(prepared);
                                    let status = stop_child(child, signal)?;
                                    return Ok(Outcome::Exited(status));
                                }
                                stop_child(child, libc::SIGTERM)?;
                                return Ok(Outcome::Switch(Box::new(prepared)));
                            }
                            DeliveryOutcome::TimedOut => {
                                drop(prepared);
                            }
                            DeliveryOutcome::Aborted => {
                                drop(prepared);
                                if let Some(signal) = shutdown_signal() {
                                    let status = stop_child(child, signal)?;
                                    return Ok(Outcome::Exited(status));
                                }
                            }
                        }
                    }
                    Err(error) => {
                        if let Some(signal) = shutdown_signal() {
                            let status = stop_child(child, signal)?;
                            return Ok(Outcome::Exited(status));
                        }
                        registration.refuse_request(
                            &request.id,
                            &format!("{error:#}"),
                            shutdown_pending,
                        );
                    }
                }
            }
        }
        let sleep = WAIT_STEP.min(next_poll.saturating_duration_since(Instant::now()));
        if !sleep.is_zero() {
            std::thread::sleep(sleep);
        }
    }
}

fn raise_signal(signal: libc::c_int) -> ! {
    unsafe {
        libc::signal(signal, libc::SIG_DFL);
        libc::raise(signal);
    }
    std::process::exit(128 + signal)
}

fn finish(status: ExitStatus) -> ! {
    if let Some(code) = status.code() {
        std::process::exit(code);
    }
    raise_signal(status.signal().unwrap_or(libc::SIGTERM))
}

pub(super) fn run(
    classified: Classification,
    first: (Command, String),
    mut registration: Option<Registration>,
    id: Option<String>,
    terminal: Terminal,
    original_cwd: Option<PathBuf>,
) -> Result<()> {
    install_handlers()?;
    enum PostSpawn {
        None,
        Release(String),
        DropRegistration,
    }
    let (mut command, mut current) = first;
    let mut post_spawn = PostSpawn::None;
    let mut pending_spawn_recovery: Option<(String, String)> = None;
    loop {
        let mut child = match command.spawn().map_err(super::wrapper::launch_error) {
            Ok(child) => child,
            Err(error) => {
                terminal.restore();
                drop(registration);
                if let Some((target, session)) = pending_spawn_recovery.take() {
                    return Err(error).with_context(|| {
                        format!("{target} is now selected; run `duolane claude --resume {session}`")
                    });
                }
                return Err(error);
            }
        };
        let _ = pending_spawn_recovery.take();
        drop(command);
        match std::mem::replace(&mut post_spawn, PostSpawn::None) {
            PostSpawn::None => {}
            PostSpawn::DropRegistration => {
                drop(registration.take());
            }
            PostSpawn::Release(request_id) => {
                if let Some(registration) = registration.as_mut() {
                    registration.release_reservation(&request_id, shutdown_pending);
                }
            }
        }
        let outcome = match supervise(
            &mut child,
            registration.as_mut(),
            &current,
            original_cwd.as_deref(),
            &classified,
        ) {
            Ok(outcome) => outcome,
            Err(error) => {
                let _ = stop_child(&mut child, libc::SIGTERM);
                terminal.restore();
                drop(registration);
                return Err(error);
            }
        };
        terminal.restore();
        match outcome {
            Outcome::Exited(status) => {
                drop(registration);
                finish(status)
            }
            Outcome::Switch(mut prepared) => {
                let pre_stop_session = prepared.pre_stop_session;
                let target_name = prepared.target.target().to_owned();
                if let Some(signal) = shutdown_signal() {
                    drop(prepared.target);
                    eprintln!(
                        "duolane: switch interrupted; run `duolane claude --resume {pre_stop_session}`"
                    );
                    drop(registration);
                    raise_signal(signal);
                }
                if let Err(error) = prepared.target.finish_after_stop(&shutdown_pending) {
                    terminal.restore();
                    drop(prepared.target);
                    if let Some(signal) = shutdown_signal() {
                        eprintln!(
                            "duolane: switch interrupted; run `duolane claude --resume {pre_stop_session}`"
                        );
                        drop(registration);
                        raise_signal(signal);
                    }
                    drop(registration);
                    return Err(error).with_context(|| {
                        format!("switch aborted; run `duolane claude --resume {pre_stop_session}`")
                    });
                }
                if let Some(signal) = shutdown_signal() {
                    drop(prepared.target);
                    eprintln!(
                        "duolane: switch interrupted; run `duolane claude --resume {pre_stop_session}`"
                    );
                    drop(registration);
                    raise_signal(signal);
                }
                let install = match super::wrapper::prepare_intercept() {
                    Ok(install) => install,
                    Err(error) => {
                        drop(prepared.target);
                        drop(registration);
                        return Err(error).with_context(|| {
                            format!(
                                "could not restart under {target_name}; run `duolane claude --resume {pre_stop_session}`"
                            )
                        });
                    }
                };
                let resume_session = match registration.as_ref().and_then(|reg| reg.session()) {
                    Some(session) => session,
                    None => {
                        drop(prepared.target);
                        drop(registration);
                        anyhow::bail!(
                            "session id is missing or invalid; run `duolane claude --resume {pre_stop_session}`"
                        );
                    }
                };
                let resume_args = classified.resume_arguments(&resume_session);
                if let Some(cwd) = original_cwd.as_deref()
                    && let Err(error) =
                        super::settings_env::check_non_user_settings(cwd, &resume_args)
                {
                    drop(prepared.target);
                    drop(registration);
                    return Err(error).with_context(|| {
                        format!(
                            "could not restart under {target_name}; run `duolane claude --resume {pre_stop_session}`"
                        )
                    });
                }
                let target_config = match prepared
                    .target
                    .prepare_config_after_stop(install.port, &install.password)
                {
                    Ok(config) => config,
                    Err(error) => {
                        drop(prepared.target);
                        drop(registration);
                        return Err(error).with_context(|| {
                            format!(
                                "could not prepare {target_name}; run `duolane claude --resume {pre_stop_session}`"
                            )
                        });
                    }
                };
                if let Some(note) = &target_config.cleanup_note {
                    eprintln!("{note}");
                }
                let next_launch = if target_config.disables_switching {
                    None
                } else {
                    id.as_deref()
                };
                let next_command = super::wrapper::build_child_command(
                    &resume_args,
                    prepared.target.profile(),
                    &install,
                    next_launch,
                    original_cwd.as_deref(),
                    &target_config.extra_no_proxy,
                );
                if let Some(reg) = registration.as_ref()
                    && let Err(error) = reg.set_profile(&target_name)
                {
                    drop(prepared.target);
                    drop(registration);
                    return Err(error).with_context(|| {
                        format!(
                            "could not update profile; run `duolane claude --resume {pre_stop_session}`"
                        )
                    });
                }
                if let Some(signal) = shutdown_signal() {
                    drop(prepared.target);
                    eprintln!(
                        "duolane: switch interrupted; run `duolane claude --resume {pre_stop_session}`"
                    );
                    drop(registration);
                    raise_signal(signal);
                }
                if let Err(error) = prepared
                    .target
                    .save_selection_while_locked(&shutdown_pending)
                {
                    if let Some(signal) = shutdown_signal() {
                        eprintln!(
                            "duolane: switch interrupted; run `duolane claude --resume {pre_stop_session}`"
                        );
                        drop(registration);
                        raise_signal(signal);
                    }
                    drop(registration);
                    return Err(error).with_context(|| {
                        format!(
                            "selection not saved; run `duolane claude --resume {pre_stop_session}`"
                        )
                    });
                }
                if let Some(signal) = shutdown_signal() {
                    eprintln!(
                        "duolane: {target_name} is now selected; run `duolane claude --resume {resume_session}`"
                    );
                    drop(registration);
                    raise_signal(signal);
                }
                eprintln!("duolane: resuming session {resume_session} under {target_name}");
                command = next_command;
                current = target_name.clone();
                post_spawn = if target_config.disables_switching {
                    PostSpawn::DropRegistration
                } else {
                    PostSpawn::Release(prepared.request_id)
                };
                pending_spawn_recovery = Some((target_name, resume_session));
            }
        }
    }
}
