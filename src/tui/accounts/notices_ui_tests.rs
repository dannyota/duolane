use super::*;
use crate::claude_accounts::limits::{Limits, UseStamp, Window};
use crate::claude_accounts::live_usage::LiveFailure;
use crate::claude_accounts::profile_state::Roster;
use crate::monitor::snapshot::MonitorSnapshot;
use crate::tui::actions::Finished;
use crate::tui::tests::{buffer_text, draw};
use crate::tui::{DetailSelection, DetailView, MonitorApp, MonitorPhase, render_at};
use crossterm::event::KeyCode;
use std::collections::BTreeMap;

#[test]
fn default_shared_account_newest_observation_and_multi_account_priority() {
    let mut rig = Rig::new(&["default", "work", "card", "extra"], "extra");
    rig.set_verified_details(&[
        ("default", "shared@example.com"),
        ("work", "shared@example.com"),
        ("card", "card@example.com"),
        ("extra", "extra@example.com"),
    ]);
    let reset = Some(T0_SECS + 7_200);
    rig.set_avail("default", "shared@example.com", T0_SECS, 20);
    rig.set_limited("work", "shared@example.com", T0_SECS + 60, reset);
    rig.set_limited("card", "card@example.com", T0_SECS + 60, reset);
    rig.set_limited("extra", "extra@example.com", T0_SECS + 60, reset);
    rig.refresh_profiles_at(&["default"], T0_SECS);
    rig.refresh_profiles_at(&["work", "card", "extra"], T0_SECS + 60);

    rig.app.accounts.used.insert(
        "card".into(),
        UseStamp {
            at: T0_SECS + 60,
            seq: 1,
        },
    );
    let (first, _) = rig.draw_frame(120, 24, T0_SECS + 60, tz(0), None);
    let line1 = footer_text(&first);
    assert!(
        line1.contains("! extra limited") && line1.contains("(+2 more)"),
        "{line1}"
    );

    rig.press(KeyCode::Esc);
    let (second, _) = rig.draw_frame(120, 24, T0_SECS + 60, tz(0), None);
    let line2 = footer_text(&second);
    assert!(
        line2.contains("! card limited") && line2.contains("(+1 more)"),
        "{line2}"
    );

    rig.press(KeyCode::Esc);
    let (third, _) = rig.draw_frame(120, 24, T0_SECS + 60, tz(0), None);
    let line3 = footer_text(&third);
    assert!(
        line3.contains("! default limited") && !line3.contains("more)"),
        "{line3}"
    );

    rig.app.accounts.used.insert(
        "work".into(),
        UseStamp {
            at: T0_SECS + 61,
            seq: 2,
        },
    );
    let (card_shared, _) = rig.draw_frame(120, 24, T0_SECS + 61, tz(0), None);
    assert!(footer_text(&card_shared).contains("! work limited"));

    rig.app.accounts.selected = "work".into();
    let (saved_shared, _) = rig.draw_frame(120, 24, T0_SECS + 61, tz(0), None);
    assert!(footer_text(&saved_shared).contains("! work limited"));

    rig.set_avail("default", "shared@example.com", T0_SECS + 120, 15);
    rig.refresh_profiles_at(&["default"], T0_SECS + 120);
    let (cleared_by_newer, _) = rig.draw_frame(120, 24, T0_SECS + 120, tz(0), None);
    assert!(!footer_text(&cleared_by_newer).contains("limited"));

    let mut bounded = Accounts::new(true);
    let mut statuses = Vec::new();
    let mut values = BTreeMap::new();
    for i in 0..66usize {
        let name = format!("p{i:02}");
        let email = format!("u{i:02}@example.com");
        statuses.push((
            name.clone(),
            format!(r#"{{"loggedIn":true,"email":"{email}","orgId":"org"}}"#),
        ));
        values.insert(
            name,
            (
                live_account(&email),
                Limits {
                    five_hour: Some(Window {
                        used: 1.0,
                        resets_at: Some(T0_SECS + 1_000 + i as u64 * 10),
                    }),
                    seven_day: None,
                    observed_at: T0_SECS,
                },
            ),
        );
    }
    let status_refs: Vec<(&str, &str)> = statuses
        .iter()
        .map(|(n, j)| (n.as_str(), j.as_str()))
        .collect();
    let roster = Roster::from_status(&status_refs);
    let first_64: BTreeMap<_, _> = values
        .iter()
        .take(64)
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    bounded.sync_limit_notices_from(&roster, &first_64, T0_SECS);
    assert_eq!(bounded.notices.episode_count(), 64);
    bounded
        .notices
        .dismiss_account(&live_account("u50@example.com"));
    let first_65: BTreeMap<_, _> = values
        .iter()
        .take(65)
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    bounded.sync_limit_notices_from(&roster, &first_65, T0_SECS);
    assert_eq!(bounded.notices.episode_count(), 64);
    assert!(
        !bounded
            .notices
            .has_episode(&live_account("u50@example.com"))
    );
    assert!(
        bounded
            .notices
            .has_episode(&live_account("u64@example.com"))
    );

    let only_66: BTreeMap<_, _> = values
        .iter()
        .skip(65)
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    bounded.sync_limit_notices_from(&roster, &only_66, T0_SECS);
    assert_eq!(bounded.notices.episode_count(), 64);
    assert!(
        !bounded
            .notices
            .has_episode(&live_account("u00@example.com"))
    );
    assert!(
        bounded
            .notices
            .has_episode(&live_account("u65@example.com"))
    );
}

#[test]
fn limit_notice_omits_suggestion_when_unavailable_saved_or_overridden() {
    let mut rig = Rig::new(&["work", "personal"], "work");
    rig.set_verified_details(&[
        ("work", "work@example.com"),
        ("personal", "personal@example.com"),
    ]);
    let reset = Some(T0_SECS + 7_200);
    rig.set_limited("work", "work@example.com", T0_SECS, reset);
    rig.set_failed("personal", LiveFailure::SignedOut);
    rig.refresh_all_at(T0_SECS);
    let (unavailable, _) = rig.draw_frame(120, 24, T0_SECS, tz(0), None);
    let text = footer_text(&unavailable);
    assert!(
        text.contains("! work limited, resets 14:00") && !text.contains("n to switch"),
        "{text}"
    );

    rig.set_avail("personal", "personal@example.com", T0_SECS, 10);
    rig.refresh_all_at(T0_SECS);
    rig.app.accounts.selected = "personal".into();
    let (saved_star, _) = rig.draw_frame(120, 24, T0_SECS, tz(0), None);
    let text = footer_text(&saved_star);
    assert!(
        text.contains("! work limited, resets 14:00") && !text.contains("n to switch"),
        "{text}"
    );

    rig.app.accounts.selected = "work".into();
    rig.app.accounts.overridden = true;
    let (overridden, _) = rig.draw_frame(120, 24, T0_SECS, tz(0), None);
    let text = footer_text(&overridden);
    assert!(
        text.contains("! work limited, resets 14:00") && !text.contains("n to switch"),
        "{text}"
    );
}

#[test]
fn limit_notice_renders_on_overview_footer_and_usage_message_line_with_priority() {
    let mut rig = Rig::new(&["work", "personal"], "work");
    rig.set_verified_details(&[
        ("work", "work@example.com"),
        ("personal", "personal@example.com"),
    ]);
    let reset = Some(T0_SECS + 7_200);
    rig.set_limited("work", "work@example.com", T0_SECS, reset);
    rig.set_avail("personal", "personal@example.com", T0_SECS, 12);
    rig.refresh_all_at(T0_SECS);

    let (ov, targets) = rig.draw_frame(120, 24, T0_SECS, tz(0), None);
    assert!(
        footer_text(&ov).contains("! work limited, resets 14:00. n to switch to personal (12%)")
    );
    assert!(targets.keys.iter().all(|(rect, _)| rect.y != 23));

    rig.app.phase = MonitorPhase::ConfirmingShutdown;
    let (shutdown_ov, _) = rig.draw_frame(120, 24, T0_SECS, tz(0), None);
    assert!(!footer_text(&shutdown_ov).contains("work limited"));
    rig.app.phase = MonitorPhase::Running;

    rig.app
        .active_resize
        .selection
        .set_notice("Copy sent to terminal");
    let (copy_ov, _) = rig.draw_frame(120, 24, T0_SECS, tz(0), None);
    assert!(footer_text(&copy_ov).contains("Copy sent to terminal"));

    rig.app
        .accounts
        .set_test_overview_banner(Some("Checking shop…"));
    let (banner_ov, _) = rig.draw_frame(120, 24, T0_SECS, tz(0), None);
    assert!(footer_text(&banner_ov).contains("Checking shop…"));

    let (err_ov, _) = rig.draw_frame(120, 24, T0_SECS, tz(0), Some("offline"));
    assert!(footer_text(&err_ov).contains("Reconnecting; showing last snapshot: offline"));
    rig.app.accounts.set_test_overview_banner(None);

    rig.app.usage_open = true;
    rig.app.accounts.overridden = true;
    let (usage_buf, _) = rig.draw_frame(120, 24, T0_SECS, tz(0), None);
    let usage_text = buffer_text(&usage_buf);
    assert!(usage_text.contains("! work limited, resets 14:00"));
    assert!(!footer_text(&usage_buf).contains("work limited"));
    rig.app.accounts.overridden = false;

    rig.app.accounts.display_notice = Some("not saved".into());
    let (disp_buf, _) = rig.draw_frame(120, 24, T0_SECS, tz(0), None);
    assert!(buffer_text(&disp_buf).contains("! not saved"));

    let _keep_worker = rig
        .app
        .accounts
        .set_test_submit_worker(Some("Switching shop to personal"));
    let (busy_buf, _) = rig.draw_frame(120, 24, T0_SECS, tz(0), None);
    assert!(buffer_text(&busy_buf).contains("Switching shop to personal…"));
    rig.app.accounts.set_test_submit_worker(None);
    rig.app.accounts.display_notice = None;

    let mut clear_rig = Rig::new(&["work", "personal"], "work");
    clear_rig.set_verified_details(&[
        ("work", "work@example.com"),
        ("personal", "personal@example.com"),
    ]);
    clear_rig.app.usage_open = true;
    clear_rig.app.accounts.finish(
        "Remove old",
        &Finished {
            ok: true,
            warned: false,
            summary: "done".into(),
        },
    );
    clear_rig.app.accounts.focus = 1;
    clear_rig.app.accounts.confirm_with(|_, _| Ok(()));
    clear_rig.app.accounts.confirmation_visible = true;
    clear_rig.app.accounts.confirm_with(|_, _| Ok(()));
    assert_eq!(clear_rig.app.accounts.status, "Saved for next launch");
    clear_rig.app.accounts.say(
        crate::claude_accounts::profile_state::Tone::Good,
        "Remove old: done".into(),
    );
    clear_rig.set_limited("personal", "personal@example.com", T0_SECS, reset);
    clear_rig.refresh_profiles_at(&["personal"], T0_SECS);
    assert!(clear_rig.app.accounts.controls.message().is_none());
    assert!(clear_rig.app.accounts.status.is_empty());

    let mut switcher_clear = Rig::new(&["work", "personal"], "work");
    switcher_clear.set_verified_details(&[
        ("work", "work@example.com"),
        ("personal", "personal@example.com"),
    ]);
    switcher_clear
        .app
        .accounts
        .use_focused_with("personal", |_, _| Ok(()));
    switcher_clear.app.usage_open = true;
    let (seen_save, _) = switcher_clear.draw_frame(120, 24, T0_SECS, tz(0), None);
    assert!(buffer_text(&seen_save).contains("personal saved for the next launch"));
    assert!(!switcher_clear.app.accounts.keep_status);
    switcher_clear.set_limited("work", "work@example.com", T0_SECS, reset);
    switcher_clear.refresh_profiles_at(&["work"], T0_SECS);
    assert!(switcher_clear.app.accounts.status.is_empty());
    let (after_clear, _) = switcher_clear.draw_frame(120, 24, T0_SECS, tz(0), None);
    assert!(buffer_text(&after_clear).contains("! work limited, resets 14:00"));

    let mut busy_rig = Rig::new(&["work", "personal"], "work");
    busy_rig.set_verified_details(&[
        ("work", "work@example.com"),
        ("personal", "personal@example.com"),
    ]);
    busy_rig.app.accounts.focus = 1;
    busy_rig.app.accounts.confirm_with(|_, _| Ok(()));
    busy_rig.app.accounts.confirmation_visible = true;
    busy_rig.app.accounts.confirm_with(|_, _| Ok(()));
    busy_rig.app.accounts.say(
        crate::claude_accounts::profile_state::Tone::Good,
        "Remove old: done".into(),
    );
    let _busy = busy_rig
        .app
        .accounts
        .set_test_submit_worker(Some("Switching shop to personal"));
    busy_rig.set_limited("personal", "personal@example.com", T0_SECS, reset);
    busy_rig.refresh_profiles_at(&["personal"], T0_SECS);
    assert!(busy_rig.app.accounts.controls.message().is_some());
    assert_eq!(busy_rig.app.accounts.status, "Saved for next launch");
    busy_rig.app.accounts.set_test_submit_worker(None);

    let mut name_rig = Rig::new(&["work", "personal"], "work");
    name_rig.set_verified_details(&[
        ("work", "work@example.com"),
        ("personal", "personal@example.com"),
    ]);
    name_rig.app.usage_open = true;
    name_rig.app.accounts.say(
        crate::claude_accounts::profile_state::Tone::Good,
        "Remove old: done".into(),
    );
    name_rig.app.accounts.action_key('a');
    for ch in "work".chars() {
        name_rig.app.accounts.type_key(KeyCode::Char(ch));
    }
    name_rig.app.accounts.type_key(KeyCode::Enter);
    name_rig.set_limited("work", "work@example.com", T0_SECS, reset);
    name_rig.refresh_profiles_at(&["work"], T0_SECS);
    assert_eq!(
        name_rig.app.accounts.controls.message().as_deref(),
        Some("work already exists; press l on it")
    );

    let mut keep_rig = Rig::new(&["work", "personal"], "work");
    keep_rig.set_verified_details(&[
        ("work", "work@example.com"),
        ("personal", "personal@example.com"),
    ]);
    keep_rig
        .app
        .accounts
        .use_focused_with("personal", |_, _| Ok(()));
    assert!(keep_rig.app.accounts.keep_status);
    keep_rig.app.accounts.say(
        crate::claude_accounts::profile_state::Tone::Bad,
        "Remove old: failed".into(),
    );
    keep_rig.app.accounts.display_notice = Some("not saved".into());
    keep_rig.set_limited("personal", "personal@example.com", T0_SECS, reset);
    keep_rig.refresh_profiles_at(&["personal"], T0_SECS);
    assert!(
        keep_rig
            .app
            .accounts
            .status
            .contains("personal saved for the next launch")
    );
    assert!(keep_rig.app.accounts.controls.message().is_some());
    assert!(keep_rig.app.accounts.display_notice.is_some());

    keep_rig.app.usage_open = true;
    keep_rig.app.accounts.display_notice = None;
    let (bad_over_limit, _) = keep_rig.draw_frame(120, 24, T0_SECS, tz(0), None);
    let bad_text = buffer_text(&bad_over_limit);
    assert!(bad_text.contains("Remove old: failed") && !bad_text.contains("! personal limited"));
    keep_rig.app.accounts.controls.clear_message();
    let (sel_over_limit, _) = keep_rig.draw_frame(120, 24, T0_SECS, tz(0), None);
    let sel_text = buffer_text(&sel_over_limit);
    assert!(
        sel_text.contains("personal saved for the next launch")
            && !sel_text.contains("! personal limited")
    );

    keep_rig.app.accounts.keep_status = false;
    keep_rig
        .app
        .accounts
        .use_focused_with("work", |_, _| Err(()));
    keep_rig.app.accounts.keep_status = false;
    keep_rig.set_limited("work", "work@example.com", T0_SECS, reset);
    keep_rig.refresh_profiles_at(&["work"], T0_SECS);
    assert_eq!(
        keep_rig.app.accounts.status,
        crate::tui::accounts::SELECTION_REFUSED
    );
    let (refused_over_limit, _) = keep_rig.draw_frame(120, 24, T0_SECS, tz(0), None);
    let refused_text = buffer_text(&refused_over_limit);
    assert!(
        refused_text.contains(crate::tui::accounts::SELECTION_REFUSED)
            && !refused_text.contains("! work limited")
    );
}

#[test]
fn n_opens_switcher_esc_dismisses_drawn_banner_and_selection_change_dismisses_others() {
    let mut rig = Rig::new(&["work", "personal", "backup"], "work");
    rig.set_verified_details(&[
        ("work", "work@example.com"),
        ("personal", "personal@example.com"),
        ("backup", "backup@example.com"),
    ]);
    let reset = Some(T0_SECS + 7_200);
    rig.set_limited("work", "work@example.com", T0_SECS, reset);
    rig.set_avail("personal", "personal@example.com", T0_SECS, 10);
    rig.set_limited("backup", "backup@example.com", T0_SECS, reset);
    rig.refresh_all_at(T0_SECS);

    rig.press(KeyCode::Char('n'));
    assert!(rig.app.accounts.picker_open());
    assert_eq!(rig.app.accounts.picker_focus_name(), Some("personal"));
    rig.press(KeyCode::Esc);
    assert!(!rig.app.accounts.picker_open());

    rig.app.accounts.open_picker();
    rig.app
        .accounts
        .use_focused_with("personal", |_, _| Err(()));
    let (after_refusal, _) = rig.draw_frame(120, 24, T0_SECS, tz(0), None);
    assert!(footer_text(&after_refusal).contains("! work limited"));

    rig.draw_frame(120, 24, T0_SECS, tz(0), Some("offline"));
    rig.press(KeyCode::Esc);
    let (after_err_esc, _) = rig.draw_frame(120, 24, T0_SECS, tz(0), None);
    assert!(footer_text(&after_err_esc).contains("! work limited"));

    rig.app
        .accounts
        .set_test_overview_banner(Some("Checking shop…"));
    rig.draw_frame(120, 24, T0_SECS, tz(0), None);
    rig.press(KeyCode::Esc);
    rig.app.accounts.set_test_overview_banner(None);
    let (after_banner_esc, _) = rig.draw_frame(120, 24, T0_SECS, tz(0), None);
    assert!(footer_text(&after_banner_esc).contains("! work limited"));

    rig.app.show_help = true;
    rig.draw_frame(120, 24, T0_SECS, tz(0), None);
    rig.press(KeyCode::Esc);
    assert!(!rig.app.show_help);
    let (after_help_esc, _) = rig.draw_frame(120, 24, T0_SECS, tz(0), None);
    assert!(footer_text(&after_help_esc).contains("! work limited"));

    rig.app.detail = Some(DetailView::Session(DetailSelection::Keyboard));
    rig.draw_frame(120, 24, T0_SECS, tz(0), None);
    rig.press(KeyCode::Esc);
    assert!(rig.app.detail.is_none());
    let (after_detail_esc, _) = rig.draw_frame(120, 24, T0_SECS, tz(0), None);
    assert!(footer_text(&after_detail_esc).contains("! work limited"));

    rig.app.usage_open = true;
    rig.draw_frame(120, 24, T0_SECS, tz(0), None);
    rig.press(KeyCode::Esc);
    assert!(!rig.app.usage_open);
    let (back_ov, _) = rig.draw_frame(120, 24, T0_SECS, tz(0), None);
    assert!(footer_text(&back_ov).contains("! work limited"));

    rig.press(KeyCode::Esc);
    let (after_dismiss, _) = rig.draw_frame(120, 24, T0_SECS, tz(0), None);
    assert!(footer_text(&after_dismiss).contains("! backup limited"));

    rig.app.accounts.open_picker();
    rig.app.accounts.use_focused_with("backup", |_, _| Ok(()));
    let (kept_new_sel, _) = rig.draw_frame(120, 24, T0_SECS, tz(0), None);
    assert!(footer_text(&kept_new_sel).contains("! backup limited"));

    rig.app.accounts.open_picker();
    rig.app.accounts.use_focused_with("backup", |_, _| Ok(()));
    let (same_save_dismissed, _) = rig.draw_frame(120, 24, T0_SECS, tz(0), None);
    assert!(!footer_text(&same_save_dismissed).contains("limited"));

    let mut enter_rig = Rig::new(&["work", "personal"], "work");
    enter_rig.set_verified_details(&[
        ("work", "work@example.com"),
        ("personal", "personal@example.com"),
    ]);
    enter_rig.set_limited("work", "work@example.com", T0_SECS, reset);
    enter_rig.refresh_profiles_at(&["work"], T0_SECS);
    enter_rig.app.accounts.focus = 1;
    enter_rig.app.accounts.confirm_with(|_, _| Ok(()));
    enter_rig.app.accounts.confirmation_visible = true;
    enter_rig.app.accounts.confirm_with(|_, _| Ok(()));
    let (after_enter, _) = enter_rig.draw_frame(120, 24, T0_SECS, tz(0), None);
    assert!(!footer_text(&after_enter).contains("work limited"));

    let mut reload_rig = Rig::new(&["work", "personal"], "work");
    reload_rig.set_verified_details(&[
        ("work", "work@example.com"),
        ("personal", "personal@example.com"),
    ]);
    reload_rig.set_limited("work", "work@example.com", T0_SECS, reset);
    reload_rig.refresh_profiles_at(&["work"], T0_SECS);
    reload_rig
        .app
        .accounts
        .load_roster_with(false, || Err(anyhow::anyhow!("transient")));
    reload_rig.app.accounts.load_roster_with(false, || {
        Ok((
            vec!["work".into(), "personal".into()],
            BTreeMap::from([
                ("work".into(), "test".into()),
                ("personal".into(), "test".into()),
            ]),
            "work".into(),
            false,
        ))
    });
    let (after_same_recover, _) = reload_rig.draw_frame(120, 24, T0_SECS, tz(0), None);
    assert!(footer_text(&after_same_recover).contains("! work limited"));

    reload_rig
        .app
        .accounts
        .load_roster_with(false, || Err(anyhow::anyhow!("transient")));
    reload_rig.app.accounts.load_roster_with(false, || {
        Ok((
            vec!["work".into(), "personal".into()],
            BTreeMap::from([
                ("work".into(), "test".into()),
                ("personal".into(), "test".into()),
            ]),
            "personal".into(),
            false,
        ))
    });
    let (after_reload, _) = reload_rig.draw_frame(120, 24, T0_SECS, tz(0), None);
    assert!(!footer_text(&after_reload).contains("work limited"));
}

#[test]
fn limit_notice_sanitizes_text_and_fits_120_80_and_60_columns() {
    let hostile_profile = "\x1b[31mwork\x1b]0;evil\x07\u{202e}";
    let hostile_target = "\x1b[1mpersonal\r\n";
    let mut rig = Rig::new(&[hostile_profile, hostile_target], hostile_profile);
    rig.set_verified_details(&[
        (hostile_profile, "secret-work@example.com"),
        (hostile_target, "secret-personal@example.com"),
    ]);
    let next_day = T0_SECS + 4 * 86_400 + 7_200;
    rig.set_limited(
        hostile_profile,
        "secret-work@example.com",
        T0_SECS,
        Some(next_day),
    );
    rig.set_avail(hostile_target, "secret-personal@example.com", T0_SECS, 12);
    rig.refresh_all_at(T0_SECS);

    for width in [120u16, 80, 60] {
        rig.app.usage_open = false;
        let (ov, _) = rig.draw_frame(width, 24, T0_SECS, tz(0), None);
        let ov_footer = footer_text(&ov);
        assert!(!ov_footer.contains('\x1b') && !ov_footer.contains('\u{202e}'));
        assert!(!ov_footer.contains("secret-work@example.com"));
        assert!(!ov_footer.contains("secret-personal@example.com"));
        assert!(ov_footer.contains("! work limited"), "{width}: {ov_footer}");
        if width >= 80 {
            assert!(
                ov_footer.contains("n to switch to personal (12%)"),
                "{width}: {ov_footer}"
            );
        } else {
            assert!(ov_footer.contains("· n → personal"), "{width}: {ov_footer}");
        }

        rig.app.usage_open = true;
        let (usage, _) = rig.draw_frame(width, 24, T0_SECS, tz(0), None);
        let usage_text = buffer_text(&usage);
        assert!(
            usage_text.contains("! work limited"),
            "{width}: {usage_text}"
        );
    }

    let (_, tiny_line) = rig
        .app
        .accounts
        .render_limit_notice(12, time_at(T0_SECS), &tz(0))
        .unwrap();
    let tiny_text = tiny_line.to_string();
    assert!(crate::tui::cells::display_width(&tiny_text) <= 12);
    assert!(tiny_text.contains('…'));
    assert!(super::super::clean_field(&"a".repeat(2048)).len() <= 1024);
}

#[test]
fn attached_and_demo_monitors_never_show_limit_notice() {
    let state: MonitorSnapshot = crate::monitor::mock_state().into();
    let registry = crate::registry::Registry::with_default_alias();
    let roster = Roster::from_status(&[(
        "work",
        r#"{"loggedIn":true,"email":"work@example.com","orgId":"org"}"#,
    )]);
    let limits = Limits {
        five_hour: Some(Window {
            used: 1.0,
            resets_at: Some(T0_SECS + 7_200),
        }),
        seven_day: None,
        observed_at: T0_SECS,
    };
    let values = BTreeMap::from([("work".into(), (live_account("work@example.com"), limits))]);
    for mut app in [
        MonitorApp::from_session(crate::tui::UiSession::attached(
            "http://127.0.0.1:8787".into(),
        )),
        MonitorApp::from_session(crate::tui::UiSession::mock(8787, &registry)),
    ] {
        app.accounts.names = vec!["work".into()];
        app.accounts.selected = "work".into();
        app.accounts.identities.insert("work".into(), "test".into());
        app.accounts.details.set_checked(roster.clone());
        app.accounts.limits.insert("work".into(), limits);
        app.accounts
            .sync_limit_notices_from(&roster, &values, T0_SECS);
        app.accounts.refresh_if_due_at(time_at(T0_SECS));
        assert_eq!(app.accounts.notices.episode_count(), 0);

        app.accounts
            .notices
            .seed_test_episode(live_account("work@example.com"), T0_SECS + 7_200);
        assert!(
            app.accounts
                .render_limit_notice(120, time_at(T0_SECS), &tz(0))
                .is_none()
        );
        let ov = draw(120, 24, |frame| {
            render_at(frame, &mut app, &state, time_at(T0_SECS), tz(0));
        });
        assert!(!footer_text(&ov).contains("limited"));
        app.usage_open = true;
        let usage = draw(120, 24, |frame| {
            render_at(frame, &mut app, &state, time_at(T0_SECS), tz(0));
        });
        assert!(!buffer_text(&usage).contains("work limited"));
    }
}
