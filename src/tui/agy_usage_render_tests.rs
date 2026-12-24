use crate::agy::live_usage::{LiveAgyGroup, LiveAgyUsage, LiveAgyWindow};
use std::time::{Duration, SystemTime};

fn sample_groups(now: SystemTime, count: usize) -> LiveAgyUsage {
    let mut groups = vec![
        LiveAgyGroup {
            name: "Gemini Models".into(),
            five_hour: Some(LiveAgyWindow {
                used_percent: 0.0,
                reset_at: None,
            }),
            weekly: Some(LiveAgyWindow {
                used_percent: 25.0,
                reset_at: Some(now + Duration::from_secs(7200)),
            }),
        },
        LiveAgyGroup {
            name: "Claude and GPT models".into(),
            five_hour: Some(LiveAgyWindow {
                used_percent: 60.0,
                reset_at: Some(now + Duration::from_secs(3600)),
            }),
            weekly: Some(LiveAgyWindow {
                used_percent: 85.0,
                reset_at: Some(now + Duration::from_secs(86400)),
            }),
        },
    ];
    for index in 2..count {
        groups.push(LiveAgyGroup {
            name: format!("Extra Group {index}"),
            five_hour: Some(LiveAgyWindow {
                used_percent: 10.0,
                reset_at: None,
            }),
            weekly: Some(LiveAgyWindow {
                used_percent: 20.0,
                reset_at: Some(now + Duration::from_secs(86400)),
            }),
        });
    }
    groups.truncate(count);
    LiveAgyUsage {
        observed_at: now,
        groups,
    }
}

#[test]
fn short_agy_pane_omits_state_line_to_show_groups() {
    use crate::tui::agy_usage::{AgyPaneView, render};
    use crate::tui::usage_limits::display::UsageDisplay;
    let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000);

    let two_view = AgyPaneView::Fresh(sample_groups(now, 2), now);
    let buf = crate::tui::tests::draw(52, 4, |frame| {
        render(
            frame,
            frame.area(),
            &two_view,
            now,
            jiff::tz::TimeZone::UTC,
            UsageDisplay::Used,
            false,
        );
    });
    let text = crate::tui::tests::buffer_text(&buf);
    assert!(!text.contains("Last reported"), "{text}");
    assert!(text.contains("Gemini Models"), "{text}");
    assert!(text.contains("Claude"), "{text}");

    let three_view = AgyPaneView::Fresh(sample_groups(now, 3), now);
    let buf = crate::tui::tests::draw(52, 4, |frame| {
        render(
            frame,
            frame.area(),
            &three_view,
            now,
            jiff::tz::TimeZone::UTC,
            UsageDisplay::Used,
            false,
        );
    });
    let text = crate::tui::tests::buffer_text(&buf);
    assert!(!text.contains("Last reported"), "{text}");
    assert!(text.contains("Gemini Models"), "{text}");
    assert!(text.contains("… 2 more"), "{text}");

    let one_view = AgyPaneView::Fresh(sample_groups(now, 1), now);
    let buf = crate::tui::tests::draw(52, 3, |frame| {
        render(
            frame,
            frame.area(),
            &one_view,
            now,
            jiff::tz::TimeZone::UTC,
            UsageDisplay::Used,
            false,
        );
    });
    let text = crate::tui::tests::buffer_text(&buf);
    assert!(!text.contains("Last reported"), "{text}");
    assert!(text.contains("Gemini Models"), "{text}");

    let buf = crate::tui::tests::draw(52, 3, |frame| {
        render(
            frame,
            frame.area(),
            &two_view,
            now,
            jiff::tz::TimeZone::UTC,
            UsageDisplay::Used,
            false,
        );
    });
    let text = crate::tui::tests::buffer_text(&buf);
    assert!(!text.contains("Last reported"), "{text}");
    assert!(text.contains("… 2 more"), "{text}");
}

#[test]
fn two_lines_mode_wraps_long_window_lines_without_clipping() {
    use crate::tui::agy_usage::{AgyPaneView, render};
    let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000);
    let usage = LiveAgyUsage {
        observed_at: now,
        groups: vec![LiveAgyGroup {
            name: "Claude and GPT models".into(),
            five_hour: Some(LiveAgyWindow {
                used_percent: 100.0,
                reset_at: Some(now + Duration::from_secs(10 * 3600 + 59 * 60)),
            }),
            weekly: Some(LiveAgyWindow {
                used_percent: 100.0,
                reset_at: Some(now + Duration::from_secs(23 * 3600 + 59 * 60)),
            }),
        }],
    };
    let view = AgyPaneView::Fresh(usage, now);
    let buf = crate::tui::tests::draw(28, 7, |frame| {
        render(
            frame,
            frame.area(),
            &view,
            now,
            jiff::tz::TimeZone::UTC,
            crate::tui::usage_limits::display::UsageDisplay::Used,
            false,
        );
    });
    let text = crate::tui::tests::buffer_text(&buf);
    assert!(text.contains("10h59m") && text.contains("23h59m"), "{text}");
}

