use super::Accounts;
#[cfg(unix)]
use super::UNLOADED;
use crate::claude_accounts::limits::Limits;
#[cfg(unix)]
use crate::claude_accounts::limits::Window;
use std::collections::BTreeMap;
use std::time::SystemTime;

impl Accounts {
    #[cfg(unix)]
    pub(super) fn usage_limits(
        &self,
        now: SystemTime,
    ) -> BTreeMap<String, (crate::claude_accounts::live_usage::LiveAccount, Limits)> {
        let mut limits = self.live_limits(now);
        let resolved = self.resolved(now).into_iter();
        limits.extend(resolved.map(|(name, shown)| (name, (shown.account, shown.limits))));
        limits
    }

    #[cfg(unix)]
    pub(super) fn live_limits(
        &self,
        now: SystemTime,
    ) -> BTreeMap<String, (crate::claude_accounts::live_usage::LiveAccount, Limits)> {
        use super::live_usage::Row;
        let Some(live) = &self.live else {
            return BTreeMap::new();
        };
        let details = self.details.live_accounts(&self.names, &self.identities);
        self.names
            .iter()
            .filter_map(|name| {
                let Row::Fresh(value, account, _) = live.fresh(name, now) else {
                    return None;
                };
                if self.identities.get(name).map(String::as_str) != live.identity(name)
                    || !matches!(details.as_ref().and_then(|accounts| accounts.get(name)), Some(Some(current)) if current == &account)
                {
                    return None;
                }
                let window = |window: crate::claude_accounts::live_usage::LiveWindow| Window {
                    used: f64::from(window.used_percent) / 100.0,
                    resets_at: window.resets_at.and_then(|reset| u64::try_from(reset.as_second()).ok()),
                };
                Some((
                    name.clone(),
                    (
                        account,
                        Limits {
                            five_hour: value.five_hour.map(window),
                            seven_day: value.seven_day.map(window),
                            observed_at: u64::try_from(value.observed.as_second()).unwrap_or(0),
                        },
                    ),
                ))
            })
            .collect()
    }

    #[cfg(unix)]
    pub(super) fn usage_labels(
        &self,
        now: SystemTime,
    ) -> BTreeMap<String, crate::tui::profile_table::RowLabel> {
        use super::live_usage::Row;
        let Some(live) = &self.live else {
            return BTreeMap::new();
        };
        let resolved = self.resolved(now);
        self.names
            .iter()
            .filter_map(|name| {
                if let Some(shown) = resolved.get(name) {
                    return shown.proxy.then(|| {
                        let label = super::proxy_reading::label(&shown.limits, now);
                        (name.clone(), label)
                    });
                }
                let (text, warning) = match live.fresh(name, now) {
                    Row::Refreshing => ("refreshing".to_owned(), false),
                    Row::Stale { age } => (
                        format!("stale {}", crate::tui::cells::format_duration(age)),
                        true,
                    ),
                    Row::Failed(error) => (format!("unknown · {error}"), false),
                    Row::Fresh(..) | Row::Unknown => return None,
                };
                Some((
                    name.clone(),
                    crate::tui::profile_table::RowLabel {
                        text,
                        warning,
                        seen_only: false,
                    },
                ))
            })
            .collect()
    }

    #[cfg(all(test, unix))]
    pub(super) fn poll_live(&mut self) {
        self.poll_live_at(SystemTime::now());
    }

    #[cfg(unix)]
    pub(super) fn poll_live_at(&mut self, now: SystemTime) {
        if self
            .live
            .as_ref()
            .is_some_and(|live| live.is_active() && !live.is_paused())
        {
            self.poll_chat();
        }
        let overview = self.summary_profile();
        let due = self.live.as_ref().is_some_and(|live| {
            live.is_active()
                && !live.is_paused()
                && self
                    .identity_checked
                    .is_none_or(|at| at.elapsed() >= std::time::Duration::from_secs(1))
        });
        if due && !self.roster_held() {
            self.identity_checked = Some(std::time::Instant::now());
            self.adopt_polled_roster();
        }
        let Some(live) = &mut self.live else { return };
        if live.is_active() {
            live.set_overview_profile(overview.as_deref(), &self.identities, now);
        }
        live.tick(now);
    }

