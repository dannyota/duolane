use super::{DIM, DIM_WHITE, GREEN, PURPLE, RED, SELECTED_BG, TEAL, WHITE, YELLOW, cells};
use crate::claude_accounts::profile_state::{ProfileState, Tone, WindowView};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};

const BAR: usize = 6;
const BAR_SLOT: usize = BAR + 1;
const WINDOW: usize = 15;

pub(super) struct Row<'a> {
    pub(super) name: &'a str,
    pub(super) saved: bool,
    pub(super) focused: bool,
    pub(super) state: Option<&'a ProfileState>,
    pub(super) label: Option<&'a RowLabel>,
}

#[derive(Clone, Debug)]
pub(super) struct RowLabel {
    pub(super) text: String,
    pub(super) warning: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Columns {
    name: usize,
    account: usize,
    plan: usize,
    bars: bool,
    login: usize,
    status: usize,
    seen: usize,
    note: usize,
}

fn tone(tone: Tone) -> Color {
    match tone {
        Tone::Good => GREEN,
        Tone::Warn => YELLOW,
        Tone::Bad => RED,
        Tone::Dim => DIM,
    }
}

fn account(state: Option<&ProfileState>) -> String {
    match state {
        Some(state) => match (&state.email, &state.login) {
            (Some(email), _) => email.clone(),
            (None, Some((login, _))) => login.clone(),
            (None, None) => "-".into(),
        },
        None => "-".into(),
    }
}

fn login(state: Option<&ProfileState>) -> (String, Tone) {
    match state.and_then(|state| state.login.as_ref()) {
        Some((text, tone)) if state.is_some_and(|state| state.email.is_some()) => {
            (text.trim_end_matches(" left").to_owned(), *tone)
        }
        _ => ("-".into(), Tone::Dim),
    }
}

fn seen(state: Option<&ProfileState>) -> (String, bool) {
    match state.and_then(|state| state.seen.as_ref().map(|seen| (seen, state.stale))) {
        Some((seen, true)) => (format!("stale {}", seen.trim_end_matches(" ago")), true),
        Some((seen, false)) => (seen.clone(), false),
        None => ("-".into(), false),
    }
}

fn note(state: Option<&ProfileState>) -> String {
    state
        .and_then(|state| state.same_as.as_ref())
        .map(|other| format!("same as {other}"))
        .unwrap_or_default()
}

fn longest<'a>(rows: &'a [Row<'a>], title: &str, text: impl Fn(&'a Row<'a>) -> String) -> usize {
    rows.iter()
        .map(|row| cells::display_width(&text(row)))
        .chain([title.len()])
        .max()
        .unwrap_or(0)
}

impl Columns {
    fn window_width(&self) -> usize {
        if self.bars {
            WINDOW + BAR_SLOT + 1
        } else {
            WINDOW
        }
    }

    fn width(&self) -> usize {
        let window = self.window_width();
        3 + self.name
            + [
                self.account,
                self.plan,
                window,
                window,
                self.login,
                self.status,
                self.seen,
                self.note,
            ]
            .into_iter()
            .filter(|width| *width > 0)
            .map(|width| width + 2)
            .sum::<usize>()
    }

