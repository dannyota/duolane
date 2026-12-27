use super::*;
use crate::claude_accounts::live_usage::{LiveAccount, LiveClaudeUsage, LiveFailure, LiveWindow};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

type Outcome = Result<(u8, i64), LiveFailure>;

fn login(name: &str) -> &str {
    name.split('-').next().unwrap()
}

const PROFILES: [(&str, LiveFailure); 6] = [
    ("slow", LiveFailure::TimedOut),
    ("busy", LiveFailure::CheckThrottled(None)),
    ("broken", LiveFailure::NotAvailable),
    ("out", LiveFailure::SignedOut),
    ("off", LiveFailure::AccessDisabled),
    ("bare", LiveFailure::CheckThrottled(None)),
];

fn send(name: &str, fields: &[(&str, &str, String)]) {
    let mut headers = http::HeaderMap::new();
    for (period, field, value) in fields {
        headers.insert(
            http::HeaderName::try_from(format!("anthropic-ratelimit-unified-{period}-{field}"))
                .unwrap(),
            value.parse().unwrap(),
        );
    }
    crate::claude_accounts::limits::record(Some(name), http::StatusCode::OK, &headers);
}

fn record(name: &str, five_hour: &str, seven_day: &str) {
    let now = crate::claude_accounts::limits::now();
    send(
        name,
        &[
            ("5h", "utilization", five_hour.into()),
            ("5h", "reset", (now + 3600).to_string()),
            ("7d", "utilization", seven_day.into()),
            ("7d", "reset", (now + 600_000).to_string()),
        ],
    );
}

fn usage(used: u8, age: i64) -> LiveClaudeUsage {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    let now = now.as_secs() as i64;
    LiveClaudeUsage {
        observed: jiff::Timestamp::from_second(now - age).unwrap(),
        five_hour: (used != u8::MAX).then(|| LiveWindow {
            used_percent: used,
            resets_at: Some(jiff::Timestamp::from_second(now + 3600).unwrap()),
        }),
        seven_day: None,
    }
}

