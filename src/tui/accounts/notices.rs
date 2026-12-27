use super::Accounts;
#[cfg(unix)]
use crate::claude_accounts::limits::Limits;
#[cfg(unix)]
use crate::claude_accounts::live_usage::LiveAccount;
#[cfg(unix)]
use crate::claude_accounts::profile_state::{ProfileState, Roster};
#[cfg(unix)]
use crate::tui::{DIM, DIM_WHITE, RED, TEAL, cells};
#[cfg(unix)]
use ratatui::style::Style;
#[cfg(unix)]
use ratatui::text::{Line, Span};
#[cfg(unix)]
use std::collections::BTreeMap;
#[cfg(unix)]
use std::time::{SystemTime, UNIX_EPOCH};

#[cfg(unix)]
const MAX_EPISODES: usize = 64;
#[cfg(unix)]
const EXPIRY_GRACE_SECONDS: u64 = 60;
#[cfg(unix)]
const MONITOR_FIELD_LIMIT: usize = 1024;

#[cfg(unix)]
#[derive(Clone, Debug, PartialEq, Eq)]
struct Episode {
    account: LiveAccount,
    reset_at: Option<u64>,
    expiry: u64,
    dismissed: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(in crate::tui) enum FooterNotice {
    #[default]
    None,
    #[cfg(unix)]
    Limit(LiveAccount),
    #[cfg(unix)]
    SessionReminder,
}

#[derive(Default)]
pub(super) struct Notices {
    #[cfg(unix)]
    episodes: Vec<Episode>,
    #[cfg(unix)]
    last_selected: Option<String>,
    drawn_footer: FooterNotice,
}

#[cfg(unix)]
pub(super) fn clean_field(text: &str) -> String {
    let cleaned = crate::text::filter_terminal_text(text);
    crate::text::truncate_at_char_boundary(&cleaned, MONITOR_FIELD_LIMIT).to_owned()
}

#[cfg(unix)]
pub(super) fn spans_width(spans: &[Span<'_>]) -> usize {
    spans
        .iter()
        .map(|span| cells::display_width(&span.content))
        .sum()
}

#[cfg(unix)]
pub(super) fn fit_notice_forms(
    forms: Vec<Vec<Span<'static>>>,
    more: Option<&str>,
    fallback: Line<'static>,
    width: usize,
) -> Line<'static> {
    let budget = width.saturating_sub(1);
    let muted = Style::default().fg(DIM);
    for mut form in forms {
        let form_width = spans_width(&form);
        if let Some(more_text) = more
            && form_width + cells::display_width(more_text) <= budget
        {
            form.push(Span::styled(more_text.to_owned(), muted));
            form.insert(0, Span::raw(" "));
            return Line::from(form);
        }
        if form_width <= budget {
            form.insert(0, Span::raw(" "));
            return Line::from(form);
        }
    }
    fallback
}

#[cfg(unix)]
fn format_reset_time(reset_at: u64, now: SystemTime, zone: &jiff::tz::TimeZone) -> Option<String> {
    let now_ts = jiff::Timestamp::try_from(now).ok()?;
    let reset_ts = jiff::Timestamp::from_second(i64::try_from(reset_at).ok()?).ok()?;
    let now_zoned = jiff::Zoned::new(now_ts, zone.clone());
    let reset_zoned = jiff::Zoned::new(reset_ts, zone.clone());
    if now_zoned.date() == reset_zoned.date() {
        Some(format!(
            "{:02}:{:02}",
            reset_zoned.hour(),
            reset_zoned.minute()
        ))
    } else {
        let month = [
            "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
        ]
        .get(usize::try_from(reset_zoned.month() - 1).ok()?)?;
        Some(format!(
            "{month} {} {:02}:{:02}",
            reset_zoned.day(),
            reset_zoned.hour(),
            reset_zoned.minute()
        ))
    }
}

#[cfg(unix)]
fn format_limit_line(
    profile: &str,
    reset_text: Option<&str>,
    suggestion: Option<(&str, &str)>,
    more: usize,
    width: usize,
) -> Line<'static> {
    let budget = width.saturating_sub(1);
    let red = Style::default().fg(RED);
    let teal = Style::default().fg(TEAL);
    let text = Style::default().fg(DIM_WHITE);
    let head = format!("! {profile} limited");
    let reset_part = reset_text.map(|time| format!(", resets {time}"));
    let more_part = (more > 0).then(|| format!(" (+{more} more)"));

