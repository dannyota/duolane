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
        usage.five_hour.unwrap().resets_at.to_string(),
        "2027-01-01T01:00:00Z"
    );
    assert_eq!(
        usage.seven_day.unwrap().resets_at.to_string(),
        "2027-01-01T13:59:00Z"
    );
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
        usage.seven_day.unwrap().resets_at.to_string(),
        "2026-02-01T01:00:00Z"
    );
}