    #[cfg(unix)]
    fn roster_held(&self) -> bool {
        #[cfg(test)]
        {
            matches!(self.test_roster, super::quick::TestRoster::InMemory)
        }
        #[cfg(not(test))]
        {
            false
        }
    }

    #[cfg(unix)]
    fn polled_roster(&mut self) -> anyhow::Result<super::LoadedRoster> {
        #[cfg(test)]
        if let Some(result) = self.take_test_roster() {
            return result;
        }
        let roster = crate::claude_accounts::monitor_roster()?;
        Ok((
            roster.names,
            roster.identities,
            roster.selected,
            roster.overridden,
        ))
    }

    #[cfg(unix)]
    fn adopt_polled_roster(&mut self) {
        let loaded = self.polled_roster();
        let before = (self.names.clone(), self.identities.clone());
        let held = self.names.get(self.focus).cloned();
        self.keeping_focus(|accounts| {
            accounts.apply_roster(loaded, false, super::quick::StatusPolicy::PreserveUnread)
        });
        if !self.chat_views()
            && let Some(index) = held.and_then(|held| self.names.iter().position(|n| *n == held))
        {
            self.focus = index;
        }
        let changed = before.0 != self.names || before.1 != self.identities;
        if changed && self.live.as_ref().is_some_and(|live| live.is_open()) {
            self.details.request(true);
        }
    }

    #[cfg(unix)]
    pub(super) fn apply_roster(
        &mut self,
        loaded: super::LoadedProfiles,
        clamp_panes: bool,
        policy: super::quick::StatusPolicy,
    ) -> bool {
        use super::quick;
        let pane_offset = if self.entered || !self.names.is_empty() {
            self.focus.checked_sub(self.names.len())
        } else {
            None
        };
        self.entered = true;
        match loaded {
            Ok((names, identities, selected, overridden)) => {
                let previous_selected = self.selected.clone();
                if let Some(live) = &mut self.live {
                    live.set_profiles(&names, &identities);
                }
                self.identity_checked = Some(std::time::Instant::now());
                self.names = names;
                self.identities = identities;
                self.selected = selected;
                self.overridden = overridden;
                self.focus = match pane_offset {
                    Some(offset) => self.names.len().saturating_add(offset),
                    None => self.focus.min(self.names.len().saturating_sub(1)),
                };
                if clamp_panes {
                    self.focus = self.focus.min(self.max_focus());
                }
                match policy {
                    quick::StatusPolicy::Clear => {
                        self.status.clear();
                        self.plain_selection_status = false;
                        self.keep_status = false;
                    }
                    quick::StatusPolicy::ConsumeUnread => {
                        if self.keep_status {
                            self.keep_status = false;
                        } else {
                            self.status.clear();
                            self.plain_selection_status = false;
                        }
                    }
                    quick::StatusPolicy::PreserveUnread => {}
                }
                if self.status == UNLOADED {
                    self.status.clear();
                }
                self.on_roster_selection_changed(&previous_selected);
                self.reconcile_picker();
                true
            }
            Err(_) => {
                let previous_selected = self.selected.clone();
                self.remember_selected(&previous_selected);
                if let Some(live) = &mut self.live {
                    live.set_profiles(&[], &BTreeMap::new());
                }
                self.names.clear();
                self.identities.clear();
                self.selected.clear();
                self.focus = pane_offset.unwrap_or(0);
                if clamp_panes {
                    self.focus = self.focus.min(self.max_focus());
                }
                self.drop_switcher();
                if self.overridden {
                    self.clear_session_reminder();
                }
                self.status = UNLOADED.into();
                self.plain_selection_status = false;
                self.keep_status = false;
                false
            }
        }
    }

    pub(super) fn request_open_view_details(&mut self) {
        #[cfg(unix)]
        {
            if self
                .live
                .as_ref()
                .is_some_and(super::live_usage::LiveUsage::is_open)
            {
                self.details.request(true);
            } else if self
                .live
                .as_ref()
                .is_some_and(super::live_usage::LiveUsage::is_active)
            {
                if let Some(name) = self.summary_profile() {
                    self.request_overview_profile_details(&name, true);
                }
            } else {
                self.details.request(true);
            }
        }
        #[cfg(not(unix))]
        self.details.request(true);
    }

