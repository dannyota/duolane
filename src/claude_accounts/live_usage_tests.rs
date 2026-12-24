use super::*;

fn report(result: &str) -> Vec<u8> {
    serde_json::json!({"is_error": false, "num_turns": 0, "result": result})
        .to_string()
        .into_bytes()
}

#[test]
fn claude_accounts_live_usage_parses_utc_windows() {
    let observed = "2026-12-31T23:30:00Z".parse().unwrap();
    let usage = parse_usage(&report("Current session: 42% used · resets 1am (UTC)\nCurrent week (all models): 95% used · resets Jan 1 at 1:59pm (UTC)"), observed).unwrap();
    assert_eq!(usage.five_hour.unwrap().used_percent, 42);
    assert_eq!(usage.seven_day.unwrap().used_percent, 95);
    assert_eq!(
        usage.five_hour.unwrap().resets_at.unwrap().to_string(),
        "2027-01-01T01:00:00Z"
    );
    assert_eq!(
        usage.seven_day.unwrap().resets_at.unwrap().to_string(),
        "2027-01-01T13:59:00Z"
    );
}

#[test]
fn claude_accounts_live_usage_parses_a_session_reset_with_a_date() {
    let observed = "2026-12-02T08:20:00Z".parse().unwrap();
    let usage = parse_usage(
        &report("Current session: 71% used · resets Dec 2 at 10:19am (UTC)\nCurrent week (all models): 12% used · resets Dec 9 at 2:59am (UTC)"),
        observed,
    )
    .unwrap();
    let five = usage.five_hour.unwrap();
    assert_eq!(five.used_percent, 71);
    assert_eq!(five.resets_at.unwrap().to_string(), "2026-12-02T10:19:00Z");
    assert!(
        parse_usage(
            &report("Current session: 71% used · resets Dec 3 at 10:19am (UTC)"),
            observed
        )
        .is_err()
    );
    assert!(
        parse_usage(
            &report("Current week (all models): 12% used · resets 2:59am (UTC)"),
            observed
        )
        .is_err()
    );
}

#[test]
fn claude_accounts_live_usage_parses_session_without_reset() {
    let observed = "2026-12-01T12:00:00Z".parse().unwrap();
    let usage = parse_usage(&report("Current session: 0% used"), observed).unwrap();
    assert_eq!(usage.five_hour.unwrap().used_percent, 0);
    assert!(usage.five_hour.unwrap().resets_at.is_none());
    assert!(usage.seven_day.is_none());
}

#[test]
fn claude_accounts_live_usage_parses_exhausted_week_without_reset() {
    let observed = "2026-12-01T12:00:00Z".parse().unwrap();
    let usage = parse_usage(&report("Current week (all models): 100% used"), observed).unwrap();
    assert_eq!(
        usage.seven_day.unwrap(),
        LiveWindow {
            used_percent: 100,
            resets_at: None
        }
    );
    assert!(parse_usage(&report("Current week (all models): 99% used"), observed).is_err());
}

#[test]
fn claude_accounts_live_usage_parses_observed_idle_session_and_week() {
    let observed = "2026-12-01T12:00:00Z".parse().unwrap();
    let usage = parse_usage(&report("Current session: 0% used\nCurrent week (all models): 94% used · resets Dec 1 at 1:59pm (UTC)"), observed).unwrap();
    assert_eq!(usage.five_hour.unwrap().used_percent, 0);
    assert!(usage.five_hour.unwrap().resets_at.is_none());
    assert_eq!(usage.seven_day.unwrap().used_percent, 94);
}

#[test]
fn claude_accounts_live_usage_prefers_session_with_reset() {
    let observed = "2026-12-01T12:00:00Z".parse().unwrap();
    for text in [
        "Current session: 0% used\nCurrent session: 42% used · resets 1pm (UTC)",
        "Current session: 42% used · resets 1pm (UTC)\nCurrent session: 0% used",
    ] {
        let window = parse_usage(&report(text), observed)
            .unwrap()
            .five_hour
            .unwrap();
        assert_eq!(window.used_percent, 42);
        assert_eq!(
            window.resets_at.unwrap().to_string(),
            "2026-12-01T13:00:00Z"
        );
    }
}

#[test]
fn claude_accounts_live_usage_rejects_bad_reports() {
    let observed = "2026-01-31T23:30:00Z".parse().unwrap();
    for bytes in [
        b"{}".to_vec(),
        serde_json::json!({"is_error": true, "num_turns": 0, "result": "Current session: 1% used · resets 1am (UTC)"}).to_string().into_bytes(),
        serde_json::json!({"is_error": false, "num_turns": 1, "result": "Current session: 1% used · resets 1am (UTC)"}).to_string().into_bytes(),
        br#"{"is_error":false,"num_turns":0,"result":1}"#.to_vec(),
        report("Current session: 101% used · resets 1am (UTC)"),
        report("Current session: 101% used"),
        report("Current session: 0% used · resets"),
        report("Current week (all models): 0% used"),
        report("prefix Current session: 1% used · resets 1am (UTC)"),
        report("Current session: 1% used · resets 1:1am (UTC)"),
        report("Current session: 1% used · resets 13am (UTC)"),
        report("Current session: 1% used · resets 1:60am (UTC)"),
        report("Current session: 1% used · resets 1am (PST)"),
        report("Current session: 1% used · resets 10am (UTC)"),
        report("Current week (all models): 1% used · resets Mar 1 at 1am (UTC)"),
    ] {
        assert!(parse_usage(&bytes, observed).is_err());
    }
    let usage = parse_usage(
        &report("Current week (all models): 20% used · resets Feb 1 at 1am (UTC)"),
        observed,
    )
    .unwrap();
    assert!(usage.five_hour.is_none());
    assert_eq!(usage.seven_day.unwrap().used_percent, 20);
    assert_eq!(
        usage.seven_day.unwrap().resets_at.unwrap().to_string(),
        "2026-02-01T01:00:00Z"
    );
}

#[test]
fn claude_accounts_live_usage_accepts_no_limits_banner_and_rejects_invalid_empty_reports() {
    let observed = "2026-12-08T12:00:00Z".parse().unwrap();
    for text in [
        "You are currently using your subscription to power your Claude Code usage\nExtra usage not enabled",
        "   \n\t\nYou are currently using your subscription to power your Claude Code usage\nExtra usage not enabled",
    ] {
        let usage = parse_usage(&report(text), observed).unwrap();
        assert_eq!(usage.observed, observed);
        assert!(usage.no_limits());
        assert!(usage.five_hour.is_none());
        assert!(usage.seven_day.is_none());
    }
    for text in [
        "",
        "   \n\t\n",
        " You are currently using your subscription to power your Claude Code usage",
        "You are currently using your subscription to power your Claude Code usage ",
        "Another first line\nExtra usage not enabled",
        "You are currently using your subscription to power your Claude Code usage\nCurrent week (all models): soon",
    ] {
        assert_eq!(
            parse_usage(&report(text), observed),
            Err(LiveFailure::NotAvailable)
        );
    }
}