    let mut full = vec![Span::styled(head.clone(), red)];
    if let Some(reset) = &reset_part {
        full.push(Span::styled(reset.clone(), text));
    }
    if let Some((target, pct)) = suggestion {
        full.push(Span::styled(". ", text));
        full.push(Span::styled("n", teal));
        full.push(Span::styled(format!(" to switch to {target}{pct}"), text));
    }

    let mut compact = vec![Span::styled(head.clone(), red)];
    if let Some(reset) = &reset_part {
        compact.push(Span::styled(reset.clone(), text));
    }
    if let Some((target, _)) = suggestion {
        compact.push(Span::styled(" · ", text));
        compact.push(Span::styled("n", teal));
        compact.push(Span::styled(format!(" → {target}"), text));
    }

    let minimal = vec![Span::styled(head.clone(), red)];
    let fallback = Line::from(vec![
        Span::raw(" "),
        Span::styled(cells::ellipsize(&head, budget), red),
    ]);
    fit_notice_forms(
        vec![full, compact, minimal],
        more_part.as_deref(),
        fallback,
        width,
    )
}

#[cfg(unix)]
impl Notices {
    fn update(&mut self, readings: &[(&LiveAccount, &ProfileState)], now: u64) -> bool {
        self.episodes.retain(|ep| {
            ep.expiry
                .checked_add(EXPIRY_GRACE_SECONDS)
                .is_none_or(|end| now < end)
        });
        let mut raised = false;
        for &(account, state) in readings {
            if state.stale {
                continue;
            }
            if let Some(expiry) = state.limited_expiry {
                if let Some(existing) = self.episodes.iter_mut().find(|ep| ep.account == *account) {
                    existing.reset_at = state.limited_reset_at;
                    existing.expiry = expiry;
                } else {
                    if self.episodes.len() >= MAX_EPISODES
                        && let Some((victim, _)) = self
                            .episodes
                            .iter()
                            .enumerate()
                            .min_by_key(|(_, ep)| (!ep.dismissed, ep.expiry))
                    {
                        self.episodes.remove(victim);
                    }
                    self.episodes.push(Episode {
                        account: account.clone(),
                        reset_at: state.limited_reset_at,
                        expiry,
                        dismissed: false,
                    });
                    raised = true;
                }
            } else {
                self.episodes.retain(|ep| ep.account != *account);
                if matches!(&self.drawn_footer, FooterNotice::Limit(shown) if shown == account) {
                    self.drawn_footer = FooterNotice::None;
                }
            }
        }
        raised
    }

    pub(super) fn dismiss_account(&mut self, account: &LiveAccount) {
        if let Some(episode) = self.episodes.iter_mut().find(|ep| ep.account == *account) {
            episode.dismissed = true;
        }
        if matches!(&self.drawn_footer, FooterNotice::Limit(shown) if shown == account) {
            self.drawn_footer = FooterNotice::None;
        }
    }

    fn dismiss_all_except(&mut self, keep: Option<&LiveAccount>) {
        for episode in &mut self.episodes {
            if keep.is_none_or(|account| episode.account != *account) {
                episode.dismissed = true;
            }
        }
        if let FooterNotice::Limit(shown) = &self.drawn_footer
            && keep.is_none_or(|account| shown != account)
        {
            self.drawn_footer = FooterNotice::None;
        }
    }

    #[cfg(test)]
    pub(super) fn episode_count(&self) -> usize {
        self.episodes.len()
    }

    #[cfg(test)]
    pub(super) fn has_episode(&self, account: &LiveAccount) -> bool {
        self.episodes.iter().any(|ep| ep.account == *account)
    }

