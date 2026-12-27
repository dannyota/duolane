use super::*;

fn throttled(usage: &LiveUsage, name: &str, now: SystemTime) -> bool {
    matches!(
        usage.fresh(name, now),
        Row::Failed(LiveFailure::CheckThrottled(_))
    )
}

fn lapse_clocks(usage: &mut LiveUsage) {
    usage.age_asks(Duration::from_secs(31));
    let now = std::time::Instant::now();
    for attempt in &mut usage.attempts {
        attempt.due = now;
    }
    for profile in usage.profiles.values_mut() {
        if let Some(failed) = &mut profile.failed {
            failed.due = now;
        }
    }
}

fn waiting(retry_after: u64, reads: Arc<AtomicUsize>, checks: Arc<AtomicUsize>) -> LiveUsage {
    LiveUsage::new(
        move |_, _| {
            checks.fetch_add(1, Ordering::SeqCst);
            Ok(account())
        },
        move |_, _, _| {
            let wait = Duration::from_secs(retry_after);
            Err(match reads.fetch_add(1, Ordering::SeqCst) {
                1 => LiveFailure::NotAvailable,
                _ => LiveFailure::CheckThrottled(Some(wait)),
            })
        },
        |_| Err(LiveChatGptFailure::NotConfigured.into()),
    )
}

#[test]
fn a_throttled_wait_holds_automatic_checks_but_not_a_request() {
    let now = SystemTime::now();
    let (reads, checks) = (Arc::<AtomicUsize>::default(), Arc::<AtomicUsize>::default());
    let mut state = waiting(100, reads.clone(), checks.clone());
    let one = vec!["one".to_owned()];
    let both = vec!["one".to_owned(), "two".to_owned()];
    let identities = test_identities(&both);
    state.open(&one, &identities, now);
    pump(&mut state, now, |s| throttled(s, "one", now));

    lapse_clocks(&mut state);
    state.refresh(&both, &identities, now);
    state.set_overview_profile(Some("two"), &identities, now);
    pump(&mut state, now, |s| {
        s.active_workers() == 0 && throttled(s, "one", now) && throttled(s, "two", now)
    });
    assert_eq!(reads.load(Ordering::SeqCst), 1);

    let failed = |s: &LiveUsage| {
        s.active_workers() == 0
            && matches!(s.fresh("one", now), Row::Failed(LiveFailure::NotAvailable))
    };
    state.refresh_as(Trigger::User, &one, &identities, now);
    pump(&mut state, now, failed);
    assert_eq!(reads.load(Ordering::SeqCst), 2);

    lapse_clocks(&mut state);
    let before = checks.load(Ordering::SeqCst);
    state.refresh(&one, &identities, now);
    assert!(matches!(
        state.fresh("one", now),
        Row::Failed(LiveFailure::NotAvailable)
    ));
    assert_eq!(checks.load(Ordering::SeqCst), before);

    lapse_clocks(&mut state);
    for attempt in &mut state.attempts {
        attempt.held_until = None;
    }
    state.refresh(&one, &identities, now);
    pump(&mut state, now, |s| {
        s.active_workers() == 0 && throttled(s, "one", now)
    });
    assert_eq!(reads.load(Ordering::SeqCst), 3);
    state.shutdown();
}

#[test]
fn a_pause_does_not_extend_the_retry_after_wait() {
    let now = SystemTime::now();
    let mut state = waiting(310, Arc::default(), Arc::default());
    let one = vec!["one".to_owned()];
    let identities = test_identities(&one);
    state.open(&one, &identities, now);
    pump(&mut state, now, |s| {
        s.active_workers() == 0 && throttled(s, "one", now)
    });
    state.pause();
    state.shift_paused_at(Duration::from_secs(20));
    state.resume(None, &one, &identities, now);
    let later = |seconds| std::time::Instant::now() + Duration::from_secs(seconds);
    assert!(!state.is_profile_due("one", later(315)));
    assert!(state.is_profile_due("one", later(325)));
    state.shutdown();
}

#[test]
fn the_wait_also_holds_a_profile_whose_state_was_cleared() {
    let now = SystemTime::now();
    let checks = Arc::<AtomicUsize>::default();
    let mut state = waiting(100, Arc::default(), checks.clone());
    let one = vec!["one".to_owned()];
    let identities = test_identities(&one);
    state.open(&one, &identities, now);
    pump(&mut state, now, |s| {
        s.active_workers() == 0 && throttled(s, "one", now)
    });
    state.profiles.get_mut("one").unwrap().clear();
    lapse_clocks(&mut state);
    assert!(!state.is_profile_due("one", std::time::Instant::now()));
    let before = checks.load(Ordering::SeqCst);
    state.refresh(&one, &identities, now);
    assert!(throttled(&state, "one", now));
    assert_eq!(checks.load(Ordering::SeqCst), before);
    state.shutdown();
}