fn failed(profiles: &[(&'static str, LiveFailure)]) -> Accounts {
    let profiles: Vec<_> = profiles
        .iter()
        .map(|(name, failure)| (*name, Err(*failure)))
        .collect();
    checked(&profiles, |name| login(name).to_owned(), Arc::default())
}

fn checked(
    profiles: &[(&'static str, Outcome)],
    found: fn(&str) -> String,
    reads: Arc<AtomicUsize>,
) -> Accounts {
    let now = SystemTime::now();
    let mut accounts = Accounts::new(true);
    accounts.test_roster = quick::TestRoster::InMemory;
    accounts.identity_checked = Some(Instant::now() + Duration::from_secs(3600));
    accounts.names = profiles
        .iter()
        .map(|(name, _)| (*name).to_owned())
        .collect();
    accounts.selected = "busy".into();
    accounts.identities = accounts
        .names
        .iter()
        .map(|name| (name.clone(), "test".into()))
        .collect();
    let outcomes: std::collections::BTreeMap<_, _> = profiles.iter().copied().collect();
    accounts.live = Some(live_usage::LiveUsage::new(
        move |name, _| {
            Ok(LiveAccount {
                email: found(name),
                organization: "org".into(),
            })
        },
        move |name, _, _| {
            let read = reads.fetch_add(1, Ordering::SeqCst);
            let failure = outcomes.values().find_map(|outcome| outcome.err());
            match (outcomes[name], failure) {
                (Ok(_), Some(failure)) if read == 0 => Err(failure),
                (Ok((used, age)), _) => Ok(usage(used, age)),
                (Err(_), _) if read >= outcomes.len() => Ok(usage(7, 0)),
                (Err(failure), _) => Err(failure),
            }
        },
        |_| Err(crate::providers::codex::live_usage::LiveChatGptFailure::NotConfigured.into()),
    ));
    accounts
        .live
        .as_mut()
        .unwrap()
        .open(&accounts.names, &accounts.identities, now);
    let statuses: Vec<_> = profiles
        .iter()
        .map(|(name, _)| {
            let email = login(name);
            let json = format!(r#"{{"loggedIn":true,"email":"{email}","orgId":"org"}}"#);
            (*name, json)
        })
        .collect();
    accounts.details.request_with(true, move |_| {
        let statuses: Vec<_> = statuses
            .iter()
            .map(|(name, json)| (*name, json.as_str()))
            .collect();
        Some(crate::claude_accounts::profile_state::Roster::from_status(
            &statuses,
        ))
    });
    let deadline = Instant::now() + crate::test_watchdog::TEST_WATCHDOG;
    loop {
        accounts.details.poll();
        accounts.live.as_mut().unwrap().tick(now);
        let live = accounts.live.as_ref().unwrap();
        if !accounts.details.checking()
            && profiles.iter().all(|(name, _)| {
                matches!(
                    live.fresh(name, now),
                    live_usage::Row::Failed(_) | live_usage::Row::Fresh(..)
                )
            })
        {
            break;
        }
        assert!(Instant::now() < deadline, "scheduler did not finish");
        std::thread::sleep(Duration::from_millis(2));
    }
    accounts.poll_proxy_readings(now);
    accounts
}

fn render(accounts: &mut Accounts, now: SystemTime) -> String {
    let snapshot = crate::monitor::mock_state().into();
    crate::tui::tests::buffer_text(&crate::tui::tests::draw(160, 20, |frame| {
        accounts.render_at(frame, frame.area(), &snapshot, now, jiff::tz::TimeZone::UTC)
    }))
}

fn row<'a>(text: &'a str, name: &str) -> &'a str {
    text.lines()
        .find(|line| {
            line.split_whitespace()
                .skip(1)
                .take(3)
                .any(|word| word == name)
        })
        .unwrap_or_else(|| panic!("missing row {name} in {text}"))
}

#[test]
fn a_failed_check_shows_the_reading_unless_signed_out_or_disabled() {
    for name in ["slow", "busy", "broken", "out", "off"] {
        record(name, "0.42", "0.11");
    }
    let mut accounts = failed(&PROFILES);
    let now = SystemTime::now();
    let text = render(&mut accounts, now);
    for name in ["slow", "busy", "broken"] {
        let line = row(&text, name);
        assert!(line.contains("42%") && line.contains("proxy <1m"), "{text}");
    }
    for (name, reason) in [("out", "signed out"), ("off", "access disabled")] {
        let line = row(&text, name);
        assert!(line.contains(&format!("unknown · {reason}")), "{text}");
        assert!(!line.contains("42%"), "{text}");
    }
    assert!(row(&text, "bare").contains("unknown · check throttled"));
    assert!(text.contains("3 of 6 with fresh usage"), "{text}");

    let card = accounts.claude_card(now);
    assert!(matches!(
        card.header_right,
        cards::CardHeaderRight::Proxy { .. }
    ));
    let cards::CardContent::Windows { windows, .. } = card.content else {
        panic!("card shows no windows");
    };
    assert_eq!(windows[0].as_ref().unwrap().used_percent, Some(42.0));
    accounts.close();
}

#[test]
fn a_reading_counts_for_fifteen_minutes_and_drops_passed_windows() {
    record("busy", "0.9", "0.11");
    let mut accounts = failed(&[("busy", LiveFailure::CheckThrottled(None))]);
    let now = SystemTime::now();
    let at = |minutes: u64| now + Duration::from_secs(minutes * 60);

    let young = render(&mut accounts, at(14));
    let line = row(&young, "busy");
    assert!(
        line.contains("90%") && line.contains("near limit") && line.contains("proxy 14m"),
        "{young}"
    );
    assert!(young.contains("1 of 1 with fresh usage"), "{young}");

    let old = render(&mut accounts, at(16));
    let line = row(&old, "busy");
    assert!(
        line.contains("90%") && line.contains("available") && line.contains("proxy 16m"),
        "{old}"
    );
    assert!(old.contains("0 of 1 with fresh usage"), "{old}");

    let reset = render(&mut accounts, at(61));
    let line = row(&reset, "busy");
    assert!(!line.contains("90%") && line.contains("11%"), "{reset}");
    accounts.close();
}

fn monitor(accounts: Accounts) -> crate::tui::MonitorApp {
    crate::tui::MonitorApp {
        accounts,
        request_filter: Default::default(),
        drawer_open: true,
        active_resize: Default::default(),
        usage_open: false,
        listen_url: String::new(),
        setup_text: String::new(),
        show_setup: false,
        show_help: false,
        detail: None,
        focus: crate::tui::FocusPane::Sessions,
        selected: 0,
        recent_selected: 0,
        tick: 0,
        phase: crate::tui::MonitorPhase::Running,
        shutdown: None,
        shutdown_complete: None,
    }
}

fn screen(
    app: &mut crate::tui::MonitorApp,
    width: u16,
    height: u16,
) -> (String, crate::tui::mouse::MouseTargets) {
    let snapshot = crate::monitor::mock_state().into();
    let mut targets = Default::default();
    let text = crate::tui::tests::buffer_text(&crate::tui::tests::draw(width, height, |frame| {
        targets = crate::tui::render_at(
            frame,
            app,
            &snapshot,
            SystemTime::now(),
            jiff::tz::TimeZone::UTC,
        );
    }));
    (text, targets)
}

fn check_again(accounts: &mut Accounts, name: &str) {
    let names = [name.to_owned()];
    let live = accounts.live.as_mut().unwrap();
    live.expire_cooldowns();
    live.refresh_profiles(&names, &accounts.identities, live_usage::Trigger::User);
    let deadline = Instant::now() + crate::test_watchdog::TEST_WATCHDOG;
    loop {
        accounts.live.as_mut().unwrap().tick(SystemTime::now());
        let live = accounts.live.as_ref().unwrap();
        if !matches!(
            live.fresh(name, SystemTime::now()),
            live_usage::Row::Failed(_) | live_usage::Row::Refreshing
        ) {
            break;
        }
        assert!(Instant::now() < deadline, "the second check did not finish");
        std::thread::sleep(Duration::from_millis(2));
    }
    accounts.poll_proxy_readings(SystemTime::now());
}

#[test]
fn profiles_of_one_account_show_its_newest_reading() {
    record("team-stale", "1.0", "0.11");
    let mut accounts = checked(
        &[
            ("team-stale", Err(LiveFailure::NotAvailable)),
            ("team-live", Ok((5, 60))),
        ],
        |name| login(name).to_owned(),
        Arc::default(),
    );
    check_again(&mut accounts, "team-live");
    let now = SystemTime::now();
    let text = render(&mut accounts, now);
    for name in ["team-stale", "team-live"] {
        let line = row(&text, name);
        assert!(line.contains("100%") && line.contains("limited"), "{text}");
        assert!(line.contains("proxy <1m") && !line.contains('★'), "{text}");
    }
    let states = accounts.current_states_at(now);
    assert!(
        states
            .iter()
            .all(|state| !state.suggested && state.is_limited())
    );
    accounts.close();
}

#[test]
fn a_newer_live_value_of_a_twin_is_shown_as_live() {
    record("team-stale", "0.05", "0.11");
    let mut accounts = checked(
        &[
            ("team-stale", Err(LiveFailure::NotAvailable)),
            ("team-live", Ok((88, 0))),
        ],
        |name| login(name).to_owned(),
        Arc::default(),
    );
    check_again(&mut accounts, "team-live");
    let text = render(&mut accounts, SystemTime::now());
    let line = row(&text, "team-stale");
    assert!(line.contains("88%") && !line.contains("proxy"), "{text}");
    assert!(!line.contains("unknown"), "{text}");
    accounts.close();
}

#[test]
fn a_login_the_check_contradicts_shows_no_reading_and_checks_details_again() {
    record("moved", "0.42", "0.11");
    record("out", "0.42", "0.11");
    let mut accounts = checked(
        &[
            ("moved", Err(LiveFailure::NotAvailable)),
            ("out", Err(LiveFailure::SignedOut)),
        ],
        |name| format!("elsewhere-{name}"),
        Arc::default(),
    );
    let now = SystemTime::now();
    let text = render(&mut accounts, now);
    assert!(!row(&text, "moved").contains("42%"), "{text}");
    assert!(accounts.overview_details_need_check("moved", now));
    assert!(accounts.overview_details_need_check("out", now));
    accounts.close();
}

#[test]
fn a_reading_raises_no_limit_notice() {
    record("busy", "1.0", "0.11");
    let accounts = failed(&[("busy", LiveFailure::CheckThrottled(None))]);
    let mut app = monitor(accounts);
    let (text, _) = screen(&mut app, 160, 40);
    assert!(text.contains("100%"), "{text}");
    app.accounts.sync_limit_notices_at(SystemTime::now());
    let (text, _) = screen(&mut app, 160, 40);
    assert!(!text.contains("! busy limited"), "{text}");
    app.accounts.close();
}

#[test]
fn the_header_chip_and_the_confirmation_drop_the_number_before_the_mark() {
    record("busy", "0.42", "0.11");
    let accounts = failed(&[("busy", LiveFailure::CheckThrottled(None))]);
    let mut app = monitor(accounts);
    let mut mark_alone = false;
    for width in 30..=160 {
        let (text, _) = screen(&mut app, width, 40);
        let header = text.lines().next().unwrap();
        if header.contains("42%") {
            assert!(header.contains("proxy <1m"), "{width}: {header}");
        }
        mark_alone |= header.contains("proxy <1m") && !header.contains("42%");
    }
    assert!(mark_alone);

    app.accounts.pending = Some(("busy".into(), "failed".into(), None));
    let wide = app.accounts.pending_detail(60).unwrap();
    assert!(
        wide.contains("42%") && wide.ends_with("proxy <1m"),
        "{wide}"
    );
    for width in [9, 19] {
        let narrow = app.accounts.pending_detail(width).unwrap();
        assert!(
            narrow.ends_with("proxy <1m") && !narrow.contains('%'),
            "{narrow}"
        );
    }
    app.accounts.close();
}

#[test]
fn the_card_button_shows_the_reading_age_and_refreshes_and_success_replaces_it() {
    record("busy", "0.42", "0.11");
    let reads = Arc::new(AtomicUsize::new(0));
    let accounts = checked(
        &[("busy", Err(LiveFailure::CheckThrottled(None)))],
        |name| name.to_owned(),
        reads.clone(),
    );
    let mut app = monitor(accounts);
    let (text, targets) = screen(&mut app, 120, 36);
    assert!(text.contains("[↻ proxy <1m]"), "{text}");
    let button = targets
        .card_buttons
        .iter()
        .find(|button| matches!(button.source, crate::tui::mouse::CardRefresh::Claude(_)))
        .unwrap()
        .area;
    app.accounts.live.as_mut().unwrap().expire_cooldowns();
    let state = crate::monitor::mock_state().into();
    for kind in [
        crossterm::event::MouseEventKind::Down(crossterm::event::MouseButton::Left),
        crossterm::event::MouseEventKind::Up(crossterm::event::MouseButton::Left),
    ] {
        app.handle_mouse(
            crossterm::event::MouseEvent {
                kind,
                column: button.x,
                row: button.y,
                modifiers: crossterm::event::KeyModifiers::NONE,
            },
            &state,
            &targets,
        );
    }
    let deadline = Instant::now() + crate::test_watchdog::TEST_WATCHDOG;
    loop {
        app.accounts.poll_live_at(SystemTime::now());
        let live = app.accounts.live.as_ref().unwrap();
        if matches!(
            live.fresh("busy", SystemTime::now()),
            live_usage::Row::Fresh(..)
        ) {
            break;
        }
        assert!(Instant::now() < deadline, "the click did not refresh");
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(reads.load(Ordering::SeqCst), 2);
    let (text, _) = screen(&mut app, 120, 36);
    assert!(text.contains("7%") && !text.contains("proxy"), "{text}");
    app.accounts.close();
}

#[test]
fn the_switcher_shows_bars_only_for_a_young_reading() {
    record("busy", "0.42", "0.11");
    let mut accounts = failed(&[
        ("busy", LiveFailure::CheckThrottled(None)),
        ("other", LiveFailure::NotAvailable),
    ]);
    for (minutes, young) in [(14, true), (16, false)] {
        accounts.test_now = Some(SystemTime::now() + Duration::from_secs(minutes * 60));
        accounts.open_picker();
        let text = crate::tui::tests::buffer_text(&crate::tui::tests::draw(120, 30, |frame| {
            accounts.render_picker(frame, frame.area())
        }));
        assert_eq!(text.contains("42%"), young, "{text}");
        assert_eq!(text.contains("proxy 16m"), !young, "{text}");
        accounts.picker = None;
    }
    accounts.close();
}

#[test]
fn a_reading_left_without_a_window_shows_the_failure() {
    send("busy", &[("5h", "utilization", "0.42".into())]);
    let mut accounts = failed(&[("busy", LiveFailure::CheckThrottled(None))]);
    let now = SystemTime::now();
    assert!(row(&render(&mut accounts, now), "busy").contains("42%"));
    let text = render(&mut accounts, now + Duration::from_secs(6 * 3600));
    assert!(
        row(&text, "busy").contains("unknown · check throttled"),
        "{text}"
    );
    accounts.close();
}

fn details(accounts: &mut Accounts, statuses: Vec<(&'static str, String)>) {
    accounts.details.request_with(true, move |_| {
        let statuses: Vec<_> = statuses
            .iter()
            .map(|(name, json)| (*name, json.as_str()))
            .collect();
        Some(crate::claude_accounts::profile_state::Roster::from_status(
            &statuses,
        ))
    });
    let deadline = Instant::now() + crate::test_watchdog::TEST_WATCHDOG;
    while accounts.details.checking() {
        accounts.details.poll();
        assert!(Instant::now() < deadline, "details did not finish");
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn status(email: &str) -> String {
    format!(r#"{{"loggedIn":true,"email":"{email}","orgId":"org","subscriptionType":"team"}}"#)
}

fn assert_no_target(accounts: &Accounts, now: SystemTime, launch: &str) {
    let states = accounts.current_states_at(now);
    let next = quick::target(&accounts.names, &states, launch, None);
    let in_place = quick::in_place_target(&accounts.names, &states, launch, None);
    assert_eq!((next, in_place), (None, None), "{states:?}");
}

#[test]
fn unknown_and_stale_twins_of_a_limited_profile_are_limited_and_no_target() {
    record("team-failed", "1.0", "0.11");
    let mut accounts = checked(
        &[
            ("team-failed", Err(LiveFailure::NotAvailable)),
            ("team-stale", Ok((5, 1000))),
            ("solo", Ok((100, 0))),
        ],
        |name| login(name).to_owned(),
        Arc::default(),
    );
    check_again(&mut accounts, "team-stale");
    accounts.names.push("team-unknown".into());
    accounts
        .identities
        .insert("team-unknown".into(), "test".into());
    let statuses = ["team-failed", "team-stale", "solo", "team-unknown"]
        .map(|name| (name, status(login(name))));
    details(&mut accounts, statuses.to_vec());
    let now = SystemTime::now();
    let text = render(&mut accounts, now);
    for name in ["team-failed", "team-stale", "team-unknown"] {
        let line = row(&text, name);
        assert!(line.contains("100%") && line.contains("limited"), "{text}");
    }
    accounts.selected = "team-unknown".into();
    let chip = accounts.chip().unwrap();
    assert_eq!(chip.window.map(|(_, percent)| percent), Some(100));
    assert!(chip.mark.is_some());
    assert_no_target(&accounts, now, "solo");
    accounts.close();
}

#[test]
fn an_old_full_reading_stays_limited_and_outside_the_total() {
    record("busy", "1.0", "0.11");
    let mut accounts = failed(&[
        ("busy", LiveFailure::CheckThrottled(None)),
        ("other", LiveFailure::SignedOut),
    ]);
    let now = SystemTime::now() + Duration::from_secs(16 * 60);
    accounts.test_now = Some(now);
    let text = render(&mut accounts, now);
    assert!(row(&text, "busy").contains("limited"), "{text}");
    assert!(text.contains("0 of 2 with fresh usage"), "{text}");
    assert_no_target(&accounts, now, "other");
    accounts.pending = Some(("busy".into(), "other".into(), None));
    let detail = accounts.pending_detail(60).unwrap();
    assert!(
        detail.contains("100%") && detail.ends_with("proxy 16m"),
        "{detail}"
    );
    let chip = accounts.chip().unwrap();
    assert_eq!(chip.tone, crate::claude_accounts::profile_state::Tone::Bad);
    assert_eq!(chip.mark.as_deref(), Some("proxy 16m"));
    accounts.close();
}

#[test]
fn a_refreshing_card_drops_its_earlier_value_once_a_newer_reading_exists() {
    let mut accounts = checked(&[("busy", Ok((20, 30)))], str::to_owned, Arc::default());
    record("busy", "0.9", "0.11");
    let live = accounts.live.as_mut().unwrap();
    live.expire_cooldowns();
    live.refresh_profiles(
        &["busy".to_owned()],
        &accounts.identities,
        live_usage::Trigger::User,
    );
    let now = SystemTime::now();
    accounts.poll_proxy_readings(now);
    let card = accounts.claude_card(now);
    assert!(matches!(
        card.content,
        cards::CardContent::State { ref text, .. } if text == "refreshing"
    ));
    accounts.close();
}

#[test]
fn a_twin_without_windows_shows_no_limits_reported() {
    record("team-failed", "0.42", "0.11");
    let mut accounts = checked(
        &[
            ("team-failed", Err(LiveFailure::NotAvailable)),
            ("team-live", Ok((u8::MAX, 0))),
        ],
        |name| login(name).to_owned(),
        Arc::default(),
    );
    check_again(&mut accounts, "team-live");
    accounts.selected = "team-failed".into();
    let card = accounts.claude_card(SystemTime::now());
    assert!(matches!(
        card.content,
        cards::CardContent::State { ref text, .. } if text == "no limits reported"
    ));
    accounts.close();
}

#[test]
fn the_confirmation_shows_everything_at_eighty_columns() {
    record("busy", "1.0", "0.11");
    let email = "first.last@example.com";
    let mut accounts = checked(
        &[("busy", Err(LiveFailure::NotAvailable))],
        |_| "first.last@example.com".to_owned(),
        Arc::default(),
    );
    details(&mut accounts, vec![("busy", status(email))]);
    accounts.pending = Some(("busy".into(), "busy".into(), None));
    let text = crate::tui::tests::buffer_text(&crate::tui::tests::draw(80, 24, |frame| {
        accounts.render_confirmation(frame, frame.area())
    }));
    for part in [
        email,
        "(team)",
        "5h 100% used",
        "week 11% used",
        "proxy <1m",
    ] {
        assert!(text.contains(part), "{part}: {text}");
    }
    accounts.close();
}

#[test]
fn the_card_counts_another_account_by_its_reading_with_the_mark_first() {
    record("busy", "0.42", "0.11");
    record("other", "0.10", "0.77");
    let mut accounts = failed(&[
        ("busy", LiveFailure::CheckThrottled(None)),
        ("other", LiveFailure::NotAvailable),
    ]);
    let extra = accounts.claude_card(SystemTime::now()).extra_line.unwrap();
    assert_eq!(extra, "1 more · proxy <1m · fullest week 77% other");
    accounts.close();
}
