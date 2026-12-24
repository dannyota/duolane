use super::*;

#[test]
fn access_disabled_row_renders_reason_skips_suggestion_and_totals() {
    let now = SystemTime::now();
    let observed = jiff::Timestamp::from_second(
        now.duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64,
    )
    .unwrap();
    let mut accounts = Accounts::new(true);
    accounts.test_roster = quick::TestRoster::InMemory;
    accounts.identity_checked = Some(Instant::now() + Duration::from_secs(3600));
    accounts.names = vec!["saved".into(), "disabled".into(), "backup".into()];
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
            if name == "disabled" {
                return Err(LiveFailure::AccessDisabled);
            }
            let used_percent = if name == "saved" { 90 } else { 40 };
            Ok(LiveClaudeUsage {
                observed,
                five_hour: Some(LiveWindow {
                    used_percent,
                    resets_at: Some(observed + jiff::SignedDuration::from_hours(2)),
                }),
                seven_day: None,
            })
        },
        |_| Err(crate::providers::codex::live_usage::LiveChatGptFailure::NotConfigured.into()),
    ));
    accounts
        .live
        .as_mut()
        .unwrap()
        .open(&accounts.names, &accounts.identities, now);
    assert!(
        wait_until(|| {
            accounts.live.as_mut().unwrap().tick(now);
            let live = accounts.live.as_ref().unwrap();
            matches!(live.fresh("saved", now), live_usage::Row::Fresh(..))
                && matches!(
                    live.fresh("disabled", now),
                    live_usage::Row::Failed(LiveFailure::AccessDisabled)
                )
                && matches!(live.fresh("backup", now), live_usage::Row::Fresh(..))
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
                "disabled",
                r#"{"loggedIn":true,"email":"disabled","orgId":"org","subscriptionType":"team"}"#,
            ),
            (
                "backup",
                r#"{"loggedIn":true,"email":"backup","orgId":"org"}"#,
            ),
        ],
    );

    let text = render(&mut accounts, now);
    let disabled_line = text
        .lines()
        .find(|line| line.contains("disabled"))
        .expect("missing disabled row");
    assert!(disabled_line.contains("unknown · access disabled"));
    assert!(!disabled_line.contains('★'));
    assert!(!disabled_line.contains('%'));
    let backup_line = text
        .lines()
        .find(|line| line.contains("backup"))
        .expect("missing backup row");
    assert!(backup_line.contains('★'));
    assert!(text.contains("(2 of 3 with fresh usage)"));

    accounts.open_picker();
    assert_eq!(accounts.picker_focus_name(), Some("backup"));
    let picker_text = crate::tui::tests::buffer_text(&crate::tui::tests::draw(100, 24, |frame| {
        accounts.render_picker_at(frame, frame.area(), now);
    }));
    let picker_disabled = picker_text
        .lines()
        .find(|line| line.contains("disabled"))
        .expect("missing disabled picker row");
    assert!(picker_disabled.contains("unknown · access disabled"));
    assert!(!picker_disabled.contains('★'));
    let picker_backup = picker_text
        .lines()
        .find(|line| line.contains("backup"))
        .expect("missing backup picker row");
    assert!(picker_backup.contains('★'));

    accounts.selected = "disabled".into();
    let card = accounts.claude_card(now);
    assert!(matches!(
        card.content,
        cards::CardContent::State { ref text, warning: false }
            if text == "unknown · access disabled"
    ));

    accounts.close();
}