    #[cfg(unix)]
    pub(super) fn request_overview_profile_details(&mut self, name: &str, force: bool) {
        if self.details.request_profile(name, force) {
            self.overview_profile_checked_at
                .insert(name.to_owned(), std::time::Instant::now());
        }
    }

    #[cfg(unix)]
    fn live_open_or_paused(&self) -> bool {
        self.live
            .as_ref()
            .is_some_and(|live| live.is_open() || live.is_paused())
    }

    #[cfg(unix)]
    pub(super) fn record_seen_unknown_used(&mut self) {
        self.seen_unknown_used.retain(|name, _| {
            self.used.contains_key(name) && !self.names.iter().any(|known| known == name)
        });
        for (name, stamp) in &self.used {
            if !self.names.iter().any(|known| known == name) {
                self.seen_unknown_used
                    .entry(name.clone())
                    .and_modify(|prev| {
                        if (stamp.at, stamp.seq) > (prev.at, prev.seq) {
                            *prev = *stamp;
                        }
                    })
                    .or_insert(*stamp);
            }
        }
    }

    #[cfg(unix)]
    pub(super) fn maybe_reload_unknown_used(&mut self) -> bool {
        const COOLDOWN: std::time::Duration = std::time::Duration::from_secs(30);
        if !self.local || !self.monitor_started || self.live_open_or_paused() {
            return false;
        }
        let has_new_unknown = self.used.iter().any(|(name, stamp)| {
            !self.names.iter().any(|known| known == name)
                && self
                    .seen_unknown_used
                    .get(name)
                    .is_none_or(|prev| (stamp.at, stamp.seq) > (prev.at, prev.seq))
        });
        if !has_new_unknown
            || self
                .overview_auto_at
                .is_some_and(|at| at.elapsed() < COOLDOWN)
        {
            return false;
        }
        self.load_roster(false, super::quick::StatusPolicy::PreserveUnread);
        self.record_seen_unknown_used();
        self.overview_auto_at = Some(std::time::Instant::now());
        true
    }

    #[cfg(unix)]
    pub(super) fn poll_overview_details_after_live(
        &mut self,
        now: SystemTime,
        reloaded_for_unknown: bool,
    ) {
        const COOLDOWN: std::time::Duration = std::time::Duration::from_secs(30);
        if !self.local || !self.monitor_started || self.live_open_or_paused() {
            return;
        }
        let Some(name) = self.summary_profile() else {
            return;
        };
        if reloaded_for_unknown {
            if self.overview_details_need_check(&name, now) {
                self.request_overview_profile_details(&name, false);
            }
            return;
        }
        if self
            .overview_auto_at
            .is_some_and(|at| at.elapsed() < COOLDOWN)
            || self
                .overview_profile_checked_at
                .get(&name)
                .is_some_and(|at| at.elapsed() < COOLDOWN)
        {
            return;
        }
        if self.overview_details_need_check(&name, now) {
            let now_mono = std::time::Instant::now();
            self.overview_auto_at = Some(now_mono);
            self.load_roster(false, super::quick::StatusPolicy::PreserveUnread);
            self.record_seen_unknown_used();
            let Some(next) = self.summary_profile() else {
                return;
            };
            if let Some(live) = &mut self.live {
                live.set_overview_profile(Some(&next), &self.identities, now);
            }
            if self.overview_details_need_check(&next, now)
                && self.details.request_profile(&next, false)
            {
                self.overview_profile_checked_at.insert(next, now_mono);
            }
        }
    }

    #[cfg(unix)]
    pub(super) fn overview_details_need_check(&self, name: &str, now: SystemTime) -> bool {
        let detail = self
            .details
            .live_accounts(std::slice::from_ref(&name.to_owned()), &self.identities)
            .and_then(|mut map| map.remove(name));
        let Some(Some(detail_account)) = detail else {
            return true;
        };
        let Some(live) = &self.live else {
            return false;
        };
        let identity = self.identities.get(name).map(String::as_str);
        live.account_for_identity(name, identity)
            .is_some_and(|found| *found != detail_account)
            || match live.fresh(name, now) {
                super::live_usage::Row::Fresh(_, found, _) => found != detail_account,
                super::live_usage::Row::Failed(failure) => {
                    failure == crate::claude_accounts::live_usage::LiveFailure::SignedOut
                }
                _ => false,
            }
    }
    #[cfg(not(unix))]
    pub(super) fn usage_limits(&self, _: SystemTime) -> BTreeMap<String, Limits> {
        BTreeMap::new()
    }

