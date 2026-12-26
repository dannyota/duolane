use super::*;
use crate::claude_accounts::limits::{Limits, Window};
use crate::claude_accounts::live_usage::{LiveAccount, LiveClaudeUsage, LiveFailure, LiveWindow};
use crate::claude_accounts::profile_state::Roster;
use crate::monitor::snapshot::MonitorSnapshot;
use crate::tui::mouse::MouseTargets;
use crate::tui::tests::{draw, placeholder_position};
use crate::tui::usage_limits::display::UsageDisplay;
use crate::tui::{MonitorApp, PANEL_BG, RED, TEAL, render_with_banner_at};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use jiff::Timestamp;
use jiff::tz::{TimeZone, offset};
use ratatui::buffer::Buffer;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[path = "notices_room_tests.rs"]
mod room;
#[path = "notices_ui_tests.rs"]
mod ui;

pub(super) const T0_SECS: u64 = 1_798_113_600;

pub(super) fn time_at(secs: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(secs)
}

pub(super) fn ts(secs: u64) -> Timestamp {
    Timestamp::from_second(secs as i64).unwrap()
}

pub(super) fn tz(hours: i8) -> TimeZone {
    TimeZone::fixed(offset(hours))
}

#[derive(Clone)]
struct MockEntry {
    account: Result<LiveAccount, LiveFailure>,
    usage: Result<LiveClaudeUsage, LiveFailure>,
    block: bool,
}

#[derive(Default)]
struct MockSource {
    entries: BTreeMap<String, MockEntry>,
    reads: AtomicUsize,
}

pub(super) fn live_account(email: &str) -> LiveAccount {
    LiveAccount {
        email: email.to_owned(),
        organization: "org".to_owned(),
    }
}

pub(super) fn live_usage_windows(
    observed: u64,
    five: Option<(u8, Option<u64>)>,
    week: Option<(u8, Option<u64>)>,
) -> LiveClaudeUsage {
    LiveClaudeUsage {
        observed: ts(observed),
        five_hour: five.map(|(used_percent, reset)| LiveWindow {
            used_percent,
            resets_at: reset.map(ts),
        }),
        seven_day: week.map(|(used_percent, reset)| LiveWindow {
            used_percent,
            resets_at: reset.map(ts),
        }),
    }
}

pub(super) struct Rig {
    pub(super) app: MonitorApp,
    source: Arc<Mutex<MockSource>>,
    pub(super) gate: Arc<AtomicBool>,
    pub(super) state: MonitorSnapshot,
}

impl Rig {
    pub(super) fn new(names: &[&str], selected: &str) -> Self {
        let source = Arc::new(Mutex::new(MockSource::default()));
        let gate = Arc::new(AtomicBool::new(false));
        let mut accounts = Accounts::new(true);
        accounts.test_roster = super::super::quick::TestRoster::InMemory;
        accounts.identity_checked = Some(Instant::now() + Duration::from_secs(3600));
        accounts.names = names.iter().map(|name| (*name).to_owned()).collect();
        accounts.selected = selected.to_owned();
        accounts.identities = accounts
            .names
            .iter()
            .map(|name| {
                let id = if name == "default" { "default" } else { "test" };
                (name.clone(), id.to_owned())
            })
            .collect();
        let (check_source, check_gate, read_source) =
            (source.clone(), gate.clone(), source.clone());
        accounts.live = Some(super::super::live_usage::LiveUsage::new(
            move |name, cancel| {
                let (block, result) = {
                    let guard = check_source.lock().unwrap();
                    match guard.entries.get(name) {
                        Some(entry) => (entry.block, entry.account.clone()),
                        None => (false, Err(LiveFailure::NotAvailable)),
                    }
                };
                if block {
                    while !check_gate.load(Ordering::SeqCst) && !cancel.load(Ordering::SeqCst) {
                        std::thread::sleep(Duration::from_millis(1));
                    }
                    if cancel.load(Ordering::SeqCst) {
                        return Err(LiveFailure::NotAvailable);
                    }
                }
                result
            },
            move |name, _, _| {
                let guard = read_source.lock().unwrap();
                guard.reads.fetch_add(1, Ordering::SeqCst);
                guard
                    .entries
                    .get(name)
                    .map(|entry| entry.usage.clone())
                    .unwrap_or(Err(LiveFailure::NotAvailable))
            },
            |_| Err(crate::providers::codex::live_usage::LiveChatGptFailure::NotConfigured.into()),
        ));
        let mut app = crate::tui::mouse_tests::app_for_accounts_test(accounts);
        app.usage_open = false;
        Self {
            app,
            source,
            gate,
            state: crate::monitor::mock_state().into(),
        }
    }