    #[cfg(test)]
    pub(super) fn seed_test_episode(&mut self, account: LiveAccount, expiry: u64) {
        self.episodes.push(Episode {
            account,
            reset_at: Some(expiry),
            expiry,
            dismissed: false,
        });
    }
}

impl Accounts {
    #[cfg(unix)]
    fn profile_live_account(&self, name: &str) -> Option<LiveAccount> {
        self.details
            .live_accounts(&self.names, &self.identities)?
            .remove(name)
            .flatten()
    }

    #[cfg(unix)]
    pub(super) fn sync_limit_notices_at(&mut self, now: SystemTime) {
        if !self.local {
            return;
        }
        let now_secs = now.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
        let roster = self.details.roster(&self.names, &self.identities);
        let values = self.live_limits(now);
        self.sync_limit_notices_from(&roster, &values, now_secs);
    }

    #[cfg(not(unix))]
    pub(super) fn sync_limit_notices_at(&mut self, _now: std::time::SystemTime) {}

    #[cfg(unix)]
    pub(super) fn sync_limit_notices_from(
        &mut self,
        roster: &Roster,
        values: &BTreeMap<String, (LiveAccount, Limits)>,
        now_secs: u64,
    ) {
        if !self.local {
            return;
        }
        let states = roster.verified_states(values, now_secs);
        let (collapsed, _) = roster.collapsed_verified(values);
        let readings: Vec<(&LiveAccount, &ProfileState)> = collapsed
            .into_iter()
            .filter_map(|(account, index, _)| states.get(index).map(|state| (account, state)))
            .collect();
        let raised = self.notices.update(&readings, now_secs);
        if raised && !self.action_busy() && !self.keep_status {
            self.controls.clear_success_message();
            if self.plain_selection_status {
                self.status.clear();
                self.plain_selection_status = false;
            }
        }
    }

    pub(super) fn remember_selected(&mut self, name: &str) {
        #[cfg(unix)]
        if self.local && !name.is_empty() {
            self.notices.last_selected = Some(name.to_owned());
        }
        #[cfg(not(unix))]
        let _ = name;
    }

    #[cfg(unix)]
    fn selection_changed(&self, previous: &str) -> bool {
        if self.selected.is_empty() {
            return false;
        }
        let prior = if !previous.is_empty() {
            Some(previous)
        } else {
            self.notices.last_selected.as_deref()
        };
        prior.is_some_and(|old| old != self.selected)
    }

    pub(super) fn on_selection_saved(&mut self, previous: &str) {
        #[cfg(unix)]
        {
            if !self.local || self.selected.is_empty() {
                return;
            }
            let changed = self.selection_changed(previous);
            let current = self.profile_live_account(&self.selected);
            if previous == self.selected {
                if let Some(account) = current {
                    self.notices.dismiss_account(&account);
                }
            } else if changed {
                self.notices.dismiss_all_except(current.as_ref());
            }
            self.notices.last_selected = Some(self.selected.clone());
            self.on_session_reminder_selection_changed(previous, changed);
        }
        #[cfg(not(unix))]
        let _ = previous;
    }

    pub(super) fn on_roster_selection_changed(&mut self, previous: &str) {
        #[cfg(unix)]
        {
            if !self.local {
                return;
            }
            let changed = self.selection_changed(previous);
            if !self.selected.is_empty() {
                if changed {
                    let current = self.profile_live_account(&self.selected);
                    self.notices.dismiss_all_except(current.as_ref());
                }
                self.notices.last_selected = Some(self.selected.clone());
            }
            self.on_session_reminder_selection_changed(previous, changed);
        }
        #[cfg(not(unix))]
        let _ = previous;
    }

    pub(in crate::tui) fn clear_drawn_footer_notice(&mut self) {
        self.notices.drawn_footer = FooterNotice::None;
    }

    #[cfg(unix)]
    pub(in crate::tui) fn record_drawn_footer_limit(&mut self, account: LiveAccount) {
        self.notices.drawn_footer = FooterNotice::Limit(account);
    }