#[cfg(unix)]
#[test]
fn agy_pane_renders_percent_left_with_used_bar_color() {
    use crate::agy::live_usage::{LiveAgyGroup, LiveAgyUsage, LiveAgyWindow};
    use crate::tui::agy_usage::{AgyPaneView, render};
    use crate::tui::usage_limits::display::UsageDisplay;
    use std::time::{Duration, UNIX_EPOCH};

    let now = UNIX_EPOCH + Duration::from_secs(1_704_067_200);
    let view = AgyPaneView::Fresh(
        LiveAgyUsage {
            observed_at: now,
            groups: vec![LiveAgyGroup {
                name: "Gemini Models".into(),
                five_hour: Some(LiveAgyWindow {
                    used_percent: 85.0,
                    reset_at: Some(now + Duration::from_secs(3600)),
                }),
                weekly: Some(LiveAgyWindow {
                    used_percent: 20.0,
                    reset_at: Some(now + Duration::from_secs(86_400)),
                }),
            }],
        },
        now,
    );
    let buffer = crate::tui::tests::draw(80, 8, |frame| {
        render(
            frame,
            frame.area(),
            &view,
            now,
            jiff::tz::TimeZone::UTC,
            UsageDisplay::Left,
            false,
        );
    });
    let text = crate::tui::tests::buffer_text(&buffer);
    assert!(text.contains("15.0% left"));
    assert!(text.contains("80.0% left"));
    let row_5h = (0..buffer.area.height)
        .find(|&y| {
            (0..buffer.area.width)
                .map(|x| buffer[(x, y)].symbol())
                .collect::<String>()
                .contains("15.0% left")
        })
        .unwrap();
    let bar_x = (0..buffer.area.width)
        .find(|&x| buffer[(x, row_5h)].symbol() == "█")
        .unwrap();
    assert_eq!(buffer[(bar_x, row_5h)].fg, crate::tui::RED);
}

#[cfg(unix)]
#[test]
fn agy_pane_weekly_past_pace_shows_tick_and_marks_and_epoch_has_none() {
    use crate::agy::live_usage::parse_usage;
    use crate::tui::agy_usage::{AgyPaneView, render};
    use crate::tui::usage_limits::display::UsageDisplay;
    use std::time::{Duration, UNIX_EPOCH};

    let now = UNIX_EPOCH + Duration::from_secs(1_704_067_200);
    let json = br#"{
        "status": "SUCCESS",
        "num_turns": 0,
        "command": {
            "data": {
                "groups": [{
                    "name": "Gemini Models",
                    "buckets": [
                        {"window": "5h", "remaining_fraction": 1.0, "reset_time": "1970-01-01T00:00:00Z"},
                        {"window": "weekly", "remaining_fraction": 0.15, "reset_time": "2024-01-04T00:00:00Z"}
                    ]
                }]
            }
        }
    }"#;
    let usage = parse_usage(json, now).unwrap().display_usage();
    let view = AgyPaneView::Fresh(usage, now);
    let buf = crate::tui::tests::draw(90, 8, |frame| {
        render(
            frame,
            frame.area(),
            &view,
            now,
            jiff::tz::TimeZone::UTC,
            UsageDisplay::Used,
            false,
        );
    });
    let row_of = |needle: &str| -> (u16, String) {
        let y = (0..buf.area.height)
            .find(|&y| {
                (0..buf.area.width)
                    .map(|x| buf[(x, y)].symbol())
                    .collect::<String>()
                    .contains(needle)
            })
            .expect("row missing");
        let text = (0..buf.area.width)
            .map(|x| buf[(x, y)].symbol())
            .collect::<String>();
        (y, text)
    };
    let (_, row_5h) = row_of("  5h ");
    assert!(
        !row_5h.contains('┃') && !row_5h.contains('!') && !row_5h.contains('▲'),
        "{row_5h}"
    );
    assert!(row_5h.contains("reset -"), "{row_5h}");

    let (week_y, row_week) = row_of("  weekly ");
    assert!(row_week.contains("85.0% ! ▲"), "{row_week}");
    let tick_x = (0..buf.area.width)
        .find(|&x| buf[(x, week_y)].symbol() == "┃")
        .expect("pace tick missing");
    assert_eq!(buf[(tick_x, week_y)].fg, crate::tui::WHITE);
    let bang_x = (0..buf.area.width)
        .find(|&x| buf[(x, week_y)].symbol() == "!")
        .expect("! mark missing");
    assert_eq!(buf[(bang_x, week_y)].fg, crate::tui::RED);
    let ahead_x = (0..buf.area.width)
        .find(|&x| buf[(x, week_y)].symbol() == "▲")
        .expect("▲ mark missing");
    assert_eq!(buf[(ahead_x, week_y)].fg, crate::tui::YELLOW);
}