    pub(super) fn set_details(&mut self, profiles: &[(&str, &str)]) {
        self.app
            .accounts
            .details
            .set_checked(Roster::from_status(profiles));
    }

    pub(super) fn set_verified_details(&mut self, profiles: &[(&str, &str)]) {
        let jsons: Vec<(String, String)> = profiles
            .iter()
            .map(|(name, email)| {
                (
                    (*name).to_owned(),
                    format!(r#"{{"loggedIn":true,"email":"{email}","orgId":"org"}}"#),
                )
            })
            .collect();
        let refs: Vec<(&str, &str)> = jsons
            .iter()
            .map(|(name, json)| (name.as_str(), json.as_str()))
            .collect();
        self.set_details(&refs);
    }

    pub(super) fn set_entry(
        &mut self,
        name: &str,
        account: Result<LiveAccount, LiveFailure>,
        usage: Result<LiveClaudeUsage, LiveFailure>,
        block: bool,
    ) {
        self.source.lock().unwrap().entries.insert(
            name.to_owned(),
            MockEntry {
                account,
                usage,
                block,
            },
        );
    }

    pub(super) fn set_usage(
        &mut self,
        name: &str,
        email: &str,
        observed: u64,
        five: Option<(u8, Option<u64>)>,
        week: Option<(u8, Option<u64>)>,
    ) {
        self.set_entry(
            name,
            Ok(live_account(email)),
            Ok(live_usage_windows(observed, five, week)),
            false,
        );
    }

    pub(super) fn set_failed(&mut self, name: &str, failure: LiveFailure) {
        self.set_entry(name, Err(failure), Err(failure), false);
    }

    pub(super) fn set_limited(&mut self, name: &str, email: &str, obs: u64, reset: Option<u64>) {
        self.set_usage(name, email, obs, Some((100, reset)), None);
    }

    pub(super) fn set_avail(&mut self, name: &str, email: &str, obs: u64, pct: u8) {
        self.set_usage(name, email, obs, Some((pct, Some(obs + 7_200))), None);
    }

    pub(super) fn refresh_profiles_at(&mut self, profiles: &[&str], now_secs: u64) {
        let now = time_at(now_secs);
        self.app.accounts.test_now = Some(now);
        let list: Vec<String> = profiles.iter().map(|name| (*name).to_owned()).collect();
        let live = self.app.accounts.live.as_mut().unwrap();
        if !live.is_open() {
            live.open(&self.app.accounts.names, &self.app.accounts.identities, now);
            self.wait_live(&self.app.accounts.names.clone(), now);
        }
        let live = self.app.accounts.live.as_mut().unwrap();
        live.expire_cooldowns();
        let trigger = crate::tui::accounts::live_usage::Trigger::User;
        live.refresh_profiles(&list, &self.app.accounts.identities, trigger);
        self.wait_live(&list, now);
        self.app.accounts.refresh_if_due_at(now);
    }

    pub(super) fn refresh_all_at(&mut self, now_secs: u64) {
        let names = self.app.accounts.names.clone();
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        self.refresh_profiles_at(&refs, now_secs);
    }

    fn wait_live(&mut self, profiles: &[String], now: SystemTime) {
        let blocked: Vec<String> = {
            let guard = self.source.lock().unwrap();
            guard
                .entries
                .iter()
                .filter(|(_, entry)| entry.block)
                .map(|(name, _)| name.clone())
                .collect()
        };
        let deadline = Instant::now() + crate::test_watchdog::TEST_WATCHDOG;
        while Instant::now() < deadline {
            let live = self.app.accounts.live.as_mut().unwrap();
            live.tick(now);
            let done = profiles.iter().all(|name| {
                let refreshing = matches!(
                    live.fresh(name, now),
                    super::super::live_usage::Row::Refreshing
                );
                if blocked.contains(name) {
                    refreshing
                } else {
                    !refreshing
                }
            });
            if done {
                return;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        panic!("live usage did not settle");
    }

    pub(super) fn tick_at(&mut self, now_secs: u64) {
        let now = time_at(now_secs);
        self.app.accounts.test_now = Some(now);
        self.app.accounts.refresh_if_due_at(now);
    }

    pub(super) fn press(&mut self, code: KeyCode) {
        self.app
            .handle_key(KeyEvent::new(code, KeyModifiers::NONE), &self.state);
    }

    pub(super) fn draw_frame(
        &mut self,
        width: u16,
        height: u16,
        now_secs: u64,
        zone: TimeZone,
        error: Option<&str>,
    ) -> (Buffer, MouseTargets) {
        let now = time_at(now_secs);
        self.app.accounts.test_now = Some(now);
        let mut targets = MouseTargets::default();
        let buffer = draw(width, height, |frame| {
            targets = render_with_banner_at(frame, &mut self.app, &self.state, error, now, zone);
        });
        (buffer, targets)
    }

    pub(super) fn reads(&self) -> usize {
        self.source.lock().unwrap().reads.load(Ordering::SeqCst)
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        self.gate.store(true, Ordering::SeqCst);
        self.app.accounts.shutdown();
    }
}

pub(super) fn row_text(buffer: &Buffer, y: u16) -> String {
    (0..buffer.area.width)
        .map(|x| buffer[(x, y)].symbol())
        .collect()
}

pub(super) fn footer_text(buffer: &Buffer) -> String {
    row_text(buffer, buffer.area.height - 1)
}

#[test]
fn fresh_limit_raises_one_notice_with_reset_and_suggestion() {
    let mut rig = Rig::new(&["work", "personal"], "work");
    rig.set_verified_details(&[
        ("work", "work@example.com"),
        ("personal", "personal@example.com"),
    ]);
    let reset_same_day = T0_SECS + 7_200;
    rig.set_usage(
        "work",
        "work@example.com",
        T0_SECS,
        Some((100, Some(reset_same_day))),
        Some((30, Some(T0_SECS + 200_000))),
    );
    rig.set_usage(
        "personal",
        "personal@example.com",
        T0_SECS,
        Some((12, Some(T0_SECS + 10_000))),
        Some((8, Some(T0_SECS + 200_000))),
    );
    rig.refresh_all_at(T0_SECS);
    let states = rig.app.accounts.current_states_at(time_at(T0_SECS));
    assert_eq!(states[0].limited_reset_at, Some(reset_same_day));
    assert_eq!(states[0].limited_expiry, Some(reset_same_day));
    assert_eq!(states[1].limited_reset_at, None);
    assert_eq!(states[1].limited_expiry, None);

    let reads_before = rig.reads();
    let (buf, _) = rig.draw_frame(120, 24, T0_SECS, tz(0), None);
    assert_eq!(rig.reads(), reads_before);
    let footer = footer_text(&buf);
    assert!(
        footer.contains("! work limited, resets 14:00. n to switch to personal (12%)"),
        "{footer}"
    );
    let (bang_x, bang_y) = placeholder_position(&buf, "! work limited").unwrap();
    assert_eq!(buf[(bang_x, bang_y)].fg, RED);
    assert_eq!(buf[(bang_x + 2, bang_y)].fg, RED);
    assert_eq!(buf[(bang_x, bang_y)].bg, PANEL_BG);
    let (n_x, n_y) = placeholder_position(&buf, "n to switch").unwrap();
    assert_eq!(buf[(n_x, n_y)].fg, TEAL);

    let (shifted, _) = rig.draw_frame(120, 24, T0_SECS, tz(2), None);
    assert!(
        footer_text(&shifted)
            .contains("! work limited, resets 16:00. n to switch to personal (12%)")
    );

    rig.app.accounts.set_display(UsageDisplay::Left);
    let (left_buf, _) = rig.draw_frame(120, 24, T0_SECS, tz(0), None);
    assert!(
        footer_text(&left_buf)
            .contains("! work limited, resets 14:00. n to switch to personal (88% left)")
    );
    rig.app.accounts.set_display(UsageDisplay::Used);

    let next_day = T0_SECS + 4 * 86_400 + 7_200;
    rig.set_limited("work", "work@example.com", T0_SECS, Some(next_day));
    rig.set_usage("personal", "personal@example.com", T0_SECS, None, None);
    rig.refresh_all_at(T0_SECS);
    let (other_day, _) = rig.draw_frame(120, 24, T0_SECS, tz(0), None);
    let text = footer_text(&other_day);
    assert!(
        text.contains("! work limited, resets Dec 28 14:00. n to switch to personal")
            && !text.contains("()"),
        "{text}"
    );

    let jan_five = T0_SECS + 12 * 86_400 - 3 * 3_600 + 300;
    rig.set_limited("work", "work@example.com", T0_SECS, Some(jan_five));
    rig.refresh_profiles_at(&["work"], T0_SECS);
    let (single_day, _) = rig.draw_frame(120, 24, T0_SECS, tz(0), None);
    assert!(footer_text(&single_day).contains("resets Jan 5 09:05."));

    rig.set_limited("work", "work@example.com", T0_SECS, None);
    rig.refresh_all_at(T0_SECS);
    let no_reset_states = rig.app.accounts.current_states_at(time_at(T0_SECS));
    assert_eq!(no_reset_states[0].limited_reset_at, None);
    assert_eq!(no_reset_states[0].limited_expiry, Some(T0_SECS + 18_000));
    let (no_reset, _) = rig.draw_frame(120, 24, T0_SECS, tz(0), None);
    let text = footer_text(&no_reset);
    assert!(
        text.contains("! work limited. n to switch to personal") && !text.contains("resets"),
        "{text}"
    );

    rig.set_usage(
        "work",
        "work@example.com",
        T0_SECS,
        Some((100, Some(T0_SECS + 3_600))),
        Some((100, None)),
    );
    rig.refresh_profiles_at(&["work"], T0_SECS);
    let both_states = rig.app.accounts.current_states_at(time_at(T0_SECS));
    assert_eq!(both_states[0].limited_reset_at, None);
    assert_eq!(both_states[0].limited_expiry, Some(T0_SECS + 604_800));
}

#[test]
fn repeated_limited_reading_and_reset_time_change_do_not_retrigger() {
    let mut rig = Rig::new(&["work", "personal"], "work");
    rig.set_verified_details(&[
        ("work", "work@example.com"),
        ("personal", "personal@example.com"),
    ]);
    rig.set_limited("work", "work@example.com", T0_SECS, None);
    rig.set_avail("personal", "personal@example.com", T0_SECS, 10);
    rig.refresh_all_at(T0_SECS);
    let (first, _) = rig.draw_frame(120, 24, T0_SECS, tz(0), None);
    assert!(footer_text(&first).contains("! work limited. n to switch to personal (10%)"));

    rig.app.accounts.say(
        crate::claude_accounts::profile_state::Tone::Good,
        "Remove old: done".into(),
    );
    let reset_a = T0_SECS + 7_200;
    rig.set_limited("work", "work@example.com", T0_SECS + 30, Some(reset_a));
    rig.refresh_all_at(T0_SECS + 30);
    let (updated, _) = rig.draw_frame(120, 24, T0_SECS + 30, tz(0), None);
    assert!(footer_text(&updated).contains("! work limited, resets 14:00."));
    assert!(
        rig.app
            .accounts
            .controls
            .message()
            .as_deref()
            .is_some_and(|msg| msg.contains("Remove old: done"))
    );

    rig.press(KeyCode::Esc);
    let (after_esc, _) = rig.draw_frame(120, 24, T0_SECS + 31, tz(0), None);
    assert!(!footer_text(&after_esc).contains("work limited"));

    rig.set_limited(
        "work",
        "work@example.com",
        T0_SECS + 60,
        Some(reset_a + 120),
    );
    rig.refresh_all_at(T0_SECS + 60);
    let (after_jitter, _) = rig.draw_frame(120, 24, T0_SECS + 60, tz(0), None);
    assert!(!footer_text(&after_jitter).contains("work limited"));

    rig.set_usage(
        "work",
        "work@example.com",
        T0_SECS + 90,
        Some((100, Some(reset_a + 120))),
        Some((100, Some(T0_SECS + 200_000))),
    );
    rig.refresh_all_at(T0_SECS + 90);
    let (after_second_window, _) = rig.draw_frame(120, 24, T0_SECS + 90, tz(0), None);
    assert!(!footer_text(&after_second_window).contains("work limited"));
}

#[test]
fn reset_reading_or_expiry_plus_grace_clears_episode_and_rearms() {
    let mut rig = Rig::new(&["work", "personal"], "work");
    rig.set_verified_details(&[
        ("work", "work@example.com"),
        ("personal", "personal@example.com"),
    ]);
    let expiry = T0_SECS + 120;
    rig.set_limited("work", "work@example.com", T0_SECS, Some(expiry));
    rig.set_avail("personal", "personal@example.com", T0_SECS, 15);
    rig.refresh_all_at(T0_SECS);
    let (before_exp, _) = rig.draw_frame(120, 24, expiry - 1, tz(0), None);
    assert!(footer_text(&before_exp).contains("! work limited"));

    let (at_exp, _) = rig.draw_frame(120, 24, expiry, tz(0), None);
    assert!(!footer_text(&at_exp).contains("work limited"));

    let (re_shown, _) = rig.draw_frame(120, 24, expiry - 1, tz(0), None);
    assert!(footer_text(&re_shown).contains("! work limited"));
    rig.press(KeyCode::Esc);

    let subsec_reset =
        Timestamp::from_nanosecond(i128::from(expiry) * 1_000_000_000 + 750_000_000).unwrap();
    rig.set_entry(
        "work",
        Ok(live_account("work@example.com")),
        Ok(LiveClaudeUsage {
            observed: ts(T0_SECS),
            five_hour: Some(LiveWindow {
                used_percent: 100,
                resets_at: Some(subsec_reset),
            }),
            seven_day: None,
        }),
        false,
    );
    rig.refresh_profiles_at(&["work"], T0_SECS);
    let subsec_now = UNIX_EPOCH + Duration::new(expiry, 250_000_000);
    rig.app.accounts.test_now = Some(subsec_now);
    rig.app.accounts.refresh_if_due_at(subsec_now);
    assert!(
        rig.app
            .accounts
            .notices
            .has_episode(&live_account("work@example.com"))
    );

    rig.set_limited("work", "work@example.com", expiry + 30, Some(expiry + 55));
    rig.refresh_profiles_at(&["work"], expiry + 30);
    let (in_grace, _) = rig.draw_frame(120, 24, expiry + 30, tz(0), None);
    assert!(!footer_text(&in_grace).contains("work limited"));

    let past_grace = expiry + 55 + 60;
    rig.tick_at(past_grace);
    rig.set_limited(
        "work",
        "work@example.com",
        past_grace,
        Some(past_grace + 3_600),
    );
    rig.refresh_profiles_at(&["work"], past_grace);
    let (rearmed, _) = rig.draw_frame(120, 24, past_grace, tz(0), None);
    assert!(footer_text(&rearmed).contains("! work limited"));

    for (step, non_limited) in [
        live_usage_windows(past_grace + 60, Some((20, Some(past_grace + 3_600))), None),
        live_usage_windows(past_grace + 120, Some((85, Some(past_grace + 3_600))), None),
        live_usage_windows(past_grace + 180, None, None),
    ]
    .into_iter()
    .enumerate()
    {
        let t_clear = past_grace + 60 * (step as u64 + 1);
        let t_again = t_clear + 20;
        rig.press(KeyCode::Esc);
        rig.set_entry(
            "work",
            Ok(live_account("work@example.com")),
            Ok(non_limited),
            false,
        );
        rig.refresh_profiles_at(&["work"], t_clear);
        rig.set_limited("work", "work@example.com", t_again, Some(t_again + 3_600));
        rig.refresh_profiles_at(&["work"], t_again);
        let (buf, _) = rig.draw_frame(120, 24, t_again, tz(0), None);
        assert!(footer_text(&buf).contains("! work limited"), "step {step}");
    }
}

#[test]
fn stale_refreshing_and_failed_readings_neither_start_nor_clear_episode() {
    let mut rig = Rig::new(&["work", "waiting", "failed", "unverified"], "work");
    rig.set_verified_details(&[
        ("work", "work@example.com"),
        ("waiting", "waiting@example.com"),
        ("failed", "failed@example.com"),
    ]);
    rig.app.accounts.limits.insert(
        "failed".into(),
        Limits {
            five_hour: Some(Window {
                used: 1.0,
                resets_at: Some(T0_SECS + 7_200),
            }),
            seven_day: None,
            observed_at: T0_SECS,
        },
    );
    let reset = Some(T0_SECS + 7_200);
    rig.set_limited("work", "work@example.com", T0_SECS - 901, reset);
    rig.set_entry(
        "waiting",
        Ok(live_account("waiting@example.com")),
        Ok(live_usage_windows(T0_SECS, Some((100, reset)), None)),
        true,
    );
    rig.set_failed("failed", LiveFailure::TimedOut);
    rig.set_limited("unverified", "unverified@example.com", T0_SECS, reset);
    rig.refresh_all_at(T0_SECS);
    let (none_buf, _) = rig.draw_frame(120, 24, T0_SECS, tz(0), None);
    assert!(!footer_text(&none_buf).contains("limited"));

    rig.set_limited("work", "work@example.com", T0_SECS, reset);
    rig.refresh_profiles_at(&["work"], T0_SECS);
    let (active_buf, _) = rig.draw_frame(120, 24, T0_SECS, tz(0), None);
    assert!(footer_text(&active_buf).contains("! work limited"));

    rig.tick_at(T0_SECS + 901);
    let (stale_keeps, _) = rig.draw_frame(120, 24, T0_SECS + 901, tz(0), None);
    assert!(footer_text(&stale_keeps).contains("! work limited"));

    rig.set_failed("work", LiveFailure::TimedOut);
    rig.refresh_profiles_at(&["work"], T0_SECS + 910);
    let (failed_keeps, _) = rig.draw_frame(120, 24, T0_SECS + 910, tz(0), None);
    assert!(footer_text(&failed_keeps).contains("! work limited"));

    rig.set_entry(
        "work",
        Ok(live_account("work@example.com")),
        Ok(live_usage_windows(T0_SECS + 920, Some((100, reset)), None)),
        true,
    );
    rig.refresh_profiles_at(&["work"], T0_SECS + 920);
    let (refreshing_keeps, _) = rig.draw_frame(120, 24, T0_SECS + 920, tz(0), None);
    assert!(footer_text(&refreshing_keeps).contains("! work limited"));

    rig.press(KeyCode::Esc);
    rig.set_details(&[("work", r#"{"loggedIn":false}"#)]);
    rig.tick_at(T0_SECS + 930);
    let (signed_out, _) = rig.draw_frame(120, 24, T0_SECS + 930, tz(0), None);
    assert!(!footer_text(&signed_out).contains("work limited"));

    rig.gate.store(true, Ordering::SeqCst);
    rig.set_verified_details(&[("work", "work@example.com")]);
    rig.set_limited("work", "work@example.com", T0_SECS + 940, reset);
    rig.refresh_profiles_at(&["work"], T0_SECS + 940);
    let (still_dismissed, _) = rig.draw_frame(120, 24, T0_SECS + 940, tz(0), None);
    assert!(!footer_text(&still_dismissed).contains("work limited"));
}
