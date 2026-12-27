use super::{DIM, DIM_WHITE, GREEN, PURPLE, RED, SELECTED_BG, TEAL, WHITE, YELLOW, cells};
use crate::claude_accounts::profile_state::{ProfileState, Tone, WindowView};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};

const BAR: usize = 6;
const BAR_SLOT: usize = BAR + 1;
const WINDOW: usize = 15;
const BARE_WINDOW: usize = 9;
const UNCHECKED: &str = "not checked";

pub(super) struct Row<'a> {
    pub(super) name: &'a str,
    pub(super) saved: bool,
    pub(super) ignored: bool,
    pub(super) focused: bool,
    pub(super) state: Option<&'a ProfileState>,
    pub(super) label: Option<&'a RowLabel>,
}

#[derive(Clone, Debug)]
pub(super) struct RowLabel {
    pub(super) text: String,
    pub(super) warning: bool,
    pub(super) seen_only: bool,
}

fn status_label<'a>(row: &Row<'a>) -> Option<&'a RowLabel> {
    row.label
        .filter(|label| !label.seen_only || !status(row).starts_with("limited"))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Columns {
    name: usize,
    account: usize,
    plan: usize,
    bars: bool,
    login: usize,
    status: usize,
    labelled: usize,
    seen: usize,
    note: usize,
    window: usize,
    title: &'static str,
    lane: Color,
}

fn unchecked(row: &Row<'_>) -> bool {
    row.label.is_none()
        && row.state.is_some_and(|state| {
            state.seen.is_none() && state.five_hour.is_none() && state.seven_day.is_none()
        })
}

fn unavailable(row: &Row<'_>) -> bool {
    row.label
        .is_some_and(|label| label.text.starts_with("unknown · "))
}

fn status(row: &Row<'_>) -> String {
    row.state
        .map(|state| state.status.clone())
        .unwrap_or_default()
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
            self.window + BAR_SLOT + 1
        } else {
            self.window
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
            status: longest(rows, "STATUS", |row| status(row)),
            labelled: longest(rows, "STATUS", |row| {
                status_label(row).map_or_else(|| status(row), |label| label.text.clone())
            }),
            seen: longest(rows, "SEEN", |row| {
                row.label
                    .map_or_else(|| seen(row.state).0, |label| label.text.clone())
            }),
            note: longest(rows, "", |row| note(row.state)),
            window: WINDOW,
            title: "PROFILE",
            lane: PURPLE,
        };
        let marked = rows
            .iter()
            .any(|row| row.label.is_some_and(|label| label.seen_only));
        if rows.iter().any(unavailable) && !marked {
            columns.drop_seen(width);
        }
        columns.give_way(width);
        columns.drop_seen(width);
        columns.shrink_name(width);
        columns
    }

    pub(super) fn chat(rows: &[Row<'_>], width: usize) -> Self {
        let mut columns = Self::fit(rows, usize::MAX);
        columns.title = "NAME";
        columns.lane = TEAL;
        columns.name = longest(rows, columns.title, |row| row.name.to_owned()).min(20);
        (columns.plan, columns.login) = (0, 0);
        columns.give_way(width);
        columns.drop_seen(width);
        columns.shrink_name(width);
        if columns.width() > width {
            columns.window = BARE_WINDOW;
            let name = columns.name;
            columns.name = longest(rows, columns.title, |row| row.name.to_owned())
                .min(20)
                .min(name + width.saturating_sub(columns.width()))
                .max(name);
            if rows.iter().any(unchecked) {
                let wide = Self {
                    window: UNCHECKED.len(),
                    ..columns
                };
                if wide.width() <= width {
                    columns = wide;
                }
            }
        }
        columns
    }

    pub(super) fn drops_resets(&self) -> bool {
        self.window != WINDOW
    }

    pub(super) fn drops_seen(&self) -> bool {
        self.seen == 0
    }

    fn give_way(&mut self, width: usize) {
        let steps: [fn(&mut Self, usize); 6] = [
            |c, _| c.note = 0,
            |c, over| c.account = c.account.saturating_sub(over).max(16.min(c.account)),
            |c, _| c.login = 0,
            |c, _| c.bars = false,
            |c, _| c.plan = 0,
            |c, _| c.account = 0,
        ];
        for step in steps {
            let over = self.width().saturating_sub(width);
            if over == 0 {
                break;
            }
            step(self, over);
        }
    }

    fn drop_seen(&mut self, width: usize) {
        if self.width() > width {
            self.seen = 0;
            self.status = self.labelled;
        }
    }

    fn shrink_name(&mut self, width: usize) {
        let over = self.width().saturating_sub(width);
        self.name = self.name.saturating_sub(over).max(8.min(self.name));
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
        let color = super::usage_limits::bar_color(used, self.lane);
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
        let reset = view
            .reset
            .as_deref()
            .filter(|_| self.window == WINDOW)
            .unwrap_or("");
        let tail = if reset.is_empty() {
            " ".repeat(self.window.saturating_sub(4 + marks_width))
        } else {
            let used_width = 4 + marks_width + 1 + cells::display_width(reset);
            format!(
                " {reset}{}",
                " ".repeat(self.window.saturating_sub(used_width))
            )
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
                    &format!("{:<width$}", self.title, width = self.name),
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
            Span::styled(
                match (row.saved, row.ignored) {
                    (true, _) => "●",
                    (false, true) => "○",
                    (false, false) => " ",
                },
                base.fg(if row.ignored { DIM } else { GREEN }),
            ),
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
        let first = if unchecked(row) { UNCHECKED } else { "-" };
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
        let fallback = status_label(row).filter(|_| self.seen == 0);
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
#[path = "profile_table_tests.rs"]
mod tests;
