use super::*;
use std::sync::Mutex;

#[test]
fn the_card_button_carries_permission_and_opening_does_not() {
    let mut accounts = failed(&[("busy", LiveFailure::CheckThrottled(None))]);
    let calls = Arc::new(Mutex::new(Vec::new()));
    let log = calls.clone();
    accounts.live = Some(live_usage::LiveUsage::new_with_start(
        |name, _| {
            Ok(LiveAccount {
                email: login(name).to_owned(),
                organization: "org".into(),
            })
        },
        move |_, _, _, started, permission, _| {
            started();
            log.lock().unwrap().push(permission.decide());
            Err(LiveFailure::CheckThrottled(None))
        },
        |_| Err(crate::providers::codex::live_usage::LiveChatGptFailure::NotConfigured.into()),
    ));
    let settle = |accounts: &mut Accounts, count: usize| {
        let deadline = Instant::now() + crate::test_watchdog::TEST_WATCHDOG;
        loop {
            let live = accounts.live.as_mut().unwrap();
            live.tick(SystemTime::now());
            if calls.lock().unwrap().len() == count && live.active_workers() == 0 {
                break;
            }
            assert!(Instant::now() < deadline, "no read");
            std::thread::yield_now();
        }
    };
    let now = SystemTime::now();
    accounts
        .live
        .as_mut()
        .unwrap()
        .open(&accounts.names, &accounts.identities, now);
    settle(&mut accounts, 1);
    let profile = accounts.summary_profile().unwrap();
    accounts.refresh_claude_card_at(&profile, now);
    settle(&mut accounts, 2);
    assert_eq!(*calls.lock().unwrap(), [false, true]);
}

#[test]
fn access_disabled_yields_to_a_newer_reading_but_not_an_older_one() {
    record("off", "0.42", "0.11");
    let mut accounts = failed(&[("off", LiveFailure::AccessDisabled)]);
    let now = SystemTime::now();
    let row_of = |accounts: &Accounts| accounts.live.as_ref().unwrap().fresh("off", now);
    accounts.poll_proxy_readings(now);
    assert!(matches!(
        row_of(&accounts),
        live_usage::Row::Failed(LiveFailure::AccessDisabled)
    ));
    accounts
        .live
        .as_mut()
        .unwrap()
        .age_asks(Duration::from_secs(6));
    accounts.poll_proxy_readings(now);
    assert!(matches!(
        row_of(&accounts),
        live_usage::Row::Failed(LiveFailure::CheckThrottled(None))
    ));
    let text = render(&mut accounts, now);
    let line = row(&text, "off");
    assert!(line.contains("42%") && line.contains("proxy <1m"), "{text}");
}