    pub(super) fn fit(rows: &[Row<'_>], width: usize) -> Self {
        let mut columns = Self {
            name: longest(rows, "PROFILE", |row| row.name.to_owned()).min(20),
            account: longest(rows, "ACCOUNT", |row| account(row.state)),
            plan: longest(rows, "PLAN", |row| {
                row.state
                    .and_then(|state| state.plan.clone())
                    .unwrap_or_default()
            }),
            bars: true,
            login: longest(rows, "LOGIN", |row| login(row.state).0),
            status: longest(rows, "STATUS", |row| {
                row.label.as_ref().map_or_else(
                    || {
                        row.state
                            .map(|state| state.status.clone())
                            .unwrap_or_default()
                    },
                    |label| label.text.clone(),
                )
            }),
            seen: longest(rows, "SEEN", |row| {
                row.label
                    .map_or_else(|| seen(row.state).0, |label| label.text.clone())
            }),
            note: longest(rows, "", |row| note(row.state)),
        };
        let steps: [fn(&mut Self, usize); 8] = [
            |c, _| c.note = 0,
            |c, over| c.account = c.account.saturating_sub(over).max(16.min(c.account)),
            |c, _| c.seen = 0,
            |c, _| c.login = 0,
            |c, _| c.bars = false,
            |c, _| c.plan = 0,
            |c, _| c.account = 0,
            |c, over| c.name = c.name.saturating_sub(over).max(8.min(c.name)),
        ];
        for step in steps {
            let over = columns.width().saturating_sub(width);
            if over == 0 {
                break;
            }
            step(&mut columns, over);
        }
        columns
    }

    fn cell(spans: &mut Vec<Span<'static>>, text: &str, width: usize, style: Style) {
        if width == 0 {
            return;
        }
        let text = cells::ellipsize(text, width);
        let pad = width.saturating_sub(cells::display_width(&text));
        spans.push(Span::styled(format!("  {text}{}", " ".repeat(pad)), style));
    }

    fn window(
        &self,
        spans: &mut Vec<Span<'static>>,
        view: Option<&WindowView>,
        length_secs: u64,
        base: Style,
        empty: &str,
        display: super::usage_limits::display::UsageDisplay,
    ) {
        let Some(view) = view else {
            return Self::cell(spans, empty, self.window_width(), base.fg(DIM));
        };
        let pace = view.reset_in.and_then(|remaining| {
            super::usage_limits::pace::PaceWindow::from_remaining(length_secs, remaining)
        });
        let used = view.percent.min(100) as f64;
        let color = super::usage_limits::bar_color(used, PURPLE);
        let rendered = super::usage_limits::pace::pace_bar(
            used,
            display,
            if self.bars { BAR } else { 0 },
            pace,
        );
        spans.push(Span::styled("  ", base));
        if self.bars {
            spans.extend(rendered.bar_spans(base, color));
            spans.push(Span::styled(
                if rendered.has_tick() { " " } else { "  " },
                base,
            ));
        }
        spans.push(Span::styled(
            format!("{:>4}", format!("{}%", display.shown(view.percent))),
            base,
        ));
        let marks = rendered.mark_spans(base, color);
        let marks_width: usize = marks
            .iter()
            .map(|span| cells::display_width(&span.content))
            .sum();
        spans.extend(marks);
        let reset = view.reset.as_deref().unwrap_or("");
        let tail = if reset.is_empty() {
            " ".repeat(WINDOW.saturating_sub(4 + marks_width))
        } else {
            let used_width = 4 + marks_width + 1 + cells::display_width(reset);
            format!(" {reset}{}", " ".repeat(WINDOW.saturating_sub(used_width)))
        };
        spans.push(Span::styled(tail, base));
    }

    pub(super) fn header(
        &self,
        display: super::usage_limits::display::UsageDisplay,
    ) -> Line<'static> {
        let style = Style::default().fg(DIM);
        let mut spans = vec![Span::styled(
            format!(
                "   {}",
                cells::ellipsize(
                    &format!("{:<width$}", "PROFILE", width = self.name),
                    self.name
                )
            ),
            style,
        )];
        let window = self.window_width();
        for (title, width) in [
            ("ACCOUNT", self.account),
            ("PLAN", self.plan),
            (&*format!("5H{}", display.header_suffix()), window),
            (&*format!("WEEK{}", display.header_suffix()), window),
            ("LOGIN", self.login),
            ("STATUS", self.status),
            ("SEEN", self.seen),
        ] {
            Self::cell(&mut spans, title, width, style);
        }
        Line::from(spans)
    }

