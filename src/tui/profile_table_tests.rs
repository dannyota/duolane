use super::super::usage_limits::display::UsageDisplay;
use super::*;

fn state() -> ProfileState {
    ProfileState {
        five_hour: Some(WindowView {
            percent: 23,
            reset: Some("1h42m".into()),
            reset_in: None,
        }),
        seven_day: Some(WindowView {
            percent: 100,
            reset: None,
            reset_in: None,
        }),
        email: Some("first@example.com".into()),
        plan: Some("team".into()),
        account: Some("first@example.com (team)".into()),
        login: Some(("2d left".into(), Tone::Warn)),
        status: "limited 29m".into(),
        status_tone: Tone::Bad,
        seen: Some("2h ago".into()),
        stale: true,
        same_as: Some("default".into()),
        suggested: true,
        ..Default::default()
    }
}

fn rows(state: &ProfileState) -> Vec<Row<'_>> {
    vec![
        Row {
            name: "backup",
            saved: true,
            ignored: false,
            focused: false,
            state: Some(state),
            label: None,
        },
        Row {
            name: "new",
            saved: false,
            ignored: false,
            focused: true,
            state: None,
            label: None,
        },
    ]
}

#[test]
fn wide_table_shows_every_column_with_tones() {
    let state = state();
    let rows = rows(&state);
    let columns = Columns::fit(&rows, 140);
    assert_eq!(
        columns.header(UsageDisplay::Used).to_string().trim_end(),
        "   PROFILE  ACCOUNT            PLAN  5H                       WEEK                     LOGIN  STATUS       SEEN"
    );
    let line = columns.line(&rows[0], UsageDisplay::Used);
    assert_eq!(
        line.to_string().trim_end(),
        "●★ backup   first@example.com  team  █░░░░░   23% 1h42m       ██████  100% !           2d     limited 29m  stale 2h  same as default"
    );
    let color = |text: &str| {
        line.spans
            .iter()
            .find(|span| span.content.trim() == text)
            .and_then(|span| span.style.fg)
    };
    assert_eq!(color("2d"), Some(YELLOW));
    assert_eq!(color("limited 29m"), Some(RED));
    assert_eq!(color("stale 2h"), Some(YELLOW));
    let unknown = columns.line(&rows[1], UsageDisplay::Used);
    assert!(unknown.to_string().starts_with("   new      -"));
    assert_eq!(unknown.spans[2].style.bg, Some(SELECTED_BG));
}

#[test]
fn narrow_table_drops_columns_but_keeps_name_windows_and_status() {
    let state = state();
    let rows = rows(&state);
    for width in [100, 78, 60, 57] {
        let columns = Columns::fit(&rows, width);
        let line = columns.line(&rows[0], UsageDisplay::Used).to_string();
        assert!(cells::display_width(&line) <= width, "{width}: {line}");
        assert!(
            line.contains("backup")
                && line.contains("23% 1h42m")
                && line.contains("100% !")
                && line.contains("limited 29m"),
            "{width}: {line}"
        );
    }
    assert!(Columns::fit(&rows, 78).account == 0 || !Columns::fit(&rows, 78).bars);
}

#[test]
fn a_row_never_read_says_not_checked_and_a_failed_one_a_dash() {
    let unread = ProfileState {
        email: Some("second@example.com".into()),
        status: "unknown".into(),
        ..Default::default()
    };
    let failed = RowLabel {
        text: "unknown · timed out".into(),
        warning: false,
        seen_only: false,
    };
    let row = |label| Row {
        name: "unread",
        saved: false,
        ignored: false,
        focused: false,
        state: Some(&unread),
        label,
    };
    let columns = Columns::fit(&[row(None)], 140);
    let line = columns.line(&row(None), UsageDisplay::Used);
    let cell = line
        .spans
        .iter()
        .find(|span| span.content.contains("not checked"))
        .unwrap();
    assert_eq!(cell.style.fg, Some(DIM));
    assert!(
        !columns
            .line(&row(Some(&failed)), UsageDisplay::Used)
            .to_string()
            .contains("not checked")
    );
}