fn disabled_picker(
    name: &'static str,
    email: &'static str,
    status: &'static str,
    now: SystemTime,
) -> Accounts {
    let observed = jiff::Timestamp::from_second(
        now.duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64,
    )
    .unwrap();
    let mut accounts = Accounts::new(true);
    accounts.test_roster = quick::TestRoster::InMemory;
    accounts.identity_checked = Some(Instant::now() + Duration::from_secs(3600));
    accounts.names = vec!["backup".into(), name.into()];
    accounts.selected = "backup".into();
    accounts.identities = accounts
        .names
        .iter()
        .map(|name| (name.clone(), "test".into()))
        .collect();
    accounts.live = Some(live_usage::LiveUsage::new(
        move |profile, _| {
            Ok(LiveAccount {
                email: if profile == name { email } else { profile }.into(),
                organization: "org".into(),
            })
        },
        move |profile, _, _| {
            if profile == name {
                return Err(LiveFailure::AccessDisabled);
            }
            Ok(LiveClaudeUsage {
                observed,
                five_hour: Some(LiveWindow {
                    used_percent: 40,
                    resets_at: Some(observed + jiff::SignedDuration::from_hours(2)),
                }),
                seven_day: None,
            })
        },
        |_| Err(crate::providers::codex::live_usage::LiveChatGptFailure::NotConfigured.into()),
    ));
    accounts
        .live
        .as_mut()
        .unwrap()
        .open(&accounts.names, &accounts.identities, now);
    assert!(
        wait_until(|| {
            accounts.live.as_mut().unwrap().tick(now);
            let live = accounts.live.as_ref().unwrap();
            matches!(live.fresh("backup", now), live_usage::Row::Fresh(..))
                && matches!(
                    live.fresh(name, now),
                    live_usage::Row::Failed(LiveFailure::AccessDisabled)
                )
        }),
        "scheduler did not finish"
    );
    set_details(
        &mut accounts,
        vec![
            (
                "backup",
                r#"{"loggedIn":true,"email":"backup","orgId":"org"}"#,
            ),
            (name, status),
        ],
    );
    render(&mut accounts, now);
    accounts.open_picker();
    accounts
}

fn picker_lines(accounts: &mut Accounts, width: u16, now: SystemTime) -> Vec<String> {
    crate::tui::tests::buffer_text(&crate::tui::tests::draw(width, 24, |frame| {
        accounts.render_picker_at(frame, frame.area(), now);
    }))
    .lines()
    .map(str::to_owned)
    .collect()
}

#[test]
fn long_usage_label_never_drops_the_account_column() {
    let now = SystemTime::now();
    let email = "engineer.name@example-co.com";
    assert_eq!(email.len(), 28);
    let mut accounts = disabled_picker(
        "off",
        email,
        r#"{"loggedIn":true,"email":"engineer.name@example-co.com","orgId":"org"}"#,
        now,
    );
    let cut = picker_lines(&mut accounts, 71, now);
    let header = cut.iter().find(|line| line.contains("PROFILE")).unwrap();
    assert!(header.contains("ACCOUNT"));
    let row = cut.iter().find(|line| line.contains("off")).unwrap();
    assert!(row.contains(email));
    assert!(row.contains("unknown · access disabl…"));
    assert!(!row.contains("access disabled"));
    let full = picker_lines(&mut accounts, 72, now);
    let row = full.iter().find(|line| line.contains("off")).unwrap();
    assert!(row.contains(email));
    assert!(row.contains("unknown · access disabled"));
    accounts.close();
}

#[test]
fn narrowest_switcher_cuts_a_long_label_inside_its_slot() {
    let now = SystemTime::now();
    let mut accounts = disabled_picker(
        "profile-name-16c",
        "off",
        r#"{"loggedIn":true,"email":"off","orgId":"org"}"#,
        now,
    );
    let lines = picker_lines(&mut accounts, 51, now);
    let header = lines.iter().find(|line| line.contains("PROFILE")).unwrap();
    assert!(header.contains("5H") && header.contains("WEEK"));
    assert!(!header.contains("ACCOUNT"));
    let row = lines
        .iter()
        .find(|line| line.contains("profile-name-16c"))
        .unwrap();
    assert!(row.contains("unknown · access disabl…"));
    assert!(!row.contains("access disabled"));
    assert!(row.trim_end().ends_with('│'));
    assert!(lines.iter().all(|line| line.chars().count() <= 51));
    accounts.close();
}