    pub(super) fn line(
        &self,
        row: &Row<'_>,
        display: super::usage_limits::display::UsageDisplay,
    ) -> Line<'static> {
        let base = if row.focused {
            Style::default().bg(SELECTED_BG)
        } else {
            Style::default()
        };
        let text = if row.focused {
            base.fg(WHITE).add_modifier(Modifier::BOLD)
        } else {
            base.fg(DIM_WHITE)
        };
        let state = row.state;
        let name = cells::ellipsize(row.name, self.name);
        let pad = self.name.saturating_sub(cells::display_width(&name));
        let mut spans = vec![
            Span::styled(if row.saved { "●" } else { " " }, base.fg(GREEN)),
            Span::styled(
                if state.is_some_and(|state| state.suggested) {
                    "★"
                } else {
                    " "
                },
                base.fg(TEAL),
            ),
            Span::styled(format!(" {name}{}", " ".repeat(pad)), text),
        ];
        Self::cell(&mut spans, &account(state), self.account, text);
        Self::cell(
            &mut spans,
            state.and_then(|state| state.plan.as_deref()).unwrap_or("-"),
            self.plan,
            text,
        );
        let unchecked = row.label.is_none()
            && state.is_some_and(|state| {
                state.seen.is_none() && state.five_hour.is_none() && state.seven_day.is_none()
            });
        let first = if unchecked { "not checked" } else { "-" };
        let five = state.and_then(|s| s.five_hour.as_ref());
        self.window(
            &mut spans,
            five,
            super::usage_limits::pace::FIVE_HOUR_SECONDS,
            text,
            first,
            display,
        );
        let week = state.and_then(|s| s.seven_day.as_ref());
        self.window(
            &mut spans,
            week,
            super::usage_limits::pace::SEVEN_DAY_SECONDS,
            text,
            "-",
            display,
        );
        let (login, login_tone) = login(state);
        Self::cell(
            &mut spans,
            &login,
            self.login,
            if login_tone == Tone::Dim {
                text
            } else {
                base.fg(tone(login_tone))
            },
        );
        let fallback = row.label.filter(|_| self.seen == 0);
        let status = fallback.map_or_else(
            || state.map_or("unknown", |state| state.status.as_str()),
            |label| label.text.as_str(),
        );
        Self::cell(
            &mut spans,
            status,
            self.status,
            base.fg(fallback.map_or_else(
                || tone(state.map_or(Tone::Dim, |state| state.status_tone)),
                |label| if label.warning { YELLOW } else { DIM },
            )),
        );
        let (seen, stale) = row
            .label
            .map_or_else(|| seen(state), |label| (label.text.clone(), label.warning));
        Self::cell(
            &mut spans,
            &seen,
            self.seen,
            base.fg(if stale { YELLOW } else { DIM }),
        );
        Self::cell(&mut spans, &note(state), self.note, base.fg(YELLOW));
        Line::from(spans)
    }
}

pub(super) fn summary(row: &Row<'_>, checked: &str) -> Line<'static> {
    let dim = Style::default().fg(DIM_WHITE);
    let mut spans = vec![Span::styled(format!(" {}", row.name), dim)];
    if let Some(state) = row.state {
        if let Some(account) = &state.account {
            spans.push(Span::styled(format!(" · {account}"), dim));
        }
        if let Some((login, login_tone)) = &state.login {
            spans.push(Span::styled(
                format!(" · {login}"),
                if *login_tone == Tone::Dim {
                    dim
                } else {
                    Style::default().fg(tone(*login_tone))
                },
            ));
        }
        if let Some(other) = &state.same_as {
            spans.push(Span::styled(
                format!(" · same account as {other}"),
                Style::default().fg(YELLOW),
            ));
        }
        if state.suggested {
            spans.push(Span::styled(
                " · ★ suggested: most room",
                Style::default().fg(TEAL),
            ));
        }
    }
    spans.push(Span::styled(
        format!(" · {checked}"),
        Style::default().fg(DIM),
    ));
    Line::from(spans)
}

#[cfg(test)]
mod tests {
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
                focused: false,
                state: Some(state),
                label: None,
            },
            Row {
                name: "new",
                saved: false,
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
        };
        let row = |label| Row {
            name: "unread",
            saved: false,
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
                focused: false,
                state: Some(&base),
                label: None,
            },
            Row {
                name: "high",
                saved: false,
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
                focused: false,
                state: Some(&states[0]),
                label: None,
            },
            Row {
                name: "plain",
                saved: false,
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
}
