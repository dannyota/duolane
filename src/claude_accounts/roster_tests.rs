use super::*;

fn entry(name: &str, json: &str) -> Entry {
    Entry {
        name: name.into(),
        account: parse(json.as_bytes()),
        same_as: None,
    }
}

#[test]
fn claude_accounts_roster_matches_accounts_by_email_and_organization() {
    let mut entries = vec![
        entry(
            "default",
            r#"{"loggedIn":true,"email":"a@example.com","orgId":"one"}"#,
        ),
        entry(
            "other-org",
            r#"{"loggedIn":true,"email":"a@example.com","orgId":"two"}"#,
        ),
        entry(
            "copy",
            r#"{"loggedIn":true,"email":"A@Example.com","orgId":"one"}"#,
        ),
        entry(
            "signed-out",
            r#"{"loggedIn":false,"email":"a@example.com"}"#,
        ),
        entry("malformed", r#"{"loggedIn":"yes"}"#),
    ];
    mark_duplicates(&mut entries);
    let same: Vec<_> = entries
        .iter()
        .map(|entry| entry.same_as.as_deref())
        .collect();
    assert_eq!(same, [None, None, Some("default"), None, None]);
    assert!(entries[4].account.is_none());
    assert_eq!(
        describe(&entries, "default"),
        (Some("a@example.com".into()), Some("copy".into()))
    );
}

#[test]
fn claude_accounts_roster_distinguishes_long_emails() {
    let prefix = "a".repeat(64);
    let first = format!(r#"{{"loggedIn":true,"email":"{prefix}1"}}"#);
    let second = format!(r#"{{"loggedIn":true,"email":"{prefix}2"}}"#);
    let mut entries = vec![entry("one", &first), entry("two", &second)];
    mark_duplicates(&mut entries);
    assert!(entries[1].same_as.is_none());
}

#[test]
fn claude_accounts_roster_marks_limited_until_reset() {
    let now = 1_000_000;
    let limits = |five: f64, reset: u64| Limits {
        five_hour: Some(Window {
            used: five,
            resets_at: Some(reset),
        }),
        seven_day: Some(Window {
            used: 0.3,
            resets_at: None,
        }),
        observed_at: now,
    };
    let full = limits(1.0, now + 4800);
    assert_eq!(status(Some(&full), now), Status::Limited(Some(now + 4800)));
    assert_eq!(status_cell(status(Some(&full), now), now), "limited 1h20m");
    assert_eq!(status(Some(&limits(1.0, now - 1)), now), Status::Available);
    assert_eq!(
        status(Some(&limits(0.99, now + 60)), now),
        Status::Available
    );
    let decimal = limits(0.29, now + 60);
    assert_eq!(
        window_cell(decimal.five_hour.as_ref(), decimal.observed_at, 18_000, now),
        "29% 1m"
    );
    let near = limits(0.996, now + 60);
    assert_eq!(status(Some(&near), now), Status::Available);
    assert_eq!(
        window_cell(near.five_hour.as_ref(), near.observed_at, 18_000, now),
        "99% 1m"
    );
    let mut expired = limits(1.0, now + 60);
    expired.five_hour.as_mut().unwrap().resets_at = None;
    expired.observed_at = now - 18_000;
    assert_eq!(status(Some(&expired), now), Status::Available);
    assert_eq!(
        window_cell(expired.five_hour.as_ref(), expired.observed_at, 18_000, now),
        "0%"
    );
    assert_eq!(status(None, now), Status::Unknown);
}

#[test]
fn claude_accounts_roster_shows_usage_per_account_and_total() {
    let now: jiff::Timestamp = "2026-01-10T00:00:00Z".parse().unwrap();
    let at = u64::try_from(now.as_second()).unwrap();
    let mut entries = vec![
        entry("default", r#"{"loggedIn":true,"email":"a@example.com"}"#),
        entry("backup", r#"{"loggedIn":true,"email":"b@example.com"}"#),
        entry("copy", r#"{"loggedIn":true,"email":"a@example.com"}"#),
        entry("idle", r#"{"loggedIn":true,"email":"c@example.com"}"#),
    ];
    mark_duplicates(&mut entries);
    let window = |used, reset| {
        Some(Window {
            used,
            resets_at: Some(reset),
        })
    };
    let limits = BTreeMap::from([
        (
            "copy".to_string(),
            Limits {
                five_hour: window(0.615, at + 7800),
                seven_day: window(0.2, at + 277_200),
                observed_at: at - 300,
            },
        ),
        (
            "default".to_string(),
            Limits {
                five_hour: window(0.1, at + 60),
                seven_day: None,
                observed_at: at - 4000,
            },
        ),
        (
            "backup".to_string(),
            Limits {
                five_hour: window(0.97, at - 5),
                seven_day: window(0.4, at + 90),
                observed_at: at - 20,
            },
        ),
    ]);
    let table = table(&entries, "default", &limits, now, false);
    let words = |index: usize| -> Vec<&str> { table.rows[index].split_whitespace().collect() };
    assert!(table.header.contains("5H") && table.header.contains("SEEN"));
    assert_eq!(
        words(0)[2..],
        [
            "a@example.com",
            "available",
            "61%",
            "2h10m",
            "20%",
            "3d5h",
            "5m",
            "ago"
        ]
    );
    assert_eq!(
        words(1)[1..],
        ["b@example.com", "available", "0%", "40%", "1m", "now"]
    );
    assert_eq!(words(2)[2..7], ["available", "61%", "2h10m", "20%", "3d5h"]);
    assert_eq!(words(3)[1..], ["c@example.com", "unknown", "-", "-"]);
    assert_eq!(
        total(&entries, &limits, now),
        "all accounts: 5H 30% used, 7D 30% used (2 of 3 seen by the proxy)"
    );
    assert_eq!(
        total(&entries, &BTreeMap::new(), now),
        "all accounts: 5H - used, 7D - used (0 of 3 seen by the proxy)"
    );
}

#[test]
fn claude_accounts_roster_reports_login_time_left() {
    let now: jiff::Timestamp = "2026-01-10T00:00:00Z".parse().unwrap();
    let left = |text: &str| remaining(text.parse().unwrap(), now);
    assert_eq!(left("2026-01-13T12:00:00Z"), "3d left");
    assert_eq!(left("2026-01-10T05:30:00Z"), "5h left");
    assert_eq!(left("2026-01-10T00:10:00Z"), "<1h left");
    assert_eq!(left("2026-01-09T00:00:00Z"), "expired");
}

#[test]
fn claude_accounts_roster_uses_plan_tier_only_when_it_refines_subscription_type() {
    assert_eq!(
        parse(br#"{"loggedIn":true,"subscriptionType":"max","planTier":"max_20x"}"#)
            .and_then(|account| account.plan)
            .as_deref(),
        Some("max_20x")
    );
    assert_eq!(
        parse(br#"{"loggedIn":true,"subscriptionType":"team","planTier":"other"}"#)
            .and_then(|account| account.plan)
            .as_deref(),
        Some("team")
    );
    for json in [
        br#"{"loggedIn":true,"subscriptionType":"max","planTier":"maxx"}"#.as_slice(),
        br#"{"loggedIn":true,"subscriptionType":"max","planTier":""}"#.as_slice(),
        br#"{"loggedIn":true,"subscriptionType":"max","planTier":20}"#.as_slice(),
        br#"{"loggedIn":true,"subscriptionType":"max","planTier":{"tier":"max_20x"}}"#.as_slice(),
        br#"{"loggedIn":true,"subscriptionType":"max","planTier":null}"#.as_slice(),
    ] {
        assert_eq!(
            parse(json).and_then(|account| account.plan).as_deref(),
            Some("max")
        );
    }
    for json in [
        br#"{"loggedIn":true,"planTier":"max_20x"}"#.as_slice(),
        br#"{"loggedIn":true,"subscriptionType":"","planTier":"max_20x"}"#.as_slice(),
    ] {
        assert_eq!(parse(json).and_then(|account| account.plan), None);
    }
}
