use super::limits::{self, Limits};
use super::profile_state::{self, NEAR_LIMIT_PERCENT, ProfileState, WindowView};
use super::unix;
use crate::account_store::store;
use crate::intercept::{LiveProfile, MAX_CONTROL_FILE, QUOTA_NOTICE, QUOTA_NOTICE_LOCK};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{IsTerminal, Write};
use std::os::fd::{AsFd, OwnedFd};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt};

const REPEAT_SECONDS: u64 = 1_200;
const REPEAT_RISE: u64 = 5;
const MAX_INPUT: u64 = 1_048_576;
const INPUT_BOUND: Duration = Duration::from_secs(2);
const ACCOUNT_CHECK_BOUND: Duration = Duration::from_secs(8);
const MAX_NOTICE: u64 = MAX_CONTROL_FILE;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ShownWindow {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    resets_at: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct WarnedNotice {
    profile: String,
    at: u64,
    peak: u64,
    limited: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    five_hour: Option<ShownWindow>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    seven_day: Option<ShownWindow>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct WindowReading {
    percent: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    resets_at: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct RawReading {
    observed_at: u64,
    peak: u64,
    limited: bool,
    five_hour: Option<WindowReading>,
    seven_day: Option<WindowReading>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CheckedNotice {
    profile: String,
    at: u64,
    observed_at: u64,
    peak: u64,
    limited: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    five_hour: Option<WindowReading>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    seven_day: Option<WindowReading>,
}

impl CheckedNotice {
    fn new(profile: &str, at: u64, reading: RawReading) -> Self {
        Self {
            profile: profile.to_owned(),
            at,
            observed_at: reading.observed_at,
            peak: reading.peak,
            limited: reading.limited,
            five_hour: reading.five_hour,
            seven_day: reading.seven_day,
        }
    }

    fn reading(&self) -> RawReading {
        RawReading {
            observed_at: self.observed_at,
            peak: self.peak,
            limited: self.limited,
            five_hour: self.five_hour,
            seven_day: self.seven_day,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct NoticeState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    warned: Option<WarnedNotice>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    checked: Option<CheckedNotice>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Warning {
    reasons: String,
    limited: bool,
    warned: WarnedNotice,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Suggestion {
    name: String,
    summary: String,
}

enum RosterCheck {
    Ready(profile_state::Roster),
    Unavailable,
    Signalled,
}

fn warning_from_state(profile: &str, state: &ProfileState, now: u64) -> Option<Warning> {
    if state.stale {
        return None;
    }
    let limited = if state.is_limited() {
        true
    } else if state.status == "near limit" {
        false
    } else {
        return None;
    };
    let limits = state.limits.as_ref()?;
    let mut reasons = Vec::new();
    let mut peak = 0u64;
    let shown = |label: &str,
                 view: Option<&WindowView>,
                 window: Option<&limits::Window>,
                 reasons: &mut Vec<String>,
                 peak: &mut u64|
     -> Option<ShownWindow> {
        let view = view.filter(|view| view.percent >= NEAR_LIMIT_PERCENT)?;
        reasons.push(format!("{label} {}%", view.percent));
        *peak = (*peak).max(view.percent);
        Some(ShownWindow {
            resets_at: window.and_then(|window| window.resets_at),
        })
    };
    let five_hour = shown(
        "5H",
        state.five_hour.as_ref(),
        limits.five_hour.as_ref(),
        &mut reasons,
        &mut peak,
    );
    let seven_day = shown(
        "7D",
        state.seven_day.as_ref(),
        limits.seven_day.as_ref(),
        &mut reasons,
        &mut peak,
    );
    if reasons.is_empty() {
        return None;
    }
    Some(Warning {
        reasons: reasons.join(", "),
        limited,
        warned: WarnedNotice {
            profile: profile.to_owned(),
            at: now,
            peak,
            limited,
            five_hour,
            seven_day,
        },
    })
}

fn raw_reading(state: &ProfileState, warning: &Warning) -> Option<RawReading> {
    let limits = state.limits.as_ref()?;
    let window = |view: Option<&WindowView>, window: Option<&limits::Window>| {
        view.map(|view| WindowReading {
            percent: view.percent,
            resets_at: window.and_then(|window| window.resets_at),
        })
    };
    Some(RawReading {
        observed_at: limits.observed_at,
        peak: warning.warned.peak,
        limited: warning.limited,
        five_hour: window(state.five_hour.as_ref(), limits.five_hour.as_ref()),
        seven_day: window(state.seven_day.as_ref(), limits.seven_day.as_ref()),
    })
}

fn format_windows(state: &ProfileState) -> String {
    let cell = |view: Option<&WindowView>| {
        view.map_or_else(|| "-".to_owned(), |view| format!("{}%", view.percent))
    };
    format!(
        "5H {}, 7D {}",
        cell(state.five_hour.as_ref()),
        cell(state.seven_day.as_ref())
    )
}

fn pick_suggestion(
    roster: &profile_state::Roster,
    states: &[ProfileState],
    current: &str,
) -> Option<Suggestion> {
    let mut states = states.to_vec();
    profile_state::mark_suggestion(&roster.names(), &mut states, current);
    let index = states.iter().position(|state| state.suggested)?;
    let (name, state) = (roster.name(index)?, &states[index]);
    if state.status != "available"
        || name == current
        || !roster.has_identity(current)
        || !roster.has_identity(name)
        || roster.same_account(current, name)
    {
        return None;
    }
    Some(Suggestion {
        name: name.to_owned(),
        summary: format_windows(state),
    })
}

fn message(current: &str, warning: &Warning, suggestion: Option<&Suggestion>) -> String {
    let state_text = if warning.limited {
        "is limited"
    } else {
        "is near its limit"
    };
    let hint = match suggestion {
        Some(suggestion) => format!(
            "Switch with: ! duolane accounts switch --here {}   ({})",
            suggestion.name, suggestion.summary
        ),
        None => "No other profile with room was found; see ! duolane accounts list".to_owned(),
    };
    format!(
        "Profile {current} {state_text} ({}). {hint}",
        warning.reasons
    )
}

fn parse_notice(bytes: &[u8]) -> Option<NoticeState> {
    let notice: NoticeState = serde_json::from_slice(bytes).ok()?;
    if let Some(warned) = &notice.warned
        && !super::valid_profile_tag(&warned.profile)
    {
        return None;
    }
    if let Some(checked) = &notice.checked
        && !super::valid_profile_tag(&checked.profile)
    {
        return None;
    }
    Some(notice)
}

fn window_changed(current: Option<ShownWindow>, previous: Option<ShownWindow>) -> bool {
    current.is_some() && current != previous
}

fn checked_skip(previous: &NoticeState, profile: &str, reading: RawReading, now: u64) -> bool {
    let Some(checked) = &previous.checked else {
        return false;
    };
    if checked.profile != profile || checked.reading() != reading {
        return false;
    }
    if now.saturating_sub(checked.at) >= REPEAT_SECONDS {
        return false;
    }
    let warned_repeat_due = previous
        .warned
        .as_ref()
        .filter(|warned| warned.profile == profile)
        .is_some_and(|warned| now.saturating_sub(warned.at) >= REPEAT_SECONDS);
    !warned_repeat_due
}

fn due(previous: Option<&WarnedNotice>, current: &WarnedNotice) -> bool {
    let Some(previous) = previous else {
        return true;
    };
    previous.profile != current.profile
        || current.at.saturating_sub(previous.at) >= REPEAT_SECONDS
        || current.peak >= previous.peak.saturating_add(REPEAT_RISE)
        || (current.limited && !previous.limited)
        || window_changed(current.five_hour, previous.five_hour)
        || window_changed(current.seven_day, previous.seven_day)
}

fn save_notice(dir: &File, notice: &NoticeState) -> bool {
    let Ok(encoded) = serde_json::to_vec(notice) else {
        return false;
    };
    if encoded.len() as u64 > MAX_NOTICE {
        return false;
    }
    store::private_replace(dir, QUOTA_NOTICE, &encoded).is_ok()
}

fn output(event: Option<&str>, message: &str) -> Value {
    if event == Some("UserPromptSubmit") {
        json!({
            "systemMessage": message,
            "hookSpecificOutput": {
                "hookEventName": "UserPromptSubmit",
                "additionalContext": format!(
                    "Plan usage notice for the user: {message} Mention it in your reply. Only the user may run the command; you must not run it."
                ),
            },
        })
    } else {
        json!({ "systemMessage": message })
    }
}

fn parse_event(bytes: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(bytes).ok()?;
    let Value::Object(input) = serde_json::from_str(text).ok()? else {
        return None;
    };
    input
        .get("hook_event_name")
        .and_then(Value::as_str)
        .map(str::to_owned)
}

async fn read_input(input: &mut (impl AsyncRead + Unpin), bound: Duration) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    let read = tokio::time::timeout(bound, input.take(MAX_INPUT + 1).read_to_end(&mut bytes)).await;
    match read {
        Ok(Ok(_)) if bytes.len() as u64 <= MAX_INPUT => Some(bytes),
        _ => None,
    }
}

fn read_event_from_fd(fd: Option<OwnedFd>, bound: Duration) -> Option<String> {
    let fd = fd?;
    if fd.is_terminal() {
        return None;
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .ok()?;
    let bytes = runtime.block_on(async move {
        let mut reader = tokio::fs::File::from_std(File::from(fd));
        read_input(&mut reader, bound).await
    });
    runtime.shutdown_background();
    bytes.as_deref().and_then(parse_event)
}

fn read_event_with(
    is_terminal: bool,
    fd: impl FnOnce() -> Option<OwnedFd>,
    bound: Duration,
) -> Option<String> {
    if is_terminal {
        return None;
    }
    read_event_from_fd(fd(), bound)
}

fn read_stdin_event() -> Option<String> {
    let stdin = std::io::stdin();
    read_event_with(
        stdin.is_terminal(),
        || stdin.as_fd().try_clone_to_owned().ok(),
        INPUT_BOUND,
    )
}

fn check_roster_bounded(
    profiles: &[(String, PathBuf)],
    bound: Duration,
    cancelled: &AtomicBool,
    signalled: impl Fn() -> bool,
    check: impl FnOnce(&[(String, PathBuf)], &AtomicBool) -> Option<profile_state::Roster>,
) -> RosterCheck {
    let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();
    let result = std::thread::scope(|scope| {
        let watchdog = scope.spawn(move || {
            if matches!(
                done_rx.recv_timeout(bound),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout)
            ) {
                cancelled.store(true, Ordering::Relaxed);
            }
        });
        let result = check(profiles, cancelled);
        let _ = done_tx.send(());
        let _ = watchdog.join();
        result
    });
    if signalled() {
        RosterCheck::Signalled
    } else {
        match result {
            Some(roster) => RosterCheck::Ready(roster),
            None => RosterCheck::Unavailable,
        }
    }
}

fn load_roster() -> RosterCheck {
    let Ok(profiles) = unix::registered_with_warnings(false) else {
        return RosterCheck::Unavailable;
    };
    if profiles.is_empty() {
        return RosterCheck::Unavailable;
    }
    let Ok(mut signals) = crate::account_store::signals::Signals::install() else {
        return RosterCheck::Unavailable;
    };
    let outcome = check_roster_bounded(
        &profiles,
        ACCOUNT_CHECK_BOUND,
        signals.cancel_flag(),
        || signals.signalled(),
        profile_state::Roster::check,
    );
    signals.restore();
    outcome
}

fn run_hook(
    live: Option<LiveProfile>,
    usage: &BTreeMap<String, Limits>,
    now: u64,
    read_event: impl FnOnce() -> Option<String>,
    load_roster: impl FnOnce() -> RosterCheck,
    mut out: impl Write,
) {
    let Some(live) = live else {
        return;
    };
    let initial_state = profile_state::state_for_limits(usage.get(&live.name), now);
    let Some(initial_warning) = warning_from_state(&live.name, &initial_state, now) else {
        return;
    };
    let Some(reading) = raw_reading(&initial_state, &initial_warning) else {
        return;
    };
    let Ok(_lock) = store::lock(&live.dir, QUOTA_NOTICE_LOCK, false) else {
        return;
    };
    let previous = match store::private_read(&live.dir, QUOTA_NOTICE, MAX_NOTICE) {
        Ok(bytes) => bytes.as_deref().and_then(parse_notice).unwrap_or_default(),
        Err(_) => return,
    };
    if checked_skip(&previous, &live.name, reading, now) {
        return;
    }
    if !due(previous.warned.as_ref(), &initial_warning.warned) {
        return;
    }
    let event = read_event();
    let initial_warned = initial_warning.warned.clone();
    let (warning, suggestion, checked) = match load_roster() {
        RosterCheck::Signalled => return,
        RosterCheck::Ready(roster) => {
            let states = roster.states(usage, now);
            let current_warning = match states
                .iter()
                .enumerate()
                .find(|(index, _)| roster.name(*index) == Some(live.name.as_str()))
            {
                Some((_, state)) => {
                    let Some(updated) = warning_from_state(&live.name, state, now) else {
                        let suppressed = NoticeState {
                            warned: None,
                            checked: Some(CheckedNotice::new(&live.name, now, reading)),
                        };
                        let _ = save_notice(&live.dir, &suppressed);
                        return;
                    };
                    if !due(previous.warned.as_ref(), &updated.warned) {
                        let suppressed = NoticeState {
                            warned: previous.warned.filter(|warned| warned.profile == live.name),
                            checked: Some(CheckedNotice::new(&live.name, now, reading)),
                        };
                        let _ = save_notice(&live.dir, &suppressed);
                        return;
                    }
                    updated
                }
                None => initial_warning,
            };
            let checked = due(Some(&current_warning.warned), &initial_warned)
                .then(|| CheckedNotice::new(&live.name, now, reading));
            let suggestion = pick_suggestion(&roster, &states, &live.name);
            (current_warning, suggestion, checked)
        }
        RosterCheck::Unavailable => (initial_warning, None, None),
    };
    let text = message(&live.name, &warning, suggestion.as_ref());
    let payload = output(event.as_deref(), &text);
    let saved = NoticeState {
        warned: Some(warning.warned),
        checked,
    };
    if !save_notice(&live.dir, &saved) {
        return;
    }
    drop(_lock);
    let _ = writeln!(out, "{payload}");
    let _ = out.flush();
}

pub fn quota_hook() -> Result<()> {
    let Some(live) = crate::intercept::live_profile() else {
        return Ok(());
    };
    let usage = limits::load();
    let now = limits::now();
    run_hook(
        Some(live),
        &usage,
        now,
        read_stdin_event,
        load_roster,
        std::io::stdout().lock(),
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::limits::Window;
    use super::super::profile_state::{Roster, STALE_SECONDS};
    use super::*;
    use std::io;
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::sync::Arc;
    use std::sync::atomic::AtomicUsize;
    use tokio::io::{AsyncWriteExt, duplex};

    const NOW: u64 = 1_700_000_000;

    fn limits(five: f64, week: f64, observed_at: u64) -> Limits {
        Limits {
            five_hour: Some(Window {
                used: five,
                resets_at: Some(observed_at + 10_000),
            }),
            seven_day: Some(Window {
                used: week,
                resets_at: Some(observed_at + 500_000),
            }),
            observed_at,
        }
    }

    fn signed(email: &str, org: &str, expires_delta: Option<i64>) -> String {
        match expires_delta {
            Some(delta) => {
                let expires = jiff::Timestamp::from_second(NOW as i64 + delta)
                    .unwrap()
                    .to_string();
                format!(
                    r#"{{"loggedIn":true,"email":"{email}","orgId":"{org}","loginExpiresAt":"{expires}"}}"#
                )
            }
            None => format!(r#"{{"loggedIn":true,"email":"{email}","orgId":"{org}"}}"#),
        }
    }

    fn live_dir(root: &std::path::Path, name: &str) -> (std::path::PathBuf, File) {
        let path = root.join(name);
        std::fs::create_dir(&path).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        let dir = File::open(&path).unwrap();
        (path, dir)
    }

    struct ClosedPipe;

    impl Write for ClosedPipe {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::Error::new(io::ErrorKind::BrokenPipe, "closed"))
        }

        fn flush(&mut self) -> io::Result<()> {
            Err(io::Error::new(io::ErrorKind::BrokenPipe, "closed"))
        }
    }

    #[test]
    fn warns_only_on_fresh_near_limit_or_limited_profile_state() {
        let near = limits(0.91, 0.3, NOW);
        let near_warning = warning_from_state(
            "default",
            &profile_state::state_for_limits(Some(&near), NOW),
            NOW,
        )
        .unwrap();
        assert_eq!(near_warning.reasons, "5H 91%");
        assert!(!near_warning.limited);
        assert_eq!(near_warning.warned.peak, 91);
        assert!(message("default", &near_warning, None).contains("is near its limit (5H 91%)"));

        let both = limits(0.8, 0.95, NOW);
        let both_warning = warning_from_state(
            "default",
            &profile_state::state_for_limits(Some(&both), NOW),
            NOW,
        )
        .unwrap();
        assert_eq!(both_warning.reasons, "5H 80%, 7D 95%");
        assert_eq!(both_warning.warned.peak, 95);

        let full = limits(1.0, 0.3, NOW);
        let full_warning = warning_from_state(
            "default",
            &profile_state::state_for_limits(Some(&full), NOW),
            NOW,
        )
        .unwrap();
        assert_eq!(full_warning.reasons, "5H 100%");
        assert!(full_warning.limited);
        assert!(message("default", &full_warning, None).contains("is limited (5H 100%)"));

        for quiet in [
            limits(0.79, 0.5, NOW),
            limits(0.95, 0.5, NOW - STALE_SECONDS),
            limits(1.0, 0.5, NOW - STALE_SECONDS),
            Limits {
                five_hour: Some(Window {
                    used: 1.0,
                    resets_at: Some(NOW),
                }),
                seven_day: None,
                observed_at: NOW - 10,
            },
        ] {
            let state = profile_state::state_for_limits(Some(&quiet), NOW);
            assert_eq!(warning_from_state("default", &state, NOW), None);
        }
    }

    #[test]
    fn suggests_only_a_fresh_checked_available_profile_on_another_account() {
        let me = signed("me@example.com", "org", Some(86_400));
        let fresh_status = signed("fresh@example.com", "org", Some(86_400));
        let expired_status = signed("old@example.com", "org", Some(-10));
        let stale_status = signed("stale@example.com", "org", Some(86_400));
        let busy_status = signed("busy@example.com", "org", Some(86_400));

        let roster = Roster::from_status(&[
            ("default", &me),
            ("twin", &me),
            ("stale", &stale_status),
            ("out", r#"{"loggedIn":false}"#),
            ("expired", &expired_status),
            ("busy", &busy_status),
            ("fresh", &fresh_status),
        ]);
        let usage = BTreeMap::from([
            ("default".into(), limits(0.9, 0.2, NOW)),
            ("twin".into(), limits(0.0, 0.0, NOW - 60)),
            ("stale".into(), limits(0.0, 0.0, NOW - STALE_SECONDS)),
            ("out".into(), limits(0.0, 0.0, NOW)),
            ("expired".into(), limits(0.0, 0.0, NOW)),
            ("busy".into(), limits(0.5, 0.85, NOW)),
            ("fresh".into(), limits(0.1, 0.3, NOW)),
        ]);
        let states = roster.states(&usage, NOW);
        assert_eq!(
            pick_suggestion(&roster, &states, "default"),
            Some(Suggestion {
                name: "fresh".into(),
                summary: "5H 10%, 7D 30%".into(),
            })
        );

        let only_bad = Roster::from_status(&[
            ("default", &me),
            ("stale", &stale_status),
            ("out", r#"{"loggedIn":false}"#),
            ("expired", &expired_status),
            ("busy", &busy_status),
        ]);
        assert_eq!(
            pick_suggestion(&only_bad, &only_bad.states(&usage, NOW), "default"),
            None
        );

        let unchecked = Roster::from_status(&[("default", &me), ("unchecked", "not-json")]);
        let unchecked_usage = BTreeMap::from([
            ("default".into(), limits(0.9, 0.2, NOW)),
            ("unchecked".into(), limits(0.05, 0.1, NOW)),
        ]);
        let unchecked_states = unchecked.states(&unchecked_usage, NOW);
        assert!(marked(&unchecked, &unchecked_states, "default") == Some(1));
        assert_eq!(
            pick_suggestion(&unchecked, &unchecked_states, "default"),
            None
        );

        let reversed_same = Roster::from_status(&[("default", &me), ("work", &me)]);
        let same_usage = BTreeMap::from([
            ("default".into(), limits(0.1, 0.1, NOW)),
            ("work".into(), limits(0.9, 0.2, NOW - 60)),
        ]);
        let same_states = reversed_same.states(&same_usage, NOW);
        assert_eq!(pick_suggestion(&reversed_same, &same_states, "work"), None);
    }

    fn marked(roster: &Roster, states: &[ProfileState], current: &str) -> Option<usize> {
        let mut states = states.to_vec();
        profile_state::mark_suggestion(&roster.names(), &mut states, current);
        states.iter().position(|state| state.suggested)
    }

    #[test]
    fn an_expired_twin_does_not_hide_the_usable_profile() {
        let roster = Roster::from_status(&[
            ("default", &signed("me@example.com", "org", Some(86_400))),
            ("old", &signed("work@example.com", "org", Some(-10))),
            ("work", &signed("work@example.com", "org", Some(86_400))),
        ]);
        let usage = BTreeMap::from([
            ("default".into(), limits(0.9, 0.2, NOW)),
            ("work".into(), limits(0.1, 0.3, NOW)),
        ]);
        let states = roster.states(&usage, NOW);
        let suggestion = pick_suggestion(&roster, &states, "default");
        assert!(suggestion.is_some_and(|suggestion| suggestion.name == "work"));
    }

    #[test]
    fn unknown_identity_on_current_or_candidate_falls_back_to_accounts_list() {
        let me = signed("me@example.com", "org", Some(86_400));
        let other = signed("other@example.com", "org", Some(86_400));
        let usage = BTreeMap::from([
            ("default".into(), limits(0.91, 0.2, NOW)),
            ("twin".into(), limits(0.1, 0.2, NOW - 60)),
        ]);

        for roster in [
            Roster::from_status(&[("default", "not-json"), ("twin", &me)]),
            Roster::from_status(&[("default", r#"{"loggedIn":true}"#), ("twin", &other)]),
            Roster::from_status(&[("default", &me), ("twin", r#"{"loggedIn":true}"#)]),
        ] {
            let states = roster.states(&usage, NOW);
            assert!(marked(&roster, &states, "default") == Some(1));
            assert_eq!(pick_suggestion(&roster, &states, "default"), None);

            let root = tempfile::tempdir().unwrap();
            let (_, dir) = live_dir(root.path(), "launch");
            let mut out = Vec::new();
            run_hook(
                Some(LiveProfile {
                    dir,
                    name: "default".into(),
                }),
                &usage,
                NOW,
                || Some("Stop".into()),
                || RosterCheck::Ready(roster),
                &mut out,
            );
            let parsed: Value = serde_json::from_slice(&out).unwrap();
            let text = parsed["systemMessage"].as_str().unwrap();
            assert!(text.contains("Profile default is near its limit (5H 91%)."));
            assert!(text.ends_with("see ! duolane accounts list"));
            assert!(!text.contains("twin"));
        }

        let distinct = Roster::from_status(&[("default", &me), ("twin", &other)]);
        let states = distinct.states(&usage, NOW);
        assert_eq!(
            pick_suggestion(&distinct, &states, "default"),
            Some(Suggestion {
                name: "twin".into(),
                summary: "5H 10%, 7D 20%".into(),
            })
        );
    }

    #[test]
    fn repeat_rule_tracks_time_rise_limited_reset_profile_and_launch_scope() {
        let base = WarnedNotice {
            profile: "default".into(),
            at: NOW - 60,
            peak: 85,
            limited: false,
            five_hour: Some(ShownWindow {
                resets_at: Some(NOW + 10_000),
            }),
            seven_day: None,
        };
        assert!(due(None, &base));
        assert!(parse_notice(b"garbage").is_none());
        assert!(parse_notice(br#"{"profile":"default","warned_at":100,"peak":85}"#).is_none());

        let worst_case = NoticeState {
            warned: Some(WarnedNotice {
                profile: "a".repeat(32),
                at: u64::MAX,
                peak: 10_000,
                limited: true,
                five_hour: Some(ShownWindow {
                    resets_at: Some(u64::MAX),
                }),
                seven_day: Some(ShownWindow {
                    resets_at: Some(u64::MAX),
                }),
            }),
            checked: Some(CheckedNotice::new(
                &"a".repeat(32),
                u64::MAX,
                RawReading {
                    observed_at: u64::MAX,
                    peak: 10_000,
                    limited: true,
                    five_hour: Some(WindowReading {
                        percent: 10_000,
                        resets_at: Some(u64::MAX),
                    }),
                    seven_day: Some(WindowReading {
                        percent: 10_000,
                        resets_at: Some(u64::MAX),
                    }),
                },
            )),
        };
        assert!(serde_json::to_vec(&worst_case).unwrap().len() as u64 <= MAX_NOTICE);

        let minor_rise = WarnedNotice {
            at: NOW,
            peak: 89,
            ..base.clone()
        };
        assert!(!due(Some(&base), &minor_rise));

        let five_point_rise = WarnedNotice {
            at: NOW,
            peak: 90,
            ..base.clone()
        };
        assert!(due(Some(&base), &five_point_rise));

        let aged = WarnedNotice {
            at: base.at + REPEAT_SECONDS,
            ..base.clone()
        };
        assert!(due(Some(&base), &aged));

        let high_near = WarnedNotice {
            peak: 98,
            ..base.clone()
        };
        let became_limited = WarnedNotice {
            at: NOW,
            peak: 100,
            limited: true,
            ..base.clone()
        };
        assert!(due(Some(&high_near), &became_limited));
        let still_limited = WarnedNotice {
            at: NOW + 60,
            ..became_limited.clone()
        };
        assert!(!due(Some(&became_limited), &still_limited));

        let reset_changed = WarnedNotice {
            at: NOW,
            peak: 82,
            five_hour: Some(ShownWindow {
                resets_at: Some(NOW + 28_000),
            }),
            ..base.clone()
        };
        assert!(due(Some(&base), &reset_changed));

        let second_window_shown = WarnedNotice {
            at: NOW,
            seven_day: Some(ShownWindow {
                resets_at: Some(NOW + 500_000),
            }),
            ..base.clone()
        };
        assert!(due(Some(&base), &second_window_shown));

        let switched_profile = WarnedNotice {
            profile: "backup".into(),
            at: NOW,
            ..base.clone()
        };
        assert!(due(Some(&base), &switched_profile));

        let root = tempfile::tempdir().unwrap();
        let (first_path, first_dir) = live_dir(root.path(), "launch-1");
        let (_, second_dir) = live_dir(root.path(), "launch-2");
        let usage = BTreeMap::from([("default".into(), limits(0.9, 0.2, NOW))]);
        let mut out_first = Vec::new();
        run_hook(
            Some(LiveProfile {
                dir: first_dir.try_clone().unwrap(),
                name: "default".into(),
            }),
            &usage,
            NOW,
            || None,
            || RosterCheck::Unavailable,
            &mut out_first,
        );
        assert!(!out_first.is_empty());
        assert!(first_path.join(QUOTA_NOTICE).is_file());

        let mut out_repeat = Vec::new();
        run_hook(
            Some(LiveProfile {
                dir: first_dir.try_clone().unwrap(),
                name: "default".into(),
            }),
            &usage,
            NOW + 60,
            || panic!("suppressed repeat must not read stdin"),
            || panic!("suppressed repeat must not check accounts"),
            &mut out_repeat,
        );
        assert!(out_repeat.is_empty());

        let mut out_second_launch = Vec::new();
        run_hook(
            Some(LiveProfile {
                dir: second_dir,
                name: "default".into(),
            }),
            &usage,
            NOW + 60,
            || None,
            || RosterCheck::Unavailable,
            &mut out_second_launch,
        );
        assert!(!out_second_launch.is_empty());

        let (unsafe_path, unsafe_dir) = live_dir(root.path(), "launch-unsafe");
        let decoy = root.path().join("decoy");
        std::fs::write(&decoy, "untouched").unwrap();
        symlink(&decoy, unsafe_path.join(QUOTA_NOTICE)).unwrap();
        let mut out_unsafe = Vec::new();
        run_hook(
            Some(LiveProfile {
                dir: unsafe_dir,
                name: "default".into(),
            }),
            &usage,
            NOW,
            || panic!("unsafe notice file must stay silent"),
            || panic!("unsafe notice file must stay silent"),
            &mut out_unsafe,
        );
        assert!(out_unsafe.is_empty());
        assert_eq!(std::fs::read_to_string(&decoy).unwrap(), "untouched");
    }

    #[test]
    fn same_second_change_to_limited_runs_checks_and_warns() {
        let me = signed("me@example.com", "org", Some(86_400));
        let roster = Roster::from_status(&[("default", &me), ("work", &me)]);
        let root = tempfile::tempdir().unwrap();
        let (path, dir) = live_dir(root.path(), "launch");

        let suppressed_usage = BTreeMap::from([
            ("work".into(), limits(0.9, 0.2, NOW - 60)),
            ("default".into(), limits(0.1, 0.2, NOW - 10)),
        ]);
        let mut first_out = Vec::new();
        run_hook(
            Some(LiveProfile {
                dir: dir.try_clone().unwrap(),
                name: "work".into(),
            }),
            &suppressed_usage,
            NOW,
            || Some("Stop".into()),
            || RosterCheck::Ready(roster.clone()),
            &mut first_out,
        );
        assert!(first_out.is_empty());
        let saved = parse_notice(&std::fs::read(path.join(QUOTA_NOTICE)).unwrap()).unwrap();
        assert!(saved.warned.is_none());
        assert_eq!(saved.checked.as_ref().unwrap().observed_at, NOW - 60);

        let mut skipped_out = Vec::new();
        run_hook(
            Some(LiveProfile {
                dir: dir.try_clone().unwrap(),
                name: "work".into(),
            }),
            &suppressed_usage,
            NOW + 1,
            || panic!("identical suppressed reading must not read stdin"),
            || panic!("identical suppressed reading must not run checks"),
            &mut skipped_out,
        );
        assert!(skipped_out.is_empty());

        let same_second_limited = BTreeMap::from([
            ("work".into(), limits(1.0, 0.2, NOW - 60)),
            ("default".into(), limits(0.1, 0.2, NOW - 120)),
        ]);
        let mut limited_out = Vec::new();
        run_hook(
            Some(LiveProfile {
                dir,
                name: "work".into(),
            }),
            &same_second_limited,
            NOW + 2,
            || Some("Stop".into()),
            || RosterCheck::Ready(roster),
            &mut limited_out,
        );
        let parsed: Value = serde_json::from_slice(&limited_out).unwrap();
        assert!(
            parsed["systemMessage"]
                .as_str()
                .unwrap()
                .contains("Profile work is limited (5H 100%).")
        );
    }

    #[test]
    fn due_repeat_is_not_delayed_by_a_suppressed_check() {
        let me = signed("me@example.com", "org", Some(86_400));
        let roster = Roster::from_status(&[("default", &me), ("work", &me)]);
        let root = tempfile::tempdir().unwrap();
        let (path, dir) = live_dir(root.path(), "launch");

        let usage_at = |raw_obs: u64, sibling_obs: u64| {
            BTreeMap::from([
                (
                    "work".into(),
                    Limits {
                        five_hour: Some(Window {
                            used: 0.9,
                            resets_at: Some(NOW + 10_000),
                        }),
                        seven_day: None,
                        observed_at: raw_obs,
                    },
                ),
                (
                    "default".into(),
                    Limits {
                        five_hour: Some(Window {
                            used: 0.92,
                            resets_at: Some(NOW + 28_000),
                        }),
                        seven_day: None,
                        observed_at: sibling_obs,
                    },
                ),
            ])
        };

        let mut first_out = Vec::new();
        run_hook(
            Some(LiveProfile {
                dir: dir.try_clone().unwrap(),
                name: "work".into(),
            }),
            &usage_at(NOW - 60, NOW - 10),
            NOW,
            || Some("Stop".into()),
            || RosterCheck::Ready(roster.clone()),
            &mut first_out,
        );
        assert!(!first_out.is_empty());

        let midway_usage = usage_at(NOW + 590, NOW + 595);
        let mut midway_out = Vec::new();
        run_hook(
            Some(LiveProfile {
                dir: dir.try_clone().unwrap(),
                name: "work".into(),
            }),
            &midway_usage,
            NOW + 600,
            || Some("Stop".into()),
            || RosterCheck::Ready(roster.clone()),
            &mut midway_out,
        );
        assert!(midway_out.is_empty());
        let saved = parse_notice(&std::fs::read(path.join(QUOTA_NOTICE)).unwrap()).unwrap();
        assert_eq!(saved.warned.as_ref().unwrap().at, NOW);
        assert_eq!(saved.checked.as_ref().unwrap().at, NOW + 600);

        let mut before_due_out = Vec::new();
        run_hook(
            Some(LiveProfile {
                dir: dir.try_clone().unwrap(),
                name: "work".into(),
            }),
            &midway_usage,
            NOW + REPEAT_SECONDS - 1,
            || panic!("must skip before warned repeat is due"),
            || panic!("must skip checks before warned repeat is due"),
            &mut before_due_out,
        );
        assert!(before_due_out.is_empty());

        let mut due_out = Vec::new();
        run_hook(
            Some(LiveProfile {
                dir,
                name: "work".into(),
            }),
            &midway_usage,
            NOW + REPEAT_SECONDS,
            || Some("Stop".into()),
            || RosterCheck::Ready(roster),
            &mut due_out,
        );
        let parsed: Value = serde_json::from_slice(&due_out).unwrap();
        assert!(
            parsed["systemMessage"]
                .as_str()
                .unwrap()
                .contains("Profile work is near its limit (5H 92%).")
        );
    }

    #[test]
    fn post_reset_climb_without_resets_at_warns_after_checks_clear_warned() {
        let me = signed("me@example.com", "org", Some(86_400));
        let roster = Roster::from_status(&[("default", &me), ("work", &me)]);
        let root = tempfile::tempdir().unwrap();
        let (path, dir) = live_dir(root.path(), "launch");
        let no_reset = |used: f64, observed_at: u64| Limits {
            five_hour: Some(Window {
                used,
                resets_at: None,
            }),
            seven_day: None,
            observed_at,
        };

        let first_usage = BTreeMap::from([("work".into(), no_reset(0.9, NOW - 10))]);
        let mut first_out = Vec::new();
        run_hook(
            Some(LiveProfile {
                dir: dir.try_clone().unwrap(),
                name: "work".into(),
            }),
            &first_usage,
            NOW,
            || Some("Stop".into()),
            || RosterCheck::Ready(roster.clone()),
            &mut first_out,
        );
        assert!(!first_out.is_empty());

        let reset_usage = BTreeMap::from([
            ("work".into(), no_reset(0.95, NOW + 40)),
            ("default".into(), no_reset(0.1, NOW + 50)),
        ]);
        let mut cleared_out = Vec::new();
        run_hook(
            Some(LiveProfile {
                dir: dir.try_clone().unwrap(),
                name: "work".into(),
            }),
            &reset_usage,
            NOW + 60,
            || Some("Stop".into()),
            || RosterCheck::Ready(roster.clone()),
            &mut cleared_out,
        );
        assert!(cleared_out.is_empty());
        let saved = parse_notice(&std::fs::read(path.join(QUOTA_NOTICE)).unwrap()).unwrap();
        assert!(saved.warned.is_none());
        assert!(saved.checked.is_some());

        let climbed_usage = BTreeMap::from([
            ("work".into(), no_reset(0.85, NOW + 170)),
            ("default".into(), no_reset(0.1, NOW + 50)),
        ]);
        let mut climbed_out = Vec::new();
        run_hook(
            Some(LiveProfile {
                dir,
                name: "work".into(),
            }),
            &climbed_usage,
            NOW + 180,
            || Some("Stop".into()),
            || RosterCheck::Ready(roster),
            &mut climbed_out,
        );
        let parsed: Value = serde_json::from_slice(&climbed_out).unwrap();
        assert!(
            parsed["systemMessage"]
                .as_str()
                .unwrap()
                .contains("Profile work is near its limit (5H 85%).")
        );
    }

    #[test]
    fn switch_in_place_away_and_back_warns_again_on_original_profile() {
        let root = tempfile::tempdir().unwrap();
        let state = root.path().join("state");
        let config = root.path().join("config");
        let accounts = config.join("claude-accounts");
        let backup = accounts.join("backup");
        for dir in [&state, &config, &accounts, &backup] {
            std::fs::create_dir(dir).unwrap();
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let backup_canonical = backup.canonicalize().unwrap();
        let launch_id = "0123456789abcdef0123456789abcdef";
        let reg =
            crate::intercept::TestRegistration::create_in(&state, launch_id, "default").unwrap();
        let usage = BTreeMap::from([
            ("default".into(), limits(0.85, 0.2, NOW)),
            ("backup".into(), limits(0.2, 0.1, NOW)),
        ]);

        let mut first_a = Vec::new();
        run_hook(
            crate::intercept::live_profile_in(&state, &config, launch_id, None),
            &usage,
            NOW,
            || Some("Stop".into()),
            || RosterCheck::Unavailable,
            &mut first_a,
        );
        assert!(!first_a.is_empty());
        assert!(
            state
                .join("launches")
                .join(launch_id)
                .join(QUOTA_NOTICE)
                .is_file()
        );

        reg.set_profile("backup").unwrap();
        let mut quiet_b = Vec::new();
        run_hook(
            crate::intercept::live_profile_in(
                &state,
                &config,
                launch_id,
                Some(backup_canonical.as_os_str()),
            ),
            &usage,
            NOW + 60,
            || panic!("quiet turn on backup must not read stdin"),
            || panic!("quiet turn on backup must not run checks"),
            &mut quiet_b,
        );
        assert!(quiet_b.is_empty());

        reg.set_profile("default").unwrap();
        let mut back_to_a = Vec::new();
        run_hook(
            crate::intercept::live_profile_in(&state, &config, launch_id, None),
            &usage,
            NOW + 120,
            || Some("Stop".into()),
            || RosterCheck::Unavailable,
            &mut back_to_a,
        );
        let parsed: Value = serde_json::from_slice(&back_to_a).unwrap();
        assert!(
            parsed["systemMessage"]
                .as_str()
                .unwrap()
                .contains("Profile default is near its limit (5H 85%).")
        );
        drop(reg);
    }

    #[tokio::test(start_paused = true)]
    async fn bounded_stdin_handles_valid_overlong_malformed_and_unclosed_input() {
        let sized = |total: usize| {
            let mut value = json!({"hook_event_name": "UserPromptSubmit", "pad": ""});
            let base = value.to_string().len();
            value["pad"] = json!("x".repeat(total - base));
            let bytes = value.to_string().into_bytes();
            assert_eq!(bytes.len(), total);
            bytes
        };

        let exact = sized(MAX_INPUT as usize);
        let mut exact_slice = exact.as_slice();
        let exact_bytes = read_input(&mut exact_slice, INPUT_BOUND).await.unwrap();
        assert_eq!(
            parse_event(&exact_bytes).as_deref(),
            Some("UserPromptSubmit")
        );

        let over = sized(MAX_INPUT as usize + 1);
        let mut over_slice = over.as_slice();
        assert!(read_input(&mut over_slice, INPUT_BOUND).await.is_none());

        for bad in [
            b"{bad".as_slice(),
            b"[1]",
            b"{\"hook_event_name\":7}",
            b"\xff",
        ] {
            assert_eq!(parse_event(bad), None);
        }

        let (mut writer, mut reader) = duplex(4096);
        writer
            .write_all(br#"{"hook_event_name":"UserPromptSubmit"}"#)
            .await
            .unwrap();
        let started = tokio::time::Instant::now();
        assert!(read_input(&mut reader, INPUT_BOUND).await.is_none());
        assert_eq!(started.elapsed(), INPUT_BOUND);
        drop(writer);
    }

    #[test]
    fn unclosed_real_pipe_returns_within_the_bound_and_terminals_are_skipped() {
        assert_eq!(
            read_event_with(
                true,
                || panic!("terminal stdin must not be opened"),
                INPUT_BOUND
            ),
            None
        );

        let (reader, mut writer) = std::io::pipe().unwrap();
        writer
            .write_all(br#"{"hook_event_name":"UserPromptSubmit"}"#)
            .unwrap();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let event = read_event_from_fd(Some(OwnedFd::from(reader)), Duration::from_millis(25));
            let _ = done_tx.send(event);
        });
        let event = done_rx
            .recv_timeout(INPUT_BOUND)
            .expect("unclosed pipe exceeded input bound");
        assert_eq!(event, None);
        drop(writer);
    }

    #[test]
    fn bounded_account_check_cancels_and_falls_back_and_lock_or_quiet_turns_stay_silent() {
        let root = tempfile::tempdir().unwrap();
        let (dir_path, dir) = live_dir(root.path(), "launch");
        let quiet_usage = BTreeMap::from([("default".into(), limits(0.4, 0.2, NOW))]);
        let mut out = Vec::new();
        run_hook(
            Some(LiveProfile {
                dir: dir.try_clone().unwrap(),
                name: "default".into(),
            }),
            &quiet_usage,
            NOW,
            || panic!("quiet turn must not read stdin"),
            || panic!("quiet turn must not run account checks"),
            &mut out,
        );
        assert!(out.is_empty());
        assert!(!dir_path.join(QUOTA_NOTICE).exists());

        let warn_usage = BTreeMap::from([("default".into(), limits(0.9, 0.2, NOW))]);
        let held = store::lock(&dir, QUOTA_NOTICE_LOCK, false).unwrap();
        let mut locked_out = Vec::new();
        run_hook(
            Some(LiveProfile {
                dir: dir.try_clone().unwrap(),
                name: "default".into(),
            }),
            &warn_usage,
            NOW,
            || panic!("held lock must stay silent without reading stdin"),
            || panic!("held lock must stay silent without checking accounts"),
            &mut locked_out,
        );
        assert!(locked_out.is_empty());
        drop(held);

        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let cancelled = AtomicBool::new(false);
            let outcome = check_roster_bounded(
                &[],
                Duration::from_millis(25),
                &cancelled,
                || false,
                |_, cancelled| {
                    let _ = started_tx.send(());
                    while !cancelled.load(Ordering::Relaxed) {
                        std::thread::yield_now();
                    }
                    None
                },
            );
            let _ = done_tx.send(matches!(outcome, RosterCheck::Unavailable));
        });
        started_rx.recv_timeout(ACCOUNT_CHECK_BOUND).unwrap();
        assert!(done_rx.recv_timeout(ACCOUNT_CHECK_BOUND).unwrap());

        let mut signalled_out = Vec::new();
        run_hook(
            Some(LiveProfile {
                dir: dir.try_clone().unwrap(),
                name: "default".into(),
            }),
            &warn_usage,
            NOW,
            || Some("Stop".into()),
            || RosterCheck::Signalled,
            &mut signalled_out,
        );
        assert!(signalled_out.is_empty());
        assert!(!dir_path.join(QUOTA_NOTICE).exists());

        let order = Arc::new(AtomicUsize::new(0));
        let stdin_order = order.clone();
        let roster_order = order.clone();
        let mut fallback_out = Vec::new();
        let path_for_check = dir_path.clone();
        run_hook(
            Some(LiveProfile {
                dir,
                name: "default".into(),
            }),
            &warn_usage,
            NOW,
            move || {
                assert_eq!(stdin_order.fetch_add(1, Ordering::SeqCst), 0);
                assert!(!path_for_check.join(QUOTA_NOTICE).exists());
                Some("Stop".into())
            },
            move || {
                assert_eq!(roster_order.fetch_add(1, Ordering::SeqCst), 1);
                RosterCheck::Unavailable
            },
            &mut fallback_out,
        );
        assert_eq!(order.load(Ordering::SeqCst), 2);
        let parsed: Value = serde_json::from_slice(&fallback_out).unwrap();
        assert!(
            parsed["systemMessage"]
                .as_str()
                .unwrap()
                .ends_with("see ! duolane accounts list")
        );
        assert!(dir_path.join(QUOTA_NOTICE).is_file());
    }

    #[test]
    fn output_warns_model_not_to_run_command_and_ignores_closed_pipe() {
        assert_eq!(
            output(Some("Stop"), "notice"),
            json!({ "systemMessage": "notice" })
        );
        assert_eq!(output(None, "notice"), json!({ "systemMessage": "notice" }));

        let prompt = output(Some("UserPromptSubmit"), "notice");
        assert_eq!(prompt["systemMessage"], "notice");
        assert_eq!(
            prompt["hookSpecificOutput"]["hookEventName"],
            "UserPromptSubmit"
        );
        let context = prompt["hookSpecificOutput"]["additionalContext"]
            .as_str()
            .unwrap();
        assert!(context.contains("notice"));
        assert!(context.contains("Only the user may run the command"));
        assert!(context.contains("must not run it"));

        let root = tempfile::tempdir().unwrap();
        let (_, dir) = live_dir(root.path(), "launch");
        let usage = BTreeMap::from([("default".into(), limits(0.91, 0.2, NOW))]);
        run_hook(
            Some(LiveProfile {
                dir,
                name: "default".into(),
            }),
            &usage,
            NOW,
            || Some("UserPromptSubmit".into()),
            || RosterCheck::Unavailable,
            ClosedPipe,
        );
    }
}