    #[cfg(unix)]
    pub(in crate::tui) fn record_drawn_footer_session_reminder(&mut self) {
        self.notices.drawn_footer = FooterNotice::SessionReminder;
    }

    #[cfg(unix)]
    pub(super) fn clear_drawn_footer_session_reminder(&mut self) {
        if self.notices.drawn_footer == FooterNotice::SessionReminder {
            self.notices.drawn_footer = FooterNotice::None;
        }
    }

    pub(in crate::tui) fn dismiss_drawn_footer_notice(&mut self) {
        match std::mem::take(&mut self.notices.drawn_footer) {
            FooterNotice::None => {}
            #[cfg(unix)]
            FooterNotice::Limit(account) => self.notices.dismiss_account(&account),
            #[cfg(unix)]
            FooterNotice::SessionReminder => self.dismiss_session_reminder(),
        }
    }

    #[cfg(unix)]
    pub(in crate::tui) fn render_limit_notice(
        &self,
        width: usize,
        now: SystemTime,
        zone: &jiff::tz::TimeZone,
    ) -> Option<(LiveAccount, Line<'static>)> {
        if !self.local || width == 0 || self.notices.episodes.is_empty() {
            return None;
        }
        let now_secs = now.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
        let accounts = self.details.live_accounts(&self.names, &self.identities)?;
        let card = self.summary_profile();
        let mut candidates: Vec<((u8, usize), &Episode, &str)> = Vec::new();
        for episode in &self.notices.episodes {
            if episode.dismissed || now_secs >= episode.expiry {
                continue;
            }
            let holds = |name: &str| {
                self.names.iter().any(|candidate| candidate == name)
                    && accounts.get(name) == Some(&Some(episode.account.clone()))
            };
            if !self.selected.is_empty() && holds(&self.selected) {
                candidates.push(((0, 0), episode, self.selected.as_str()));
            } else if let Some(card_name) = card.as_deref()
                && holds(card_name)
            {
                candidates.push(((1, 0), episode, card_name));
            } else if let Some((index, name)) = self
                .names
                .iter()
                .enumerate()
                .find(|(_, name)| accounts.get(*name) == Some(&Some(episode.account.clone())))
            {
                candidates.push(((2, index), episode, name.as_str()));
            }
        }
        if candidates.is_empty() {
            return None;
        }
        candidates.sort_by_key(|(priority, _, _)| *priority);
        let more = candidates.len().saturating_sub(1);
        let (_, shown, raw_name) = candidates[0];
        let suggestion = (!self.overridden)
            .then(|| {
                let states = self.current_states_at(now);
                let index = states.iter().position(|state| state.suggested)?;
                let name = self.names.get(index)?;
                if !crate::claude_accounts::profile_state::is_candidate(
                    &self.names,
                    &states,
                    &self.selected,
                    name,
                ) {
                    return None;
                }
                let read = crate::claude_accounts::profile_state::fullest(&states[index])
                    .filter(|_| self.proxy_mark(name, now).is_none());
                let pct = match read {
                    Some((_, used)) if self.display.is_left() => {
                        format!(" ({}% left)", self.display.shown(used))
                    }
                    Some((_, used)) => format!(" ({}%)", self.display.shown(used)),
                    None => String::new(),
                };
                Some((clean_field(name), pct))
            })
            .flatten();
        let reset = shown
            .reset_at
            .and_then(|reset_at| format_reset_time(reset_at, now, zone));
        let profile = clean_field(raw_name);
        let line = format_limit_line(
            &profile,
            reset.as_deref(),
            suggestion
                .as_ref()
                .map(|(target, pct)| (target.as_str(), pct.as_str())),
            more,
            width,
        );
        Some((shown.account.clone(), line))
    }

    #[cfg(not(unix))]
    pub(in crate::tui) fn render_limit_notice(
        &self,
        _width: usize,
        _now: std::time::SystemTime,
        _zone: &jiff::tz::TimeZone,
    ) -> Option<((), ratatui::text::Line<'static>)> {
        None
    }
}

#[cfg(all(test, unix))]
#[path = "notices_tests.rs"]
mod tests;
