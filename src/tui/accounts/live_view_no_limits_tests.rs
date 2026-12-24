use super::*;

#[test]
fn no_limits_renders_in_table_and_switcher_until_stale() {
    let now = SystemTime::now();
    let observed_time = now - Duration::from_secs(120);
    let observed = jiff::Timestamp::from_second(
        observed_time
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64,
    )
    .unwrap();
    let mut accounts = Accounts::new(true);
    accounts.test_roster = quick::TestRoster::InMemory;
    accounts.identity_checked = Some(Instant::now() + Duration::from_secs(3600));
    accounts.names = vec!["saved".into(), "team".into()];
    accounts.selected = "saved".into();
    accounts.identities = accounts
        .names
        .iter()
        .map(|name| (name.clone(), "test".into()))
        .collect();
    accounts.live = Some(live_usage::LiveUsage::new(
        |name, _| {
            Ok(LiveAccount {
                email: name.into(),
                organization: "org".into(),
            })
        },
        move |name, _, _| {
            if name == "team" {
                Ok(LiveClaudeUsage {
                    observed,
                    five_hour: None,
                    seven_day: None,
                })
            } else {
                Ok(LiveClaudeUsage {
                    observed,
                    five_hour: Some(LiveWindow {
                        used_percent: 85,
                        resets_at: Some(observed + jiff::SignedDuration::from_hours(2)),
                    }),
                    seven_day: None,
                })
            }
        },
        |_| Err(crate::providers::codex::live_usage::LiveChatGptFailure::NotConfigured.into()),
    ));
    accounts
        .live
        .as_mut()
        .unwrap()
        .open(&accounts.names, &accounts.identities, observed_time);
    assert!(
        wait_until(|| {
            accounts.live.as_mut().unwrap().tick(observed_time);
            matches!(
                accounts.live.as_ref().unwrap().fresh("saved", now),
                live_usage::Row::Fresh(..)
            ) && matches!(
                accounts.live.as_ref().unwrap().fresh("team", now),
                live_usage::Row::Fresh(..)
            )
        }),
        "scheduler did not finish"
    );
    set_details(
        &mut accounts,
        vec![
            (
                "saved",
                r#"{"loggedIn":true,"email":"saved","orgId":"org"}"#,
            ),
            (
                "team",
                r#"{"loggedIn":true,"email":"team","orgId":"org","subscriptionType":"team","loginExpiresAt":"2099-01-01T00:00:00Z"}"#,
            ),
        ],
    );

    let snapshot = crate::monitor::mock_state().into();
    let fresh_buf = crate::tui::tests::draw(160, 16, |frame| {
        accounts.render_at(frame, frame.area(), &snapshot, now, jiff::tz::TimeZone::UTC)
    });
    let fresh_text = crate::tui::tests::buffer_text(&fresh_buf);
    let team_row = fresh_text
        .lines()
        .enumerate()
        .find(|(_, line)| line.contains("team") && line.contains("no limits reported"));
    let (team_y, team_line) = team_row.expect("team row missing no limits reported");
    assert!(team_line.contains('★'));
    assert!(team_line.contains("2m ago"));
    assert!(!team_line.contains("not checked"));
    assert!(!team_line.contains('%'));
    assert!(!team_line.contains('█') && !team_line.contains('░'));
    let cells: Vec<&str> = team_line
        .split_whitespace()
        .filter(|part| *part == "-")
        .collect();
    assert_eq!(cells.len(), 2);
    let status_x = team_line[..team_line.find("no limits reported").unwrap()]
        .chars()
        .count() as u16;
    assert_eq!(fresh_buf[(status_x, team_y as u16)].fg, crate::tui::DIM);
    assert!(fresh_text.contains("5H 85% used, 7D - used (1 of 2 with fresh usage)"));

    accounts.open_picker();
    assert_eq!(accounts.picker_focus_name(), Some("team"));
    let picker_buf = crate::tui::tests::draw(100, 24, |frame| {
        accounts.render_picker_at(frame, frame.area(), now);
    });
    let picker_text = crate::tui::tests::buffer_text(&picker_buf);
    let (picker_y, picker_line) = picker_text
        .lines()
        .enumerate()
        .find(|(_, line)| line.contains("team") && line.contains("no limits reported"))
        .expect("picker row missing no limits reported");
    assert!(picker_line.contains('★'));
    assert!(!picker_line.contains('%') && !picker_line.contains("not checked"));
    let picker_x = picker_line[..picker_line.find("no limits reported").unwrap()]
        .chars()
        .count() as u16;
    assert_eq!(picker_buf[(picker_x, picker_y as u16)].fg, crate::tui::DIM);

    let stale_now = observed_time + Duration::from_secs(901);
    let stale_text = render(&mut accounts, stale_now);
    let stale_line = stale_text
        .lines()
        .find(|line| line.contains("team"))
        .unwrap();
    assert!(stale_line.contains("stale 15m"));
    assert!(stale_line.contains("unknown"));
    assert!(!stale_line.contains("no limits reported"));
    assert!(!stale_line.contains('★'));
    let stale_picker = crate::tui::tests::buffer_text(&crate::tui::tests::draw(100, 24, |frame| {
        accounts.render_picker_at(frame, frame.area(), stale_now);
    }));
    let stale_picker_line = stale_picker
        .lines()
        .find(|line| line.contains("team"))
        .unwrap();
    assert!(stale_picker_line.contains("stale 15m"));
    assert!(!stale_picker_line.contains("no limits reported"));

    accounts.close();
}
