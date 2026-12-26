use super::*;
use crate::monitor::snapshot::{CodexConnections, MonitorSnapshot};
use crate::monitor::{CodexQuotaSnapshot, CodexQuotaWindow, mock_state};
use crate::tui::mouse_tests::app;
use crate::tui::tests::{buffer_text, draw, placeholder_position};
use crate::tui::{MonitorApp, MouseTargets, PURPLE, RED, TEAL, WHITE, YELLOW, render_at};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[path = "cards_view_tests.rs"]
mod view_tests;

fn fixed_now() -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(1_704_067_200)
}

fn row_text(buffer: &ratatui::buffer::Buffer, y: u16) -> String {
    (0..buffer.area.width)
        .map(|x| buffer[(x, y)].symbol())
        .collect::<String>()
}

#[cfg(unix)]
fn live_monitor_app(
    now: SystemTime,
    names: &[&str],
    selected: &str,
    claude_usage: impl Fn(
        &str,
    ) -> Result<
        crate::claude_accounts::live_usage::LiveClaudeUsage,
        crate::claude_accounts::live_usage::LiveFailure,
    > + Send
    + Sync
    + 'static,
    chatgpt_usage: impl Fn() -> Result<
        crate::providers::codex::live_usage::LiveChatGptUsage,
        crate::providers::codex::live_usage::LiveChatGptError,
    > + Send
    + Sync
    + 'static,
    account_emails: &[(&str, &str)],
) -> MonitorApp {
    use crate::claude_accounts::live_usage::LiveAccount;
    use std::collections::HashMap;
    use std::time::Instant;

    let email_map: HashMap<String, String> = account_emails
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
    let check_emails = email_map.clone();
    let mut accounts = Accounts::new(true);
    accounts.test_roster = quick::TestRoster::InMemory;
    accounts.identity_checked = Some(Instant::now() + Duration::from_secs(3600));
    accounts.names = names.iter().map(|name| (*name).to_owned()).collect();
    accounts.selected = selected.to_owned();
    accounts.identities = accounts
        .names
        .iter()
        .map(|name| {
            (
                name.clone(),
                if name == "default" {
                    "default".into()
                } else {
                    "test".into()
                },
            )
        })
        .collect();
    accounts.live = Some(live_usage::LiveUsage::new(
        move |name, _| {
            let email = check_emails
                .get(name)
                .cloned()
                .unwrap_or_else(|| format!("{name}@example.com"));
            Ok(LiveAccount {
                email,
                organization: "org".into(),
            })
        },
        move |name, _, _| claude_usage(name),
        move |_| chatgpt_usage(),
    ));
    accounts
        .live
        .as_mut()
        .unwrap()
        .open(&accounts.names, &accounts.identities, now);
    let deadline = Instant::now() + crate::test_watchdog::TEST_WATCHDOG;
    while Instant::now() < deadline {
        accounts.live.as_mut().unwrap().tick(now);
        let live = accounts.live.as_ref().unwrap();
        let claude_done = accounts.names.iter().all(|name| {
            !matches!(
                live.fresh(name, now),
                live_usage::Row::Refreshing | live_usage::Row::Unknown
            )
        });
        let chat_done = !matches!(
            live.chatgpt_fresh(None, now),
            live_usage::Row::Refreshing | live_usage::Row::Unknown
        );
        if claude_done && chat_done {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    let statuses: Vec<(String, String)> = accounts
        .names
        .iter()
        .map(|name| {
            let email = email_map
                .get(name)
                .cloned()
                .unwrap_or_else(|| format!("{name}@example.com"));
            (
                name.clone(),
                format!(r#"{{"loggedIn":true,"email":"{email}","orgId":"org"}}"#),
            )
        })
        .collect();
    accounts.details.request_with(true, move |_| {
        let refs: Vec<(&str, &str)> = statuses
            .iter()
            .map(|(name, json)| (name.as_str(), json.as_str()))
            .collect();
        Some(crate::claude_accounts::profile_state::Roster::from_status(
            &refs,
        ))
    });
    while Instant::now() < deadline {
        accounts.refresh_if_due_at(now);
        if !accounts.details.checking() {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    accounts.close();
    let mut app = app();
    app.accounts = accounts;
    app
}

#[cfg(unix)]
#[test]
fn full_band_at_150x40_renders_three_cards_windows_extra_lines_and_buttons() {
    use crate::claude_accounts::live_usage::{LiveClaudeUsage, LiveWindow};
    use crate::providers::codex::live_usage::{LiveChatGptUsage, LiveChatGptWindow};

    let now = fixed_now();
    let now_secs = now.duration_since(UNIX_EPOCH).unwrap().as_secs();
    let observed_at = now - Duration::from_secs(240);
    let observed = jiff::Timestamp::from_second((now_secs - 240) as i64).unwrap();
    let five_reset = jiff::Timestamp::from_second((now_secs + 3 * 3600) as i64).unwrap();
    let week_reset = jiff::Timestamp::from_second((now_secs + 5 * 86_400) as i64).unwrap();

    let mut app = live_monitor_app(
        now,
        &["default", "same", "work", "backup"],
        "default",
        move |name| {
            let (five, week) = match name {
                "default" | "same" => (42, 61),
                "work" => (20, 74),
                "backup" => (10, 74),
                _ => (10, 10),
            };
            Ok(LiveClaudeUsage {
                observed,
                five_hour: Some(LiveWindow {
                    used_percent: five,
                    resets_at: Some(five_reset),
                }),
                seven_day: Some(LiveWindow {
                    used_percent: week,
                    resets_at: Some(week_reset),
                }),
            })
        },
        move || {
            Ok(LiveChatGptUsage {
                primary: Some(LiveChatGptWindow {
                    used_percent: Some(85.0),
                    window_seconds: 18_000,
                    reset_at: now_secs + 2 * 3600,
                }),
                secondary: Some(LiveChatGptWindow {
                    used_percent: Some(40.0),
                    window_seconds: 604_800,
                    reset_at: now_secs + 6 * 86_400,
                }),
                observed_at,
                account_tag: "acct".into(),
            })
        },
        &[
            ("default", "shared@example.com"),
            ("same", "shared@example.com"),
            ("work", "work@example.com"),
            ("backup", "backup@example.com"),
        ],
    );

    let mut state: MonitorSnapshot = mock_state().into();
    state.active.truncate(2);
    state.active[0].provider = Some("anthropic".into());
    state.active[0].queue_place = None;
    state.active[0].codex_source = None;
    state.active[1].provider = Some("codex".into());
    state.active[1].queue_place = Some(1);
    state.active[1].codex_source = Some("api key".into());

    let mut r1 = state.recent[0].clone();
    r1.provider = Some("codex".into());
    r1.codex_source = Some("api key (from chatgpt: usage limit)".into());
    let mut r2 = r1.clone();
    r2.codex_source = Some("chatgpt".into());
    let mut r3 = r1.clone();
    r3.codex_source = Some("chatgpt (from api key: rejected credential)".into());
    let mut r4 = r1.clone();
    r4.codex_source = None;
    let mut r5 = r1.clone();
    r5.provider = Some("anthropic".into());
    r5.codex_source = None;
    state.recent = vec![r1, r2, r3, r4, r5];
    state.codex_connections = Some(CodexConnections {
        queued_attempts: 1,
        handshakes_in_flight: 2,
        handshake_spacing_ms: 500,
        websocket_reused: 3,
        websocket_new: 1,
        http_fallbacks: 4,
        origin_403: 5,
    });

    let mut targets = MouseTargets::default();
    let buffer = draw(150, 40, |frame| {
        targets = render_at(frame, &mut app, &state, now, jiff::tz::TimeZone::UTC);
    });
    let text = buffer_text(&buffer);
    let band: Vec<String> = (1..7).map(|y| row_text(&buffer, y)).collect();
    let band_text = band.join("\n");

    assert_eq!(targets.card_bodies.len(), 3);
    assert_eq!(targets.card_buttons.len(), 2);
    for button in &targets.card_buttons {
        let drawn: String = (button.area.x..button.area.right())
            .map(|x| buffer[(x, button.area.y)].symbol())
            .collect();
        assert_eq!(drawn, "[↻ 4m]");
    }

    assert!(band[0].contains("Claude · default"), "{band_text}");
    assert!(band[0].contains("Codex"), "{band_text}");
    assert!(band[0].contains("Connections"), "{band_text}");
    assert_eq!(band[0].matches("[↻ 4m]").count(), 2, "{band_text}");

    assert!(
        band_text.contains("5h   ") && band_text.contains("42%"),
        "{band_text}"
    );
    assert!(
        band_text.contains("week ") && band_text.contains("61% ▲"),
        "{band_text}"
    );
    assert!(band_text.contains("85.0% !"), "{band_text}");
    assert!(band_text.contains("40.0% ▲"), "{band_text}");
    assert!(band_text.contains('┃'), "{band_text}");
    assert!(band_text.contains("1 active 0 queued"), "{band_text}");
    assert!(band_text.contains("1 active 1 queued"), "{band_text}");
    assert!(
        band_text.contains("3 more · fullest week 74% work"),
        "{band_text}"
    );
    assert!(
        band_text.contains("API key requests 2 · outside the plan"),
        "{band_text}"
    );
    assert!(band_text.contains("queue 1  handshakes 2"), "{band_text}");
    assert!(
        band_text.contains("starts 2.0/s  reused 75%"),
        "{band_text}"
    );
    assert!(
        band_text.contains("HTTP fallbacks 4  origin 403 5"),
        "{band_text}"
    );

    let (tick_x, tick_y) = placeholder_position(&buffer, "┃").unwrap();
    assert_eq!(buffer[(tick_x, tick_y)].fg, WHITE);
    let (bang_x, bang_y) = placeholder_position(&buffer, "!").unwrap();
    assert_eq!(buffer[(bang_x, bang_y)].fg, RED);
    let (ahead_x, ahead_y) = placeholder_position(&buffer, "▲").unwrap();
    assert_eq!(buffer[(ahead_x, ahead_y)].fg, YELLOW);
    let claude_bar_x = (1..58)
        .find(|&x| buffer[(x, 2)].symbol() == "█")
        .expect("claude bar missing");
    assert_eq!(buffer[(claude_bar_x, 2)].fg, PURPLE);
    let codex_bar_x = (58..116)
        .find(|&x| buffer[(x, 3)].symbol() == "█")
        .expect("codex week bar missing");
    assert_eq!(buffer[(codex_bar_x, 3)].fg, TEAL);
    assert!(text.contains("Sessions"));
    app.accounts.shutdown();
}

#[cfg(unix)]
#[test]
fn collapse_at_120x36_119x36_120x35_and_80x24_with_more_count() {
    use crate::claude_accounts::live_usage::{LiveClaudeUsage, LiveWindow};
    use crate::providers::codex::live_usage::{LiveChatGptUsage, LiveChatGptWindow};

    let now = fixed_now();
    let now_secs = now.duration_since(UNIX_EPOCH).unwrap().as_secs();
    let observed_at = now - Duration::from_secs(180);
    let observed = jiff::Timestamp::from_second((now_secs - 180) as i64).unwrap();
    let week_reset = jiff::Timestamp::from_second((now_secs + 5 * 86_400) as i64).unwrap();

    let mut app = live_monitor_app(
        now,
        &["very-long-profile-name"],
        "very-long-profile-name",
        move |_| {
            Ok(LiveClaudeUsage {
                observed,
                five_hour: Some(LiveWindow {
                    used_percent: 42,
                    resets_at: Some(
                        jiff::Timestamp::from_second((now_secs + 3600) as i64).unwrap(),
                    ),
                }),
                seven_day: Some(LiveWindow {
                    used_percent: 61,
                    resets_at: Some(week_reset),
                }),
            })
        },
        move || {
            Ok(LiveChatGptUsage {
                primary: Some(LiveChatGptWindow {
                    used_percent: Some(85.0),
                    window_seconds: 18_000,
                    reset_at: now_secs + 3600,
                }),
                secondary: Some(LiveChatGptWindow {
                    used_percent: Some(72.0),
                    window_seconds: 604_800,
                    reset_at: now_secs + 5 * 86_400,
                }),
                observed_at,
                account_tag: "acct".into(),
            })
        },
        &[],
    );
    let mut state: MonitorSnapshot = mock_state().into();
    state.codex_connections = Some(CodexConnections {
        queued_attempts: 2,
        handshakes_in_flight: 1,
        handshake_spacing_ms: 500,
        websocket_reused: 3,
        websocket_new: 1,
        http_fallbacks: 0,
        origin_403: 4,
    });

    let full = draw(120, 36, |frame| {
        render_at(frame, &mut app, &state, now, jiff::tz::TimeZone::UTC)
    });
    assert_eq!(placeholder_position(&full, "Connections").unwrap().1, 1);
    assert_eq!(placeholder_position(&full, "Sessions").unwrap().1, 7);

    for (w, h) in [(119, 36), (120, 35)] {
        let collapsed = draw(w, h, |frame| {
            render_at(frame, &mut app, &state, now, jiff::tz::TimeZone::UTC)
        });
        let line = row_text(&collapsed, 1);
        assert_eq!(
            placeholder_position(&collapsed, "Sessions").unwrap().1,
            2,
            "{w}x{h} should collapse to one line"
        );
        assert!(
            line.contains("Claude · very-lon… 5h 42% wk 61% ▲"),
            "{line}"
        );
        assert!(line.contains("Codex 5h 85.0% ! wk 72.0% ▲"), "{line}");
        assert!(line.contains("queue 2 reuse 75% 403 4"), "{line}");
        assert!(!line.contains("fallback"), "{line}");
        assert!(line.contains("[↻ 3m]"), "{line}");
        assert!(line.contains('│'), "{line}");
    }

    let mut narrow_targets = MouseTargets::default();
    let narrow = draw(80, 24, |frame| {
        narrow_targets = render_at(frame, &mut app, &state, now, jiff::tz::TimeZone::UTC);
    });
    let line = row_text(&narrow, 1);
    assert_eq!(placeholder_position(&narrow, "Sessions").unwrap().1, 2);
    assert!(
        line.contains("Claude · very-lon… 5h 42% wk 61% ▲"),
        "{line}"
    );
    assert!(line.contains("+1 more"), "{line}");
    assert!(!line.contains("Codex"), "{line}");
    assert!(!line.contains("queue"), "{line}");
    assert!(line.contains("[↻ 3m]"), "{line}");
    assert_eq!(narrow_targets.card_buttons.len(), 1);
    let btn = narrow_targets.card_buttons[0].area;
    let drawn_btn: String = (btn.x..btn.right())
        .map(|x| narrow[(x, btn.y)].symbol())
        .collect();
    assert_eq!(drawn_btn, "[↻ 3m]");
    app.accounts.shutdown();
}

#[cfg(unix)]
#[test]
fn card_without_fresh_value_shows_state_lines() {
    use crate::claude_accounts::live_usage::{LiveAccount, LiveClaudeUsage, LiveFailure};
    use crate::providers::codex::live_usage::LiveChatGptFailure;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Instant;

    let now = fixed_now();
    let state: MonitorSnapshot = mock_state().into();

    let mut unchecked = app();
    unchecked.accounts = Accounts::new(true);
    unchecked.accounts.test_roster = quick::TestRoster::InMemory;
    unchecked.accounts.names = vec!["default".into()];
    unchecked.accounts.selected = "default".into();
    unchecked
        .accounts
        .identities
        .insert("default".into(), "id-default".into());
    unchecked.accounts.identity_checked = Some(Instant::now() + Duration::from_secs(3600));
    let buf = draw(150, 40, |frame| {
        render_at(frame, &mut unchecked, &state, now, jiff::tz::TimeZone::UTC)
    });
    let band = (1..7)
        .map(|y| row_text(&buf, y))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(band.contains("not checked"), "{band}");
    assert!(band.contains("[↻]"), "{band}");

    let gate = Arc::new(AtomicBool::new(false));
    let held = gate.clone();
    let mut refreshing = app();
    refreshing.accounts = Accounts::new(true);
    refreshing.accounts.test_roster = quick::TestRoster::InMemory;
    refreshing.accounts.names = vec!["default".into()];
    refreshing.accounts.selected = "default".into();
    refreshing
        .accounts
        .identities
        .insert("default".into(), "id-default".into());
    refreshing.accounts.identity_checked = Some(Instant::now() + Duration::from_secs(3600));
    refreshing.accounts.live = Some(live_usage::LiveUsage::new(
        move |_, cancel| {
            while !held.load(Ordering::SeqCst) && !cancel.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(2));
            }
            Ok(LiveAccount {
                email: "default@example.com".into(),
                organization: "org".into(),
            })
        },
        |_, _, _| Err(LiveFailure::NotAvailable),
        |_| Err(LiveChatGptFailure::NotConfigured.into()),
    ));
    refreshing.accounts.start_monitor_once_at(now);
    let buf = draw(150, 40, |frame| {
        render_at(frame, &mut refreshing, &state, now, jiff::tz::TimeZone::UTC)
    });
    let band = (1..7)
        .map(|y| row_text(&buf, y))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(band.contains("refreshing"), "{band}");
    assert!(band.contains("[↻ …]"), "{band}");
    gate.store(true, Ordering::SeqCst);
    refreshing.accounts.shutdown();

    let stale_observed = now - Duration::from_secs(17 * 60);
    let stale_ts = jiff::Timestamp::from_second(
        stale_observed.duration_since(UNIX_EPOCH).unwrap().as_secs() as i64,
    )
    .unwrap();
    let mut stale_app = live_monitor_app(
        now,
        &["default"],
        "default",
        move |_| {
            Ok(LiveClaudeUsage {
                observed: stale_ts,
                five_hour: None,
                seven_day: None,
            })
        },
        || Err(LiveChatGptFailure::TimedOut.into()),
        &[],
    );
    let buf = draw(150, 40, |frame| {
        render_at(frame, &mut stale_app, &state, now, jiff::tz::TimeZone::UTC)
    });
    let band = (1..7)
        .map(|y| row_text(&buf, y))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(band.contains("stale 17m"), "{band}");
    assert!(band.contains("[↻ 17m]"), "{band}");
    let (sx, sy) = placeholder_position(&buf, "stale 17m").unwrap();
    assert_eq!(buf[(sx, sy)].fg, YELLOW);
    let (bx, by) = placeholder_position(&buf, "17m]").unwrap();
    assert_eq!(buf[(bx, by)].fg, YELLOW);
    assert!(band.contains("unknown · timed out"), "{band}");
    stale_app.accounts.shutdown();

    let fresh_ts =
        jiff::Timestamp::from_second(now.duration_since(UNIX_EPOCH).unwrap().as_secs() as i64)
            .unwrap();
    let mut no_limits = live_monitor_app(
        now,
        &["default"],
        "default",
        move |_| {
            Ok(LiveClaudeUsage {
                observed: fresh_ts,
                five_hour: None,
                seven_day: None,
            })
        },
        || Err(LiveChatGptFailure::NotConfigured.into()),
        &[],
    );
    let buf = draw(150, 40, |frame| {
        render_at(frame, &mut no_limits, &state, now, jiff::tz::TimeZone::UTC)
    });
    let band = (1..7)
        .map(|y| row_text(&buf, y))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(band.contains("no limits reported"), "{band}");
    assert!(band.contains("[↻ <1m]"), "{band}");
    no_limits.accounts.shutdown();

    let hold = Arc::new(AtomicBool::new(false));
    let hold_check = hold.clone();
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let calls_check = calls.clone();
    let mut keep_fresh = app();
    keep_fresh.accounts = Accounts::new(true);
    keep_fresh.accounts.test_roster = quick::TestRoster::InMemory;
    keep_fresh.accounts.names = vec!["default".into()];
    keep_fresh.accounts.selected = "default".into();
    keep_fresh
        .accounts
        .identities
        .insert("default".into(), "default".into());
    keep_fresh.accounts.identity_checked = Some(Instant::now() + Duration::from_secs(3600));
    keep_fresh.accounts.live = Some(live_usage::LiveUsage::new(
        move |_, cancel| {
            if calls_check.fetch_add(1, Ordering::SeqCst) > 0 {
                while !hold_check.load(Ordering::SeqCst) && !cancel.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(2));
                }
            }
            Ok(LiveAccount {
                email: "default@example.com".into(),
                organization: "org".into(),
            })
        },
        move |_, _, _| {
            Ok(LiveClaudeUsage {
                observed: fresh_ts,
                five_hour: Some(crate::claude_accounts::live_usage::LiveWindow {
                    used_percent: 42,
                    resets_at: Some(fresh_ts + jiff::SignedDuration::from_hours(2)),
                }),
                seven_day: None,
            })
        },
        |_| Err(LiveChatGptFailure::NotConfigured.into()),
    ));
    keep_fresh.accounts.start_monitor_once_at(now);
    keep_fresh.accounts.details.request_with(true, |_| {
        Some(crate::claude_accounts::profile_state::Roster::from_status(
            &[(
                "default",
                r#"{"loggedIn":true,"email":"default@example.com","orgId":"org"}"#,
            )],
        ))
    });
    let deadline = Instant::now() + crate::test_watchdog::TEST_WATCHDOG;
    while Instant::now() < deadline {
        keep_fresh.accounts.refresh_if_due_at(now);
        if !keep_fresh.accounts.details.checking()
            && matches!(
                keep_fresh
                    .accounts
                    .live
                    .as_ref()
                    .unwrap()
                    .fresh("default", now),
                live_usage::Row::Fresh(..)
            )
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    keep_fresh
        .accounts
        .live
        .as_mut()
        .unwrap()
        .expire_cooldowns();
    keep_fresh.accounts.reload_overview_at(now);
    let kept = draw(150, 40, |frame| {
        render_at(frame, &mut keep_fresh, &state, now, jiff::tz::TimeZone::UTC)
    });
    let claude_card = (1..7)
        .map(|y| (0..58).map(|x| kept[(x, y)].symbol()).collect::<String>())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        claude_card.contains("42%")
            && claude_card.contains("[↻ …]")
            && !claude_card.contains("refreshing"),
        "{claude_card}"
    );
    hold.store(true, Ordering::SeqCst);
    keep_fresh.accounts.shutdown();
}

#[test]
fn attached_monitor_shows_claude_unknown_and_codex_reported_limits_with_age() {
    let now = fixed_now();
    let now_secs = now.duration_since(UNIX_EPOCH).unwrap().as_secs();
    let mut state: MonitorSnapshot = mock_state().into();
    state.codex_quota = Some(CodexQuotaSnapshot {
        observed_at: now - Duration::from_secs(4 * 60),
        primary: Some(CodexQuotaWindow {
            used_percent: Some(30.0),
            window_minutes: Some(300),
            reset_at: Some(now_secs + 2 * 3600),
        }),
        secondary: Some(CodexQuotaWindow {
            used_percent: Some(55.0),
            window_minutes: Some(10_080),
            reset_at: Some(now_secs + 5 * 86_400),
        }),
    });
    let mut app = app();
    let buf = draw(150, 40, |frame| {
        render_at(frame, &mut app, &state, now, jiff::tz::TimeZone::UTC)
    });
    let band = (1..7)
        .map(|y| row_text(&buf, y))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(band.contains(" Claude "), "{band}");
    assert!(!band.contains("Claude ·"), "{band}");
    assert!(band.contains("Unknown"), "{band}");
    assert!(!band.contains("more profiles"), "{band}");
    assert!(!band.contains('↻'), "{band}");
    assert!(band.contains("4m ago"), "{band}");
    assert!(band.contains("30.0%") && band.contains("55.0%"), "{band}");

    state.codex_quota.as_mut().unwrap().observed_at = now - Duration::from_secs(17 * 60);
    let stale_buf = draw(150, 40, |frame| {
        render_at(frame, &mut app, &state, now, jiff::tz::TimeZone::UTC)
    });
    let stale_band = (1..7)
        .map(|y| row_text(&stale_buf, y))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(stale_band.contains("stale 17m"), "{stale_band}");
    let (sx, sy) = placeholder_position(&stale_buf, "stale 17m").unwrap();
    assert_eq!(stale_buf[(sx, sy)].fg, YELLOW);
}
