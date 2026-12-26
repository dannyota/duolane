use super::Accounts;
use crate::claude_accounts::profile_state::{
    NEAR_LIMIT_PERCENT, NO_LIMITS_STATUS, ProfileState, Tone, suggestion_key,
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
    pub(in crate::tui) tone: Tone,
}

pub(super) fn fullest(state: &ProfileState) -> Option<(Cow<'static, str>, u64)> {
    let extra = state
        .extra
        .map(|(minutes, percent)| (Cow::from(format!("{minutes}m")), percent));
    let named = [
        ("5h", state.five_hour.as_ref()),
        ("week", state.seven_day.as_ref()),
    ]
    .into_iter()
    .filter_map(|(label, view)| view.map(|view| (Cow::from(label), view.percent)));
    extra
        .into_iter()
        .chain(named)
        .max_by_key(|(_, percent)| *percent)
}

fn now(time: std::time::SystemTime) -> u64 {
    time.duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn signed_out(state: &ProfileState) -> bool {
    state
        .login
        .as_ref()
        .is_some_and(|(_, tone)| *tone == Tone::Bad)
}

pub(super) fn is_candidate(
    names: &[String],
    states: &[ProfileState],
    current: &str,
    candidate_name: &str,
) -> bool {
    if candidate_name == current {
        return false;
    }
    let position = |name: &str| names.iter().position(|candidate| candidate == name);
    let Some(index) = position(candidate_name) else {
        return false;
    };
    let current_index = position(current);
    let group = |idx: usize| {
        states
            .get(idx)
            .and_then(|state| state.same_as.as_deref())
            .and_then(position)
            .unwrap_or(idx)
    };
    Some(index) != current_index
        && current_index.is_none_or(|cur| group(cur) != group(index))
        && !states.get(index).is_some_and(signed_out)
}

pub(super) fn has_room(candidate: &ProfileState, used: Option<&ProfileState>) -> bool {
    if candidate.status_tone == Tone::Bad {
        return false;
    }
    let Some((_, full)) = fullest(candidate) else {
        return true;
    };
    full < NEAR_LIMIT_PERCENT
        || used.is_none_or(|used| {
            used.status_tone == Tone::Bad
                || signed_out(used)
                || fullest(used).is_none_or(|(_, used)| full < used)
        })
}

pub(super) fn is_target(
    names: &[String],
    states: &[ProfileState],
    used: &str,
    index: usize,
) -> bool {
    let current = names.iter().position(|name| name == used);
    let current = current.and_then(|index| states.get(index));
    is_candidate(names, states, used, &names[index])
        && states
            .get(index)
            .is_none_or(|state| has_room(state, current))
}

pub(super) fn mark_suggestion(names: &[String], states: &mut [ProfileState], used: &str) {
    let in_use = names.iter().position(|name| name == used);
    let marked = states
        .iter()
        .enumerate()
        .filter(|(index, state)| {
            let serves = Some(*index) == in_use && !signed_out(state);
            !state.stale && (serves || is_target(names, states, used, *index))
        })
        .filter_map(|(index, state)| {
            let full = fullest(state).map(|(_, percent)| percent);
            let full = full.or((state.status == NO_LIMITS_STATUS).then_some(0))?;
            suggestion_key(&state.status, full, index)
        })
        .min()
        .map(|(_, _, index)| index)
        .filter(|_| names.len() > 1);
    for (index, state) in states.iter_mut().enumerate() {
        state.suggested = Some(index) == marked;
    }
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
) -> &'static str {
    let limited = names.iter().enumerate().any(|(index, name)| {
        is_candidate(names, states, launch, name)
            && states
                .get(index)
                .is_some_and(|state| state.status_tone == Tone::Bad)
    });
    let out = names
        .iter()
        .zip(states)
        .any(|(name, state)| name != launch && signed_out(state));
    match (limited, out, usage) {
        (true, _, false) => "Other profiles are at their limit; press u for Usage",
        (true, _, true) => "Other profiles are at their limit; press r to refresh",
        (false, true, false) => "Other profiles need sign-in; press u, then l",
        (false, true, true) => "Other profiles need sign-in; press l on one",
        (false, false, false) => "No other account configured; press u, then a to add one",
        (false, false, true) => "No other account configured; press a to add one",
    }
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
) -> Option<String> {
    let state = state?;
    let window = |label: &str, view: &Option<crate::claude_accounts::profile_state::WindowView>| {
        view.as_ref().map(|view| {
            format!(
                "{label} {}% {}",
                display.shown(view.percent),
                display.word()
            )
        })
    };
    let parts: Vec<String> = [
        state.account.clone(),
        window("5h", &state.five_hour),
        window("week", &state.seven_day),
    ]
    .into_iter()
    .flatten()
    .collect();
    (!parts.is_empty()).then(|| parts.join(" · "))
}

pub(super) fn confirmation_area(
    area: ratatui::layout::Rect,
    required_height: u16,
) -> ratatui::layout::Rect {
    let width = 60.min(area.width);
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
        Some(Chip {
            name: self.selected.clone(),
            window: state.and_then(fullest),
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
        let text = no_in_place_target(&self.names, states, launch, usage);
        if usage {
            self.focus_claude();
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
        let detail = self.pending_detail().filter(|_| area.height > base_height);
        let required_height = base_height + u16::from(detail.is_some());
        let popup = confirmation_area(area, required_height);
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

    pub(super) fn pending_detail(&self) -> Option<String> {
        let (name, ..) = self.pending.as_ref()?;
        let index = self.names.iter().position(|candidate| candidate == name)?;
        let time = std::time::SystemTime::now();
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
        detail(states.get(index), self.display)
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
        use crate::claude_accounts::profile_state::WindowView;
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
            detail(Some(&state), UsageDisplay::Used).as_deref(),
            Some("work@example.com (max) · 5h 23% used · week 41% used")
        );
        assert_eq!(
            detail(Some(&state), UsageDisplay::Left).as_deref(),
            Some("work@example.com (max) · 5h 77% left · week 59% left")
        );
        assert_eq!(
            detail(Some(&ProfileState::default()), UsageDisplay::Used),
            None
        );
    }
}
