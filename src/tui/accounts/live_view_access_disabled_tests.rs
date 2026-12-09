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
