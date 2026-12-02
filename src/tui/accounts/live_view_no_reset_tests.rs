use super::*;

#[test]
fn full_window_without_reset_remains_available_for_suggestion() {
    let now = SystemTime::now();
    let (mut accounts, gate) = fixture(now, 100, false);
    let text = render(&mut accounts, now);
    let line = text
        .lines()
        .find(|line| line.contains("fresh") && line.contains("100%"))
        .unwrap();
    assert!(line.contains("near limit"));
    assert!(!line.contains("limited"));
    accounts.quick_switch();
    assert_eq!(
        accounts.pending.as_ref().map(|p| p.0.as_str()),
        Some("fresh")
    );
    accounts.close();
    gate.store(true, Ordering::SeqCst);
}

#[test]
fn fresh_window_without_reset_renders_percent() {
    let now = SystemTime::now();
    let (mut accounts, gate) = fixture(now, 20, false);
    let limits = accounts.usage_limits(now);
    assert_eq!(
        limits["fresh"].1.five_hour.as_ref().unwrap().resets_at,
        None
    );
    let text = render(&mut accounts, now);
    let line = text
        .lines()
        .find(|line| line.contains("fresh") && line.contains("20%"))
        .unwrap();
    assert!(!line.contains("reset"));
    assert!(matches!(
        accounts
            .live
            .as_ref()
            .unwrap()
            .fresh("fresh", now + Duration::from_secs(901)),
        live_usage::Row::Stale { .. }
    ));
    accounts.close();
    gate.store(true, Ordering::SeqCst);
}