#[test]
fn percent_left_flips_numbers_bars_and_headers_while_color_follows_used() {
    let mut mid = state();
    mid.five_hour = Some(WindowView {
        percent: 60,
        reset: Some("2h".into()),
        reset_in: None,
    });
    mid.seven_day = Some(WindowView {
        percent: 85,
        reset: Some("3d".into()),
        reset_in: None,
    });
    let base = state();
    let rows = vec![
        Row {
            name: "low",
            saved: false,
            ignored: false,
            focused: false,
            state: Some(&base),
            label: None,
        },
        Row {
            name: "high",
            saved: false,
            ignored: false,
            focused: false,
            state: Some(&mid),
            label: None,
        },
    ];
    let columns = Columns::fit(&rows, 140);
    let header = columns.header(UsageDisplay::Left).to_string();
    assert!(header.contains("5H LEFT") && header.contains("WEEK LEFT"));
    let low = columns.line(&rows[0], UsageDisplay::Left);
    let low_text = low.to_string();
    assert!(low_text.contains("█████░   77% 1h42m") && low_text.contains("░░░░░░    0% !"));
    let low_bar = low.spans.iter().find(|s| s.content == "█████").unwrap();
    assert_eq!(low_bar.style.fg, Some(PURPLE));
    let high = columns.line(&rows[1], UsageDisplay::Left);
    let high_text = high.to_string();
    assert!(high_text.contains("██░░░░   40% 2h") && high_text.contains("█░░░░░   15% ! 3d"));
    let mid_bar = high.spans.iter().find(|s| s.content == "██").unwrap();
    assert_eq!(mid_bar.style.fg, Some(YELLOW));
    let red_bar = high.spans.iter().find(|s| s.content == "█").unwrap();
    assert_eq!(red_bar.style.fg, Some(RED));
}

#[test]
fn summary_gives_the_focused_account_in_full() {
    let state = state();
    let text = summary(&rows(&state)[0], "checked 2m ago").to_string();
    assert_eq!(
        text,
        " backup · first@example.com (team) · 2d left · same account as default · ★ suggested: most room · checked 2m ago"
    );
}

#[cfg(unix)]
#[test]
fn weekly_past_pace_shows_tick_marks_and_keeps_column_width() {
    use crate::claude_accounts::limits::{Limits, Window};
    use crate::claude_accounts::profile_state::Roster;
    use std::collections::BTreeMap;

    let now = 1_800_000_000;
    let roster = Roster::unknown(&["paced".into(), "plain".into()]);
    let limits = BTreeMap::from([
        (
            "paced".into(),
            Limits {
                five_hour: Some(Window {
                    used: 0.20,
                    resets_at: None,
                }),
                seven_day: Some(Window {
                    used: 0.85,
                    resets_at: Some(now + 3 * 86_400),
                }),
                observed_at: now,
            },
        ),
        (
            "plain".into(),
            Limits {
                five_hour: Some(Window {
                    used: 0.20,
                    resets_at: None,
                }),
                seven_day: Some(Window {
                    used: 0.20,
                    resets_at: None,
                }),
                observed_at: now,
            },
        ),
    ]);
    let states = roster.states(&limits, now);
    let rows = vec![
        Row {
            name: "paced",
            saved: false,
            ignored: false,
            focused: false,
            state: Some(&states[0]),
            label: None,
        },
        Row {
            name: "plain",
            saved: false,
            ignored: false,
            focused: false,
            state: Some(&states[1]),
            label: None,
        },
    ];
    let columns = Columns::fit(&rows, 140);
    let paced = columns.line(&rows[0], UsageDisplay::Used);
    let plain = columns.line(&rows[1], UsageDisplay::Used);
    assert_eq!(paced.width(), plain.width());
    let buf = crate::tui::tests::draw(140, 3, |frame| {
        frame.render_widget(
            ratatui::widgets::Paragraph::new(vec![
                columns.header(UsageDisplay::Used),
                paced.clone(),
                plain.clone(),
            ]),
            frame.area(),
        );
    });
    let row_str = |y: u16| -> String {
        (0..buf.area.width)
            .map(|x| buf[(x, y)].symbol())
            .collect::<String>()
    };
    let paced_row = row_str(1);
    let plain_row = row_str(2);
    assert!(paced_row.contains("85% ! ▲ 3d0h"), "{paced_row}");
    let tick_x = (0..buf.area.width)
        .find(|&x| buf[(x, 1)].symbol() == "┃")
        .expect("pace tick missing");
    assert_eq!(buf[(tick_x, 1)].fg, WHITE);
    let bang_x = (0..buf.area.width)
        .find(|&x| buf[(x, 1)].symbol() == "!")
        .expect("! mark missing");
    assert_eq!(buf[(bang_x, 1)].fg, RED);
    let ahead_x = (0..buf.area.width)
        .find(|&x| buf[(x, 1)].symbol() == "▲")
        .expect("▲ mark missing");
    assert_eq!(buf[(ahead_x, 1)].fg, YELLOW);
    let col_of = |y: u16, needle: &str| -> usize {
        (0..buf.area.width as usize)
            .find(|&x| {
                let slice: String = (x..(x + needle.len()).min(buf.area.width as usize))
                    .map(|c| buf[(c as u16, y)].symbol())
                    .collect();
                slice == needle
            })
            .expect("column text missing")
    };
    assert_eq!(
        col_of(1, "near limit"),
        col_of(2, "available"),
        "columns shifted:\n{paced_row}\n{plain_row}"
    );

    let no_bars = Columns::fit(&rows, 60);
    assert!(!no_bars.bars);
    let paced_narrow = no_bars.line(&rows[0], UsageDisplay::Used);
    let plain_narrow = no_bars.line(&rows[1], UsageDisplay::Used);
    assert_eq!(paced_narrow.width(), plain_narrow.width());
    let narrow_text = paced_narrow.to_string();
    assert!(!narrow_text.contains('┃') && narrow_text.contains("85% ! ▲ 3d0h"));
}