    #[cfg(not(unix))]
    pub(super) fn proxy_mark(&self, _: &str, _: SystemTime) -> Option<String> {
        None
    }

    #[cfg(not(unix))]
    pub(super) fn usage_labels(
        &self,
        _: SystemTime,
    ) -> BTreeMap<String, crate::tui::profile_table::RowLabel> {
        BTreeMap::new()
    }
}

impl Accounts {
    pub(in crate::tui) fn refresh_claude_card(&mut self, expected_profile: &str) {
        self.refresh_claude_card_at(expected_profile, SystemTime::now());
    }

    pub(in crate::tui) fn refresh_claude_card_at(
        &mut self,
        expected_profile: &str,
        now: SystemTime,
    ) {
        if !self.local {
            return;
        }
        self.refresh_used();
        if self.summary_profile().as_deref() != Some(expected_profile) {
            return;
        }
        self.load_roster(false, super::quick::StatusPolicy::PreserveUnread);
        self.refresh_used();
        #[cfg(unix)]
        {
            let overview = self.summary_profile();
            if let Some(live) = &mut self.live {
                let trigger = super::live_usage::Trigger::User;
                live.refresh_overview_claude(trigger, overview.as_deref(), &self.identities, now);
            }
            if let Some(name) = overview.as_deref() {
                self.request_overview_profile_details(name, true);
            }
        }
        #[cfg(not(unix))]
        let _ = now;
    }

    pub(in crate::tui) fn refresh_codex_card(&mut self) {
        self.refresh_codex_card_at(SystemTime::now());
    }

    pub(in crate::tui) fn refresh_codex_card_at(&mut self, now: SystemTime) {
        if !self.local {
            return;
        }
        #[cfg(unix)]
        if let Some(live) = &mut self.live {
            live.refresh_overview_chat(now);
        }
        #[cfg(not(unix))]
        let _ = now;
    }

    pub(in crate::tui) fn load_display(&mut self) {
        self.display = crate::tui::usage_limits::display::UsageDisplay::load();
    }

    pub(in crate::tui) fn display(&self) -> crate::tui::usage_limits::display::UsageDisplay {
        self.display
    }

    #[cfg(test)]
    pub(in crate::tui) fn set_display(
        &mut self,
        display: crate::tui::usage_limits::display::UsageDisplay,
    ) {
        self.display = display;
    }

    pub(in crate::tui) fn toggle_display(&mut self) {
        self.display = self.display.toggle();
        let saved = self.save_display();
        self.display_notice = if saved {
            None
        } else {
            Some(format!(
                "Usage shows % {} until the monitor stops; not saved",
                self.display.word()
            ))
        };
    }

    fn save_display(&self) -> bool {
        #[cfg(test)]
        {
            self.display_dir
                .as_deref()
                .is_some_and(|dir| self.display.save_to(dir))
        }
        #[cfg(not(test))]
        {
            self.display.save()
        }
    }

    pub(super) fn format_total(
        &self,
        totals: crate::claude_accounts::profile_state::Totals,
    ) -> String {
        let fmt = |value: Option<u64>| {
            value.map_or_else(
                || "-".to_owned(),
                |used| format!("{}%", self.display.shown(used)),
            )
        };
        let word = self.display.word();
        format!(
            "all accounts: 5H {} {word}, 7D {} {word} ({} of {} with fresh usage)",
            fmt(totals.five_hour),
            fmt(totals.seven_day),
            totals.seen,
            totals.count,
        )
    }

