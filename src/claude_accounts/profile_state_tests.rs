use super::super::limits::Window;
use super::super::live_usage::LiveAccount;
use super::*;

impl Roster {
    pub(crate) fn unreadable(identities: &BTreeMap<String, String>) -> Self {
        let profiles: Vec<(&str, &str)> = identities.keys().map(|name| (&**name, "{}")).collect();
        Self {
            identities: identities.clone(),
            ..Self::from_status(&profiles)
        }
    }
}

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

fn empty_limits(observed_at: u64) -> Limits {
    Limits {
        five_hour: None,
        seven_day: None,
        observed_at,
    }
}

fn names(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| (*name).to_owned()).collect()
}

fn account(email: &str) -> LiveAccount {
    LiveAccount {
        email: email.into(),
        organization: "org".into(),
    }
}

#[test]
fn recreated_profile_does_not_reuse_cached_account() {
    let mut roster =
        Roster::from_status(&[("backup", r#"{"loggedIn":true,"email":"old@example.com"}"#)]);
    roster.identities.insert("backup".into(), "old".into());
    let names = vec!["backup".into()];
    let current = BTreeMap::from([("backup".into(), "new".into())]);
    let state = roster
        .aligned_identities(&names, &current)
        .states(&BTreeMap::new(), 0);
    assert!(state[0].account.is_none());
    let current = BTreeMap::from([("backup".into(), "old".into())]);
    let state = roster
        .aligned_identities(&names, &current)
        .states(&BTreeMap::new(), 0);
    assert!(state[0].account.is_some());
}

#[test]
fn profile_state_reports_status_age_and_staleness() {
    let roster = Roster::unknown(&names(&["default", "full", "idle", "new"]));
    let now = 1_000_000;
    let usage = BTreeMap::from([
        ("default".to_owned(), limits(0.2, 0.3, now - 30)),
        ("full".to_owned(), limits(1.0, 0.3, now - 120)),
        ("idle".to_owned(), limits(0.1, 0.1, now - 900)),
    ]);
    let states = roster.states(&usage, now);
    assert_eq!(states[0].status, "available");
    assert_eq!(states[0].status_tone, Tone::Good);
    assert_eq!(states[0].seen.as_deref(), Some("now"));
    assert!(!states[0].stale);
    assert!(states[1].status.starts_with("limited "));
    assert_eq!(states[1].status_tone, Tone::Bad);
    assert_eq!(states[2].seen.as_deref(), Some("15m ago"));
    assert!(states[2].stale);
    assert_eq!(states[3].status, "unknown");
    assert_eq!(states[3].status_tone, Tone::Dim);
    assert_eq!(states[3].seen, None);
    assert!(!states[3].stale);
    assert!(roster.total(&usage, now).starts_with("all accounts: 5H "));
}

#[test]
fn a_fresh_window_at_eighty_percent_reads_near_limit() {
    let roster = Roster::unknown(&names(&["below", "at", "full", "stale"]));
    let now = 1_000_000;
    let usage = BTreeMap::from([
        ("below".to_owned(), limits(0.79, 0.1, now)),
        ("at".to_owned(), limits(0.1, 0.8, now)),
        ("full".to_owned(), limits(1.0, 0.1, now)),
        ("stale".to_owned(), limits(0.9, 0.1, now - STALE_SECONDS)),
    ]);
    let states = roster.states(&usage, now);
    let views: Vec<(&str, Tone)> = states
        .iter()
        .map(|state| (state.status.as_str(), state.status_tone))
        .collect();
    assert_eq!(views[0], ("available", Tone::Good));
    assert_eq!(views[1], ("near limit", Tone::Warn));
    assert!(views[2].0.starts_with("limited") && views[2].1 == Tone::Bad);
    assert_eq!(views[3], ("available", Tone::Good));
    assert_eq!(marks(&roster, states, "full"), [true, false, false, false]);
}

fn marks(roster: &Roster, mut states: Vec<ProfileState>, used: &str) -> Vec<bool> {
    mark_suggestion(&roster.names(), &mut states, used);
    states.iter().map(|state| state.suggested).collect()
}

#[test]
fn suggestion_picks_the_available_profile_with_the_emptiest_fuller_window() {
    let roster = Roster::unknown(&names(&["default", "full", "roomy", "tie", "new"]));
    let now = 1_000_000;
    let usage = BTreeMap::from([
        ("default".to_owned(), limits(0.1, 0.6, now)),
        ("full".to_owned(), limits(1.0, 0.0, now)),
        ("roomy".to_owned(), limits(0.3, 0.2, now)),
        ("tie".to_owned(), limits(0.2, 0.3, now)),
    ]);
    let marks = marks(&roster, roster.states(&usage, now), "default");
    assert_eq!(marks, [false, false, true, false, false]);
}

#[test]
fn account_details_show_email_plan_login_and_shared_accounts() {
    let now = 1_700_000_000;
    let at = |seconds: i64| {
        jiff::Timestamp::from_second(now as i64 + seconds)
            .unwrap()
            .to_string()
    };
    let signed = |email: &str, left: i64| {
        format!(
            r#"{{"loggedIn":true,"email":"{email}","orgId":"org","subscriptionType":"team","loginExpiresAt":"{}"}}"#,
            at(left)
        )
    };
    let checked = Roster::from_status(&[
        ("default", &signed("First@Example.com", 30 * 86_400)),
        ("twin", &signed("first@example.com", 2 * 86_400)),
        ("old", &signed("old@example.com\\u001b[31m", -5)),
        ("out", r#"{"loggedIn":false}"#),
        ("gone", &signed("gone@example.com", 86_400)),
    ]);
    let roster = checked.aligned(&names(&["default", "twin", "old", "out", "new"]));
    let usage = BTreeMap::from([
        ("twin".to_owned(), limits(0.5, 0.5, now)),
        ("old".to_owned(), limits(0.0, 0.0, now)),
        ("out".to_owned(), limits(0.0, 0.0, now)),
    ]);
    let states = roster.states(&usage, now);
    assert_eq!(
        states[0].account.as_deref(),
        Some("First@Example.com (team)")
    );
    assert_eq!(states[0].email.as_deref(), Some("First@Example.com"));
    assert_eq!(states[0].plan.as_deref(), Some("team"));
    assert_eq!(
        states[0].five_hour,
        Some(WindowView {
            percent: 50,
            reset: Some("2h46m".into()),
            reset_in: Some(10_000),
        })
    );
    assert_eq!(states[4].five_hour, None);
    assert_eq!(states[0].login, Some(("30d left".into(), Tone::Dim)));
    assert_eq!(states[0].limits, usage.get("twin").copied());
    assert_eq!(states[1].same_as.as_deref(), Some("default"));
    assert_eq!(states[1].login, Some(("2d left".into(), Tone::Warn)));
    assert_eq!(
        states[2].account.as_deref(),
        Some("old@example.com[31m (team)")
    );
    assert_eq!(states[2].login, Some(("expired".into(), Tone::Bad)));
    assert_eq!(states[3].account, None);
    assert_eq!(states[3].login, Some(("not signed in".into(), Tone::Bad)));
    assert_eq!(
        states[4],
        ProfileState {
            status: "unknown".into(),
            ..Default::default()
        }
    );
    let marks = marks(&roster, states, "default");
    assert_eq!(marks, [true, false, false, false, false]);
}

#[test]
fn cancelled_check_returns_nothing_and_starts_no_status_process() {
    let cancelled = std::sync::atomic::AtomicBool::new(true);
    assert!(crate::claude_accounts::monitor_details(&cancelled).is_none());
}

#[test]
fn suggestion_is_absent_without_a_choice_or_an_available_profile() {
    let now = 1_000_000;
    let alone = Roster::unknown(&names(&["default"]));
    let usage = BTreeMap::from([("default".to_owned(), limits(0.1, 0.1, now))]);
    assert_eq!(marks(&alone, alone.states(&usage, now), "default"), [false]);
    let exhausted = Roster::unknown(&names(&["default", "backup"]));
    let usage = BTreeMap::from([("default".to_owned(), limits(1.0, 0.1, now))]);
    let states = exhausted.states(&usage, now);
    assert_eq!(marks(&exhausted, states, "default"), [false, false]);
}

#[test]
fn suggestion_ranks_available_then_no_limits_then_near_limit_and_skips_same_account() {
    let now = 1_000_000;
    let roster = Roster::from_status(&[
        ("near", r#"{"loggedIn":true,"email":"near","orgId":"org"}"#),
        (
            "nolim",
            r#"{"loggedIn":true,"email":"nolim","orgId":"org"}"#,
        ),
        (
            "avail",
            r#"{"loggedIn":true,"email":"avail","orgId":"org"}"#,
        ),
    ]);
    let all = BTreeMap::from([
        ("near".into(), (account("near"), limits(0.85, 0.2, now))),
        ("nolim".into(), (account("nolim"), empty_limits(now))),
        ("avail".into(), (account("avail"), limits(0.4, 0.2, now))),
    ]);
    assert_eq!(
        marks(&roster, roster.verified_states(&all, now), "near"),
        [false, false, true]
    );

    let without_avail = BTreeMap::from([
        ("near".into(), (account("near"), limits(0.85, 0.2, now))),
        ("nolim".into(), (account("nolim"), empty_limits(now))),
    ]);
    assert_eq!(
        marks(&roster, roster.verified_states(&without_avail, now), "near"),
        [false, true, false]
    );

    let near_only_roster = Roster::from_status(&[
        ("full", r#"{"loggedIn":true,"email":"full","orgId":"org"}"#),
        ("near_hi", r#"{"loggedIn":true,"email":"hi","orgId":"org"}"#),
        ("near", r#"{"loggedIn":true,"email":"near","orgId":"org"}"#),
    ]);
    let near_only = BTreeMap::from([
        ("full".into(), (account("full"), limits(1.0, 0.1, now))),
        ("near_hi".into(), (account("hi"), limits(0.92, 0.2, now))),
        ("near".into(), (account("near"), limits(0.85, 0.2, now))),
    ]);
    assert_eq!(
        marks(
            &near_only_roster,
            near_only_roster.verified_states(&near_only, now),
            "full"
        ),
        [false, false, true]
    );

    let duplicate_roster = Roster::from_status(&[
        ("first", r#"{"loggedIn":true,"email":"same","orgId":"org"}"#),
        ("copy", r#"{"loggedIn":true,"email":"same","orgId":"org"}"#),
        ("near", r#"{"loggedIn":true,"email":"near","orgId":"org"}"#),
    ]);
    let duplicate = BTreeMap::from([
        ("copy".into(), (account("same"), empty_limits(now))),
        ("near".into(), (account("near"), limits(0.85, 0.2, now))),
    ]);
    let states = duplicate_roster.verified_states(&duplicate, now);
    assert_eq!(states[1].status, "no limits reported");
    assert_eq!(states[1].status_tone, Tone::Dim);
    assert_eq!(
        marks(&duplicate_roster, states, "first"),
        [false, false, true]
    );

    let stale = BTreeMap::from([
        (
            "nolim".into(),
            (account("nolim"), empty_limits(now - STALE_SECONDS)),
        ),
        ("near".into(), (account("near"), limits(0.85, 0.2, now))),
    ]);
    let stale_states = roster.verified_states(&stale, now);
    assert_eq!(stale_states[1].status, "unknown");
    assert_eq!(marks(&roster, stale_states, "near"), [true, false, false]);

    let raw_without_avail = BTreeMap::from([
        ("near".into(), limits(0.85, 0.2, now)),
        ("nolim".into(), empty_limits(now)),
    ]);
    let raw_states = roster.states(&raw_without_avail, now);
    assert_eq!(raw_states[1].status, "unknown");
    assert_eq!(raw_states[1].status_tone, Tone::Dim);
    assert_eq!(marks(&roster, raw_states, "near"), [true, false, false]);
}

#[test]
fn verified_totals_omits_no_limits_from_percents_and_fresh_count_only() {
    let now = 1_000_000;
    let roster = Roster::from_status(&[
        ("avail", r#"{"loggedIn":true,"email":"a","orgId":"org"}"#),
        ("nolim", r#"{"loggedIn":true,"email":"b","orgId":"org"}"#),
    ]);
    let values = BTreeMap::from([
        ("avail".into(), (account("a"), limits(0.4, 0.2, now))),
        ("nolim".into(), (account("b"), empty_limits(now))),
    ]);
    assert_eq!(
        roster.verified_totals(&values, now),
        Totals {
            five_hour: Some(40),
            seven_day: Some(20),
            seen: 1,
            count: 2,
        }
    );
    assert_eq!(
        roster.verified_total(&values, now),
        "all accounts: 5H 40% used, 7D 20% used (1 of 2 with fresh usage)"
    );

    let only_no_limits = BTreeMap::from([
        ("avail".into(), (account("a"), empty_limits(now))),
        ("nolim".into(), (account("b"), empty_limits(now))),
    ]);
    assert_eq!(
        roster.verified_totals(&only_no_limits, now),
        Totals {
            five_hour: None,
            seven_day: None,
            seen: 0,
            count: 2,
        }
    );
}

#[test]
fn state_for_limits_shares_status_and_staleness_with_roster_states() {
    let now = 1_000_000;
    let roster = Roster::from_status(&[
        (
            "default",
            r#"{"loggedIn":true,"email":"a@example.com","orgId":"org"}"#,
        ),
        (
            "twin",
            r#"{"loggedIn":true,"email":"a@example.com","orgId":"org"}"#,
        ),
        ("no_email", r#"{"loggedIn":true}"#),
        (
            "signed_out",
            r#"{"loggedIn":false,"email":"o@example.com"}"#,
        ),
        ("unchecked", "not-json"),
    ]);
    assert!(roster.same_account("default", "twin"));
    assert!(!roster.same_account("default", "unchecked"));
    assert!(roster.has_identity("default"));
    assert!(!roster.has_identity("no_email"));
    assert!(!roster.has_identity("signed_out"));
    assert!(!roster.has_identity("unchecked"));

    let near = limits(0.85, 0.2, now);
    let full = limits(1.0, 0.2, now);
    let stale_full = limits(1.0, 0.2, now - STALE_SECONDS);
    let near_state = state_for_limits(Some(&near), now);
    assert_eq!(near_state.status, "near limit");
    assert!(!near_state.stale);
    assert!(!near_state.is_limited());
    let full_state = state_for_limits(Some(&full), now);
    assert!(full_state.is_limited());
    assert!(!full_state.stale);
    let stale_state = state_for_limits(Some(&stale_full), now);
    assert!(stale_state.is_limited());
    assert!(stale_state.stale);
    let unknown_state = state_for_limits(None, now);
    assert_eq!(unknown_state.status, "unknown");
    assert!(!unknown_state.is_limited());
}