#[test]
fn seen_comes_back_after_the_account_column_drops() {
    let state = ProfileState {
        email: Some("first@example.com".into()),
        plan: Some("team".into()),
        status: "limited 29m".into(),
        seen: Some("2m ago".into()),
        ..Default::default()
    };
    let rows = [Row {
        name: "default",
        saved: true,
        ignored: false,
        focused: false,
        state: Some(&state),
        label: None,
    }];
    let columns = Columns::fit(&rows, 68);
    assert!(columns.account == 0);
    assert!(
        columns
            .header(UsageDisplay::Used)
            .to_string()
            .contains("SEEN")
    );
    assert!(
        columns
            .line(&rows[0], UsageDisplay::Used)
            .to_string()
            .contains("2m ago")
    );
}

type Table = fn(&[Row<'_>], usize) -> Columns;

#[test]
fn no_column_leaves_as_the_table_widens() {
    let state = ProfileState {
        email: Some("first@example.com".into()),
        plan: Some("team".into()),
        login: Some(("2d left".into(), Tone::Warn)),
        status: "limited 29m".into(),
        seen: Some("2m ago".into()),
        same_as: Some("default".into()),
        ..Default::default()
    };
    let failed = RowLabel {
        text: "unknown · access disabled".into(),
        warning: false,
        seen_only: false,
    };
    let row = |label| Row {
        name: "a-long-profile-name",
        saved: true,
        ignored: false,
        focused: false,
        state: Some(&state),
        label,
    };
    let tables: [(Table, Option<&RowLabel>); 4] = [
        (Columns::fit, None),
        (Columns::chat, None),
        (Columns::fit, Some(&failed)),
        (Columns::chat, Some(&failed)),
    ];
    for (table, label) in tables {
        let rows = [row(label)];
        let shown = |width| {
            let columns: Columns = table(&rows, width);
            [
                columns.note > 0,
                columns.login > 0,
                columns.bars,
                columns.plan > 0,
                columns.account > 0,
                columns.window == WINDOW,
                columns.seen > 0,
            ]
        };
        for width in 30..180 {
            let (narrow, wide) = (shown(width), shown(width + 1));
            assert!(
                narrow
                    .iter()
                    .zip(wide)
                    .all(|(narrow, wide)| !narrow || wide),
                "{width}"
            );
        }
    }
}

#[test]
fn an_unavailable_row_takes_seen_before_any_other_column() {
    let state = ProfileState {
        email: Some("first@example.com".into()),
        plan: Some("team".into()),
        login: Some(("2d left".into(), Tone::Warn)),
        status: "unknown".into(),
        ..Default::default()
    };
    let failed = RowLabel {
        text: "unknown · access disabled".into(),
        warning: false,
        seen_only: false,
    };
    let rows = [Row {
        name: "default",
        saved: true,
        ignored: false,
        focused: false,
        state: Some(&state),
        label: Some(&failed),
    }];
    let columns = Columns::fit(&rows, 118);
    assert!(columns.seen == 0);
    assert!(columns.login > 0 && columns.bars && columns.plan > 0);
    assert!(
        columns
            .line(&rows[0], UsageDisplay::Used)
            .to_string()
            .contains("unknown · access disabled")
    );
}

#[test]
fn a_table_without_seen_marks_a_proxy_reading_in_status() {
    let state = |status: &str| ProfileState {
        email: Some("first@example.com".into()),
        status: status.into(),
        seen: Some("3m ago".into()),
        ..Default::default()
    };
    let states = [state("available"), state("limited 29m")];
    let label = RowLabel {
        text: "proxy 3m".into(),
        warning: false,
        seen_only: true,
    };
    let rows = states.each_ref().map(|state| Row {
        name: "default",
        saved: true,
        ignored: false,
        focused: false,
        state: Some(state),
        label: Some(&label),
    });
    let columns = Columns::fit(&rows, 60);
    assert!(columns.drops_seen());
    let line = |row| columns.line(row, UsageDisplay::Used).to_string();
    assert!(line(&rows[0]).contains("proxy 3m"));
    assert!(line(&rows[1]).contains("limited 29m"));
}