    pub(super) fn chatgpt_view(
        &self,
        snapshot: &crate::monitor::snapshot::MonitorSnapshot,
        now: SystemTime,
    ) -> (
        crate::monitor::snapshot::MonitorSnapshot,
        Option<(String, bool)>,
    ) {
        let mut snapshot = snapshot.clone();
        if !self.local {
            return (snapshot, None);
        }
        snapshot.codex_quota = None;
        #[cfg(unix)]
        {
            use super::live_usage::Row;
            let current_tag = self
                .chat_monitor
                .as_ref()
                .and_then(|m| m.codex_quota_account_tag());
            let row = self
                .live
                .as_ref()
                .map(|live| live.chatgpt_fresh(current_tag.as_deref(), now));
            match row {
                Some(Row::Fresh(value, _, _)) => {
                    let window = |w: crate::providers::codex::live_usage::LiveChatGptWindow| {
                        crate::monitor::CodexQuotaWindow {
                            used_percent: w.used_percent,
                            window_minutes: Some(w.window_seconds / 60),
                            reset_at: Some(w.reset_at),
                        }
                    };
                    snapshot.codex_quota = Some(crate::monitor::CodexQuotaSnapshot {
                        observed_at: value.observed_at,
                        primary: value.primary.map(window),
                        secondary: value.secondary.map(window),
                    });
                    return (snapshot, None);
                }
                Some(Row::Refreshing) => return (snapshot, Some(("refreshing".into(), false))),
                Some(Row::Stale { age }) => {
                    return (
                        snapshot,
                        Some((
                            format!("stale {}", crate::tui::cells::format_duration(age)),
                            true,
                        )),
                    );
                }
                Some(Row::Failed(error)) => {
                    return (
                        snapshot,
                        Some((
                            error.reason().map_or_else(
                                || "Unknown".into(),
                                |reason| format!("unknown · {reason}"),
                            ),
                            false,
                        )),
                    );
                }
                Some(Row::Unknown) | None => {}
            }
        }
        let _ = now;
        (snapshot, Some(("Unknown".into(), false)))
    }

    fn chat_note_lines(&self) -> u16 {
        if self.local {
            let focus_is_saved = self.names.get(self.focus) == Some(&self.selected);
            1 + u16::from(self.overridden || focus_is_saved) + u16::from(!self.status.is_empty())
        } else {
            1
        }
    }

    pub(in crate::tui) fn needed_height(
        &self,
        area: ratatui::layout::Rect,
        snapshot: &crate::monitor::snapshot::MonitorSnapshot,
        now: SystemTime,
        zone: jiff::tz::TimeZone,
    ) -> u16 {
        if let Some(chat) = &self.chat {
            let claude = u16::try_from(self.count().saturating_add(5)).unwrap_or(u16::MAX);
            return claude.saturating_add(chat.height());
        }
        let width = if !self.local && area.width >= 90 {
            area.width / 2
        } else {
            area.width
        };
        let (local_snapshot, live_status) = self.chatgpt_view(snapshot, now);
        let chatgpt = crate::tui::subscription::chatgpt_height(
            width,
            &local_snapshot,
            live_status.as_ref().map(|(text, _)| text.as_str()),
            self.chat_note_lines(),
            now,
            zone.clone(),
            self.display,
        );
        crate::tui::subscription::needed_height(area, self.local, self.count(), chatgpt)
    }

    pub(super) fn render_provider_panes(
        &mut self,
        frame: &mut ratatui::Frame<'_>,
        area: ratatui::layout::Rect,
        snapshot: &crate::monitor::snapshot::MonitorSnapshot,
        now: SystemTime,
        zone: jiff::tz::TimeZone,
    ) {
        let (local_snapshot, live_status) = self.chatgpt_view(snapshot, now);
        let focus_is_saved = self.names.get(self.focus) == Some(&self.selected);
        self.subscription = area;
        crate::tui::subscription::render(
            frame,
            area,
            &local_snapshot,
            now,
            zone.clone(),
            self.display,
            crate::tui::subscription::Notes {
                live_status: live_status
                    .as_ref()
                    .map(|(text, warning)| (text.as_str(), *warning)),
                focused: self.focus == self.names.len(),
                local: self.local,
                saved: &self.selected,
                overridden: self.overridden,
                focus_is_saved,
                status: &self.status,
            },
        );
    }
}
