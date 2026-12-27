use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::agy::live_usage::{LiveAgyFailure, QuotaSnapshot, run_usage_standalone};
use crate::tui::TEAL;
use crate::tui::mouse::CardRefresh;
use crate::tui::usage_limits::relative_span;

use super::cards::{CardContent, CardHeaderRight, CardWindow, PlanCardData};

const PERIOD: Duration = Duration::from_secs(300);
const COOLDOWN: Duration = Duration::from_secs(30);
const USER_JOIN: Duration = Duration::from_secs(5);
const FRESH: Duration = Duration::from_secs(900);

struct State {
    observed: Option<QuotaSnapshot>,
    error: Option<LiveAgyFailure>,
    refreshing: bool,
    last_attempt: Option<Instant>,
    seen: bool,
}

pub(in crate::tui::accounts) struct AntigravityCard {
    program: Option<PathBuf>,
    state: Arc<Mutex<State>>,
}

impl AntigravityCard {
    pub(in crate::tui::accounts) fn new() -> Self {
        Self {
            program: crate::agy::find_program(),
            state: Arc::new(Mutex::new(State {
                observed: None,
                error: None,
                refreshing: false,
                last_attempt: None,
                seen: false,
            })),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn start(&self, force: bool) {
        let Some(program) = self.program.clone() else {
            return;
        };
        {
            let mut state = self.lock();
            if state.refreshing {
                return;
            }
            let now = Instant::now();
            if let Some(last) = state.last_attempt {
                let elapsed = now.saturating_duration_since(last);
                if force {
                    if elapsed < USER_JOIN {
                        return;
                    }
                } else {
                    if elapsed < COOLDOWN {
                        return;
                    }
                    if (state.observed.is_some() || state.error.is_some()) && elapsed < PERIOD {
                        return;
                    }
                }
            }
            state.refreshing = true;
            state.last_attempt = Some(now);
        }
        let state = self.state.clone();
        let spawned = std::thread::Builder::new().spawn(move || {
            let result = run_usage_standalone(&program);
            let mut state = state.lock().unwrap_or_else(|e| e.into_inner());
            state.refreshing = false;
            match result {
                Ok(snapshot) => {
                    state.observed = Some(snapshot);
                    state.error = None;
                }
                Err(error) => {
                    state.observed = None;
                    state.error = Some(error);
                }
            }
        });
        if spawned.is_err() {
            let mut state = self.lock();
            state.refreshing = false;
            state.error = Some(LiveAgyFailure::Failed);
        }
    }

    pub(in crate::tui::accounts) fn refresh_user(&self) {
        if self.lock().seen {
            self.start(true);
        }
    }

    pub(in crate::tui::accounts) fn card(&self, now: SystemTime) -> PlanCardData {
        {
            let mut state = self.lock();
            state.seen = true;
        }
        self.start(false);
        let (observed, error, refreshing) = {
            let state = self.lock();
            (state.observed.clone(), state.error, state.refreshing)
        };
        let can_refresh = self.program.is_some();
        let refresh_source = can_refresh.then_some(CardRefresh::Gemini);
        let mut card = PlanCardData {
            title: "Gemini".into(),
            lane: TEAL,
            decimals: true,
            header_right: CardHeaderRight::None,
            refresh_source,
            content: CardContent::State {
                text: "Unknown".into(),
                warning: false,
            },
            extra_line: Some(String::new()),
        };
        let Some(snapshot) = observed.filter(|_| error.is_none()) else {
            if refreshing && can_refresh {
                card.header_right = CardHeaderRight::Button {
                    refreshing: true,
                    age: None,
                };
                card.content = CardContent::State {
                    text: "refreshing".into(),
                    warning: false,
                };
            } else if can_refresh {
                card.header_right = CardHeaderRight::Button {
                    refreshing: false,
                    age: None,
                };
            }
            return card;
        };
        let age = now.duration_since(snapshot.observed_at).unwrap_or_default();
        let windows = gemini_windows(&snapshot);
        let stale = age >= FRESH || windows_stale(&windows, now);
        let header = if can_refresh {
            CardHeaderRight::Button {
                refreshing,
                age: Some((age, stale)),
            }
        } else {
            CardHeaderRight::AgeText { age, stale }
        };
        card.header_right = header;
        if stale {
            card.content = CardContent::State {
                text: format!("stale {}", relative_span(age.as_secs())),
                warning: true,
            };
        } else if windows.iter().flatten().any(|w| w.used_percent.is_some()) {
            card.content = CardContent::Windows {
                windows,
                reported_stale: None,
            };
        }
        card
    }
}

fn gemini_windows(snapshot: &QuotaSnapshot) -> [Option<CardWindow>; 2] {
    let group = snapshot
        .groups
        .iter()
        .find(|group| group.name == "Gemini Models");
    let bucket = |name: &str| {
        group.and_then(|group| group.buckets.iter().find(|bucket| bucket.window == name))
    };
    let convert = |name: &str,
                   label: &'static str,
                   short_label: &'static str,
                   length_secs: u64|
     -> Option<CardWindow> {
        let bucket = bucket(name)?;
        let used_percent = bucket.remaining_fraction.map(|remaining| {
            let used = 100.0 * (1.0 - remaining);
            if used.is_finite() {
                used.clamp(0.0, 100.0)
            } else {
                f64::NAN
            }
        });
        let reset_at = bucket
            .reset_at
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map(|duration| duration.as_secs())
            .filter(|value| (1..=253_402_300_799).contains(value));
        Some(CardWindow {
            label,
            short_label,
            used_percent,
            length_secs: Some(length_secs),
            reset_at,
        })
    };
    [
        convert("5h", "5h", "5h", 5 * 3600),
        convert("weekly", "week", "wk", 7 * 86_400),
    ]
}

fn windows_stale(windows: &[Option<CardWindow>; 2], now: SystemTime) -> bool {
    let now_secs = now
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|value| value.as_secs());
    windows.iter().flatten().any(|window| {
        window
            .reset_at
            .filter(|value| (1..=253_402_300_799).contains(value))
            .zip(now_secs)
            .is_some_and(|(reset, now)| reset <= now)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::accounts::{Accounts, cards::CardContent};

    struct PathGuard {
        previous: Option<std::ffi::OsString>,
    }

    impl PathGuard {
        fn set(path: &std::path::Path) -> Self {
            let previous = std::env::var_os("PATH");
            unsafe { std::env::set_var("PATH", path) };
            Self { previous }
        }
    }

    impl Drop for PathGuard {
        fn drop(&mut self) {
            unsafe {
                match self.previous.take() {
                    Some(value) => std::env::set_var("PATH", value),
                    None => std::env::remove_var("PATH"),
                }
            }
        }
    }

    fn fake_agy(dir: &std::path::Path, body: &str) {
        use std::os::unix::fs::PermissionsExt;
        let program = dir.join("agy");
        std::fs::write(&program, body).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    }

    #[test]
    fn gemini_card_reads_gemini_models_windows_from_agy_usage() {
        let dir = tempfile::tempdir().unwrap();
        let _path = PathGuard::set(dir.path());
        let payload = serde_json::json!({
            "status": "SUCCESS", "num_turns": 0,
            "command": {"name": "usage", "data": {"groups": [
                {"name": "Gemini Models", "buckets": [
                    {"window": "5h", "remaining_fraction": 0.75, "reset_time": "2031-01-01T00:00:00Z"},
                    {"window": "weekly", "remaining_fraction": 0.25, "reset_time": "2031-01-05T00:00:00Z"}
                ]}
            ]}}
        });
        fake_agy(
            dir.path(),
            &format!("#!/bin/sh\nprintf '%s' '{}'\n", payload),
        );
        let accounts = Accounts::new(true);
        let now = SystemTime::now();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let card = accounts.gemini_card(now);
            if let CardContent::Windows { windows, .. } = card.content {
                assert_eq!(card.title, "Gemini");
                assert_eq!(card.extra_line.as_deref(), Some(""));
                assert_eq!(windows[0].as_ref().unwrap().label, "5h");
                assert_eq!(windows[0].as_ref().unwrap().used_percent, Some(25.0));
                assert_eq!(windows[1].as_ref().unwrap().label, "week");
                assert_eq!(windows[1].as_ref().unwrap().used_percent, Some(75.0));
                break;
            }
            assert!(Instant::now() < deadline, "Gemini card did not refresh");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn gemini_card_shows_unknown_without_an_agy_program() {
        let dir = tempfile::tempdir().unwrap();
        let _path = PathGuard::set(dir.path());
        let accounts = Accounts::new(true);
        let card = accounts.gemini_card(SystemTime::now());
        assert_eq!(card.title, "Gemini");
        assert!(card.refresh_source.is_none());
        assert!(matches!(
            card.content,
            CardContent::State { ref text, .. } if text == "Unknown"
        ));
    }
}
