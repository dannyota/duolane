use super::Accounts;
use crate::claude_accounts::profile_state::{
    ProfileState, Tone, fullest, is_candidate, is_target, signed_out,
};
use std::borrow::Cow;

#[derive(Clone, Copy)]
pub(super) enum StatusPolicy {
    Clear,
    ConsumeUnread,
    PreserveUnread,
}

#[cfg(test)]
pub(super) type RosterResult = anyhow::Result<(
    Vec<String>,
    std::collections::BTreeMap<String, String>,
    String,
    bool,
)>;

#[cfg(test)]
pub(super) enum TestRoster {
    Disk,
    InMemory,
    Custom(Box<dyn FnMut() -> RosterResult>),
}

pub(in crate::tui) struct Chip {
    pub(in crate::tui) name: String,
    pub(in crate::tui) window: Option<(Cow<'static, str>, u64)>,
    pub(in crate::tui) mark: Option<String>,
    pub(in crate::tui) tone: Tone,
}

fn now(time: std::time::SystemTime) -> u64 {
    time.duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

pub(super) fn target(
    names: &[String],
    states: &[ProfileState],
    saved: &str,
    after: Option<&str>,
) -> Option<usize> {
    next(names, states, saved, after, |index| {
        is_target(names, states, saved, index)
    })
}

pub(super) fn in_place_target(
    names: &[String],
    states: &[ProfileState],
    launch: &str,
    after: Option<&str>,
) -> Option<usize> {
    if target(names, states, launch, None).is_some() {
        return target(names, states, launch, after);
    }
    let start = names.iter().position(|name| name == launch).unwrap_or(0);
    let mut rest: Vec<usize> = (1..=names.len())
        .map(|step| (start + step) % names.len())
        .filter(|&index| is_candidate(names, states, launch, &names[index]))
        .filter(|&index| {
            states
                .get(index)
                .is_none_or(|state| state.status_tone != Tone::Bad)
        })
        .collect();
    rest.sort_by_key(|&index| states.get(index).and_then(fullest).map(|(_, full)| full));
    let at = rest
        .iter()
        .position(|&index| Some(names[index].as_str()) == after);
    rest.get(at.map_or(0, |at| (at + 1) % rest.len())).copied()
}

#[cfg(unix)]
pub(super) fn no_in_place_target(
    names: &[String],
    states: &[ProfileState],
    launch: &str,
    usage: bool,
) -> (&'static str, Option<usize>) {
    let limited = names.iter().enumerate().any(|(index, name)| {
        is_candidate(names, states, launch, name)
            && states
                .get(index)
                .is_some_and(|state| state.status_tone == Tone::Bad)
    });
    let out = names
        .iter()
        .zip(states)
        .position(|(name, state)| name != launch && signed_out(state))
        .filter(|_| !limited);
    let text = match (limited, out.is_some(), usage) {
        (true, _, false) => "Other profiles are at their limit; press u for Usage",
        (true, _, true) => "Other profiles are at their limit; press r to refresh",
        (false, true, false) => "Other profiles need sign-in; press u, then l",
        (false, true, true) => "Other profiles need sign-in; press l on one",
        (false, false, false) => "No other account configured; press u, then a to add one",
        (false, false, true) => "No other account configured; press a to add one",
    };
    (text, out)
}

fn next(
    names: &[String],
    states: &[ProfileState],
    saved: &str,
    after: Option<&str>,
    candidate: impl Fn(usize) -> bool,
) -> Option<usize> {
    let position = |name: &str| names.iter().position(|candidate| candidate == name);
    let saved_index = position(saved);
    if after.is_none()
        && let Some(index) = states.iter().position(|state| state.suggested)
        && candidate(index)
    {
        return Some(index);
    }
    let start = after.and_then(position).or(saved_index).unwrap_or(0);
    (1..=names.len())
        .map(|step| (start + step) % names.len())
        .find(|index| candidate(*index) && Some(names[*index].as_str()) != after)
}

pub(super) fn detail(
    state: Option<&ProfileState>,
    display: crate::tui::usage_limits::display::UsageDisplay,
    mark: Option<&str>,
    width: usize,
) -> Option<String> {
    use crate::tui::cells::{display_width, ellipsize};
    const SHORTEST_ACCOUNT: usize = 8;
    let state = state?;
    let window = |label: &str, view: &Option<crate::claude_accounts::profile_state::WindowView>| {
        view.as_ref().map(|view| {
            let (shown, word) = (display.shown(view.percent), display.word());
            (view.percent, format!("{label} {shown}% {word}"))
        })
    };
    let windows: Vec<(u64, String)> = [
        window("5h", &state.five_hour),
        window("week", &state.seven_day),
    ]
    .into_iter()
    .flatten()
    .collect();
    let account = state.account.as_deref();
    if account.is_none() && windows.is_empty() {
        return None;
    }
    let bare = account.map(|account| {
        let plan = state.plan.as_ref().map(|plan| format!(" ({plan})"));
        let stripped = plan.and_then(|plan| account.strip_suffix(plan.as_str()));
        stripped.unwrap_or(account)
    });
    let both: Vec<&str> = windows.iter().map(|(_, text)| text.as_str()).collect();
    let fuller = windows.iter().max_by_key(|(percent, _)| *percent);
    let fuller: Vec<&str> = fuller.iter().map(|(_, text)| text.as_str()).collect();
    let join = |account: Option<&str>, windows: &[&str]| {
        let parts = account.into_iter().chain(windows.iter().copied());
        parts.chain(mark).collect::<Vec<_>>().join(" · ")
    };
    let fits = |text: &String| display_width(text) <= width;
    let shortened = |windows: &[&str], shortest: usize| {
        let rest = join(None, windows);
        let taken = display_width(&rest) + if rest.is_empty() { 0 } else { 3 };
        let room = width.checked_sub(taken).filter(|room| *room >= shortest)?;
        Some(join(Some(&ellipsize(bare?, room)), windows))
    };
    [join(account, &both), join(bare, &both), join(bare, &fuller)]
        .into_iter()
        .find(fits)
        .or_else(|| shortened(&fuller, SHORTEST_ACCOUNT))
        .or_else(|| shortened(&[], 1))
        .or_else(|| mark.map(str::to_owned).filter(fits))
        .or_else(|| bare.map(str::to_owned))
}

const CONFIRMATION_WIDTH: u16 = 60;

pub(super) fn confirmation_area(
    area: ratatui::layout::Rect,
    required_height: u16,
) -> ratatui::layout::Rect {
    sized_area(area, CONFIRMATION_WIDTH, required_height)
}

fn sized_area(
    area: ratatui::layout::Rect,
    width: u16,
    required_height: u16,
) -> ratatui::layout::Rect {
    let width = width.min(area.width);
    let height = required_height.min(area.height);
    ratatui::layout::Rect::new(
        area.x + area.width.saturating_sub(width) / 2,
        area.y + area.height.saturating_sub(height) / 2,
        width,
        height,
    )
}

pub(super) fn draw_confirmation(
    frame: &mut ratatui::Frame<'_>,
    popup: ratatui::layout::Rect,
    title: Option<&'static str>,
    lines: Vec<ratatui::text::Line<'_>>,
) {
    use ratatui::layout::Alignment;
    use ratatui::style::Style;
    use ratatui::widgets::{Block, BorderType, Borders, Clear, Paragraph};
    let key = Style::default().fg(crate::tui::TEAL);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(key)
        .style(Style::default().bg(crate::tui::BG));
    let block = match title {
        Some(title) => block.title(ratatui::text::Span::styled(title, key)),
        None => block,
    };
    frame.render_widget(Clear, popup);
    frame.render_widget(
        Paragraph::new(lines)
            .alignment(Alignment::Center)
            .block(block),
        popup,
    );
}

impl Accounts {
    pub(in crate::tui) fn chip(&self) -> Option<Chip> {
        if !self.local || self.overridden {
            return None;
        }
        let index = self.names.iter().position(|name| *name == self.selected)?;
        let states = self.current_states();
        let state = states.get(index);
        let window = state.and_then(fullest);
        let mark = window
            .as_ref()
            .and_then(|_| self.proxy_mark(&self.selected, self.clock_now()));
        Some(Chip {
            name: self.selected.clone(),
            window,
            mark,
            tone: state.map_or(Tone::Dim, |state| {
                if signed_out(state) {
                    Tone::Bad
                } else {
                    state.status_tone
                }
            }),
        })
    }

    #[cfg(unix)]
    pub(super) fn refuse_without_target(
        &mut self,
        origin: super::SwitchOrigin,
        states: &[ProfileState],
        launch: &str,
    ) {
        let usage = matches!(origin, super::SwitchOrigin::Usage);
        let (text, out) = no_in_place_target(&self.names, states, launch, usage);
        match out {
            Some(index) => self.focus = index,
            None => self.focus_claude(),
        }
        self.report_switch_refusal(origin, Tone::Warn, text);
    }

    #[cfg(test)]
    pub(super) fn take_test_roster(&mut self) -> Option<RosterResult> {
        match &mut self.test_roster {
            TestRoster::Disk => None,
            TestRoster::InMemory => Some(Ok((
                self.names.clone(),
                self.identities.clone(),
                self.selected.clone(),
                self.overridden,
            ))),
            TestRoster::Custom(load) => Some(load()),
        }
    }

    pub(in crate::tui) fn render_confirmation(
        &mut self,
        frame: &mut ratatui::Frame<'_>,
        area: ratatui::layout::Rect,
    ) {
        use ratatui::{
            style::{Modifier, Style},
            text::{Line, Span},
        };
        self.confirmation_visible = false;
        let Some((name, ..)) = &self.pending else {
            return;
        };
        let switching = self
            .session_switch
            .in_place
            .as_ref()
            .map(|value| (value.label.clone(), value.session.clone()));
        let base_height = 5 + u16::from(switching.is_some());
        let widest = usize::from(area.width.saturating_sub(2));
        let detail = self
            .pending_detail(widest)
            .filter(|_| area.height > base_height);
        let required_height = base_height + u16::from(detail.is_some());
        let needed = detail
            .as_deref()
            .map_or(0, crate::tui::cells::display_width);
        let width = u16::try_from(needed + 2).unwrap_or(u16::MAX);
        let popup = sized_area(area, width.max(CONFIRMATION_WIDTH), required_height);
        let inner = usize::from(popup.width.saturating_sub(2));
        let min_inner = match &switching {
            Some((_, session)) => name.len().max(session.len()).max(22),
            None => name.len().max(22),
        };
        self.confirmation_visible =
            name.is_ascii() && inner >= min_inner && popup.height >= required_height;
        let dim = Style::default().fg(crate::tui::DIM_WHITE);
        let key = Style::default().fg(crate::tui::TEAL);
        let (question, title, verb, session_line) = match switching {
            Some((label, session)) => (
                format!("Resume {label} under"),
                " Switch session ",
                " switch  ",
                Some(session),
            ),
            None => (
                "Select profile?".to_owned(),
                " Next launch ",
                " save  ",
                None,
            ),
        };
        let mut lines = vec![
            Line::from(Span::styled(
                crate::tui::cells::ellipsize(&question, inner),
                Style::default()
                    .fg(crate::tui::WHITE)
                    .add_modifier(Modifier::BOLD),
            )),
            Line::from(Span::styled(
                name.clone(),
                Style::default()
                    .fg(crate::tui::TEAL)
                    .add_modifier(Modifier::BOLD),
            )),
        ];
        if let Some(session) = session_line {
            lines.push(Line::from(Span::styled(
                crate::tui::cells::ellipsize(&session, inner),
                dim,
            )));
        }
        if let Some(detail) = detail {
            lines.push(Line::from(Span::styled(
                crate::tui::cells::ellipsize(&detail, inner),
                dim,
            )));
        }
        let is_switch = self.session_switch.in_place.is_some();
        lines.push(Line::from(vec![
            Span::styled("Enter", key),
            Span::styled(verb, dim),
            Span::styled("Esc", key),
            Span::styled(if is_switch { " cancel  " } else { " cancel" }, dim),
        ]));
        if is_switch && let Some(line) = lines.last_mut() {
            line.spans.push(Span::styled("n", key));
            line.spans.push(Span::styled(" next", dim));
        }
        draw_confirmation(frame, popup, Some(title), lines);
    }

    pub(super) fn pending_detail(&self, width: usize) -> Option<String> {
        let (name, ..) = self.pending.as_ref()?;
        let index = self.names.iter().position(|candidate| candidate == name)?;
        let time = self.clock_now();
        #[cfg(unix)]
        let states = self
            .details
            .roster(&self.names, &self.identities)
            .verified_states(&self.usage_limits(time), now(time));
        #[cfg(not(unix))]
        let states = self
            .details
            .roster(&self.names, &self.identities)
            .states(&self.usage_limits(time), now(time));
        let state = states.get(index);
        let mark = state
            .filter(|state| fullest(state).is_some())
            .and_then(|_| self.proxy_mark(name, time));
        detail(state, self.display, mark.as_deref(), width)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names() -> Vec<String> {
        ["default", "backup", "old", "team", "work"]
            .map(String::from)
            .to_vec()
    }

    fn states() -> Vec<ProfileState> {
        let mut states = vec![ProfileState::default(); 5];
        states[2].login = Some(("not signed in".into(), Tone::Bad));
        states[3].same_as = Some("default".into());
        states[4].suggested = true;
        states
    }

    #[test]
    fn first_press_takes_the_suggested_profile() {
        assert_eq!(target(&names(), &states(), "default", None), Some(4));
    }

    #[test]
    fn without_a_suggestion_the_next_profile_in_order_wins() {
        let mut states = states();
        states[4].suggested = false;
        assert_eq!(target(&names(), &states, "default", None), Some(1));
        assert_eq!(target(&names(), &states, "work", None), Some(0));
    }

    #[test]
    fn repeat_press_cycles_and_skips_saved_same_account_and_signed_out() {
        let (names, states) = (names(), states());
        assert_eq!(target(&names, &states, "default", Some("work")), Some(1));
        assert_eq!(target(&names, &states, "default", Some("backup")), Some(4));
    }

    #[test]
    fn a_lone_candidate_does_not_cycle_to_itself_and_no_candidate_is_none() {
        let names: Vec<String> = ["default", "team"].map(String::from).to_vec();
        let mut states = vec![ProfileState::default(); 2];
        assert_eq!(target(&names, &states, "default", None), Some(1));
        assert_eq!(target(&names, &states, "default", Some("team")), None);
        states[1].same_as = Some("default".into());
        assert_eq!(target(&names, &states, "default", None), None);
        assert_eq!(target(&names[..1], &states[..1], "default", None), None);
    }

    #[cfg(unix)]
    #[test]
    fn stale_usage_does_not_offer_the_saved_account() {
        let names = vec!["default".into(), "copy".into(), "other".into()];
        let roster = crate::claude_accounts::profile_state::Roster::from_status(&[
            ("default", r#"{"loggedIn":true,"email":"a","orgId":"org"}"#),
            ("copy", r#"{"loggedIn":true,"email":"a","orgId":"org"}"#),
            ("other", r#"{"loggedIn":true,"email":"b","orgId":"org"}"#),
        ]);
        let states = roster.verified_states(&Default::default(), 100);
        assert_eq!(target(&names, &states, "default", None), Some(2));
        assert_eq!(target(&names, &states, "default", Some("other")), None);
    }

    #[test]
    fn a_login_that_cannot_serve_leaves_room_and_every_window_counts() {
        use crate::claude_accounts::profile_state::{WindowView, has_room};
        let five = |percent| {
            Some(WindowView {
                percent,
                reset: None,
                reset_in: None,
            })
        };
        let state = |percent, extra, status_tone| ProfileState {
            five_hour: five(percent),
            extra,
            status_tone,
            ..Default::default()
        };
        let candidate = state(85, None, Tone::Warn);
        assert!(!has_room(&candidate, Some(&state(80, None, Tone::Warn))));
        assert!(has_room(&candidate, Some(&state(80, None, Tone::Bad))));
        let other = state(10, Some((120, 95)), Tone::Warn);
        assert!(!has_room(&other, Some(&state(50, None, Tone::Good))));
        let shown = fullest(&other).map(|(label, percent)| (label.into_owned(), percent));
        assert_eq!(shown, Some(("120m".to_owned(), 95)));
    }

    #[test]
    fn detail_names_the_account_and_both_windows() {
        use crate::claude_accounts::profile_state::WindowView;
        use crate::tui::usage_limits::display::UsageDisplay;
        let state = ProfileState {
            account: Some("work@example.com (max)".into()),
            five_hour: Some(WindowView {
                percent: 23,
                reset: None,
                reset_in: None,
            }),
            seven_day: Some(WindowView {
                percent: 41,
                reset: None,
                reset_in: None,
            }),
            ..Default::default()
        };
        assert_eq!(
            detail(Some(&state), UsageDisplay::Used, None, 60).as_deref(),
            Some("work@example.com (max) · 5h 23% used · week 41% used")
        );
        assert_eq!(
            detail(Some(&state), UsageDisplay::Left, None, 60).as_deref(),
            Some("work@example.com (max) · 5h 77% left · week 59% left")
        );
        assert_eq!(
            detail(Some(&ProfileState::default()), UsageDisplay::Used, None, 60),
            None
        );
    }

    #[test]
    fn a_narrow_confirmation_drops_parts_but_never_clips_the_mark() {
        let view = |percent| crate::claude_accounts::profile_state::WindowView {
            percent,
            reset: None,
            reset_in: None,
        };
        let state = ProfileState {
            account: Some("someone@example.com (team)".into()),
            plan: Some("team".into()),
            five_hour: Some(view(40)),
            seven_day: Some(view(90)),
            ..Default::default()
        };
        let display = crate::tui::usage_limits::display::UsageDisplay::Used;
        for (width, expected) in [
            (
                80,
                "someone@example.com (team) · 5h 40% used · week 90% used · proxy 5m",
            ),
            (
                60,
                "someone@example.com · 5h 40% used · week 90% used · proxy 5m",
            ),
            (50, "someone@example.com · week 90% used · proxy 5m"),
            (40, "someone@exam… · week 90% used · proxy 5m"),
            (30, "someone@example.com · proxy 5m"),
            (20, "someone@… · proxy 5m"),
            (9, "proxy 5m"),
            (5, "someone@example.com"),
        ] {
            let shown = detail(Some(&state), display, Some("proxy 5m"), width);
            assert_eq!(shown.as_deref(), Some(expected), "{width}");
        }
    }
}
