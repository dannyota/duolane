pub(super) mod cards;
mod chat;
mod controls;
#[cfg(unix)]
mod live_usage;
mod live_view;
mod notices;
mod picker;
mod quick;
mod render;
mod selection;
mod session_reminder;
mod session_switch;

pub(super) use picker::PickerAction;
pub(super) use session_switch::SwitchOrigin;

const SELECTION_REFUSED: &str = "Selection not saved; reload and retry";

pub(super) fn picker_bar(
    percent: u64,
    display: super::usage_limits::display::UsageDisplay,
) -> Vec<ratatui::text::Span<'static>> {
    picker::bar(percent, 6, display, true)
}

pub(super) struct ChatContext {
    pub(super) runtime: tokio::runtime::Handle,
    pub(super) provider: std::sync::Arc<crate::providers::codex::CodexProvider>,
    pub(super) sources: Vec<crate::config::codex_auth::AuthSource>,
    pub(super) monitor: crate::monitor::MonitorHandle,
    #[cfg(test)]
    pub(super) endpoint: Option<String>,
}

pub(super) struct Accounts {
    #[cfg(unix)]
    chat_monitor: Option<crate::monitor::MonitorHandle>,
    #[cfg(unix)]
    chat_configured: bool,
    controls: controls::Controls,
    chat: Option<chat::Chat>,
    #[cfg(unix)]
    live: Option<live_usage::LiveUsage>,
    pub(super) local: bool,
    pub(super) limits: std::collections::BTreeMap<String, crate::claude_accounts::limits::Limits>,
    pub(super) used: std::collections::BTreeMap<String, crate::claude_accounts::limits::UseStamp>,
    details: super::account_details::Details,
    refreshed: Option<std::time::Instant>,
    names: Vec<String>,
    identities: std::collections::BTreeMap<String, String>,
    #[cfg(unix)]
    identity_checked: Option<std::time::Instant>,
    selected: String,
    focus: usize,
    #[cfg(unix)]
    entered: bool,
    #[cfg(unix)]
    monitor_started: bool,
    #[cfg(unix)]
    overview_auto_at: Option<std::time::Instant>,
    #[cfg(unix)]
    overview_profile_checked_at: std::collections::HashMap<String, std::time::Instant>,
    #[cfg(unix)]
    seen_unknown_used: std::collections::BTreeMap<String, crate::claude_accounts::limits::UseStamp>,
    overridden: bool,
    pending: Option<(String, String)>,
    picker: Option<picker::Picker>,
    session_reminder: session_reminder::SessionReminder,
    session_switch: session_switch::SessionSwitch,
    confirmation_visible: bool,
    status: String,
    plain_selection_status: bool,
    keep_status: bool,
    notices: notices::Notices,
    display: super::usage_limits::display::UsageDisplay,
    display_notice: Option<String>,
    #[cfg(test)]
    display_dir: Option<std::path::PathBuf>,
    #[cfg(test)]
    pub(super) test_now: Option<std::time::SystemTime>,
    #[cfg(test)]
    test_roster: quick::TestRoster,
    rows: ratatui::layout::Rect,
    subscription: ratatui::layout::Rect,
    first: usize,
    row_height: usize,
    selection_claude: ratatui::layout::Rect,
    selection_message: ratatui::layout::Rect,
    selection_border: ratatui::layout::Rect,
}

impl Accounts {
    pub(super) fn new(local: bool) -> Self {
        Self {
            #[cfg(unix)]
            chat_monitor: None,
            #[cfg(unix)]
            chat_configured: false,
            local: local && cfg!(unix),
            #[cfg(unix)]
            live: local.then(|| {
                live_usage::LiveUsage::new_with_start(
                    crate::claude_accounts::live_usage::check_profile,
                    crate::claude_accounts::live_usage::refresh_profile_for_with_start,
                    |_| {
                        Err(
                            crate::providers::codex::live_usage::LiveChatGptFailure::NotConfigured
                                .into(),
                        )
                    },
                )
                .with_chat_enabled(false)
            }),
            controls: Default::default(),
            chat: None,
            limits: Default::default(),
            used: Default::default(),
            details: Default::default(),
            refreshed: None,
            names: Vec::new(),
            identities: Default::default(),
            #[cfg(unix)]
            identity_checked: None,
            selected: String::new(),
            focus: 0,
            #[cfg(unix)]
            entered: false,
            #[cfg(unix)]
            monitor_started: false,
            #[cfg(unix)]
            overview_auto_at: None,
            #[cfg(unix)]
            overview_profile_checked_at: Default::default(),
            #[cfg(unix)]
            seen_unknown_used: Default::default(),
            overridden: false,
            pending: None,
            picker: None,
            session_reminder: session_reminder::SessionReminder::new(local && cfg!(unix)),
            session_switch: Default::default(),
            confirmation_visible: false,
            status: String::new(),
            plain_selection_status: false,
            keep_status: false,
            notices: Default::default(),
            display: Default::default(),
            display_notice: None,
            #[cfg(test)]
            display_dir: None,
            #[cfg(test)]
            test_now: None,
            #[cfg(test)]
            test_roster: quick::TestRoster::Disk,
            rows: ratatui::layout::Rect::default(),
            subscription: ratatui::layout::Rect::default(),
            first: 0,
            row_height: 3,
            selection_claude: Default::default(),
            selection_message: Default::default(),
            selection_border: Default::default(),
        }
    }

    pub(super) fn configure_chat(&mut self, chat: Option<ChatContext>) {
        if !self.local {
            return;
        }
        #[cfg(unix)]
        if let Some(chat) = chat {
            let views = chat
                .sources
                .contains(&crate::config::codex_auth::AuthSource::ChatGpt);
            let monitor = chat.monitor.clone();
            self.chat_monitor = Some(monitor.clone());
            self.chat_configured = {
                #[cfg(test)]
                {
                    chat.endpoint.is_some() || chat.provider.live_usage_configured(&chat.sources)
                }
                #[cfg(not(test))]
                {
                    chat.provider.live_usage_configured(&chat.sources)
                }
            };
            let live = live_usage::LiveUsage::new_with_start(
                crate::claude_accounts::live_usage::check_profile,
                crate::claude_accounts::live_usage::refresh_profile_for_with_start,
                move |cancel| {
                    #[cfg(test)]
                    if let Some(endpoint) = &chat.endpoint {
                        return chat.runtime.block_on(chat.provider.read_live_usage_at(
                            &chat.sources,
                            endpoint,
                            cancel,
                        ));
                    }
                    chat.runtime
                        .block_on(chat.provider.read_live_usage(&chat.sources, cancel))
                },
            )
            .with_chat_enabled(self.chat_configured);
            self.live = Some(live);
            self.show_chat_accounts(views);
        }
        #[cfg(not(unix))]
        let _ = chat;
    }

    fn max_focus(&self) -> usize {
        self.names.len()
    }

    pub(super) fn count(&self) -> usize {
        self.names.len()
    }

    pub(super) fn refresh_limits(&mut self) {
        self.refresh_with(crate::claude_accounts::limits::load);
    }

    pub(super) fn refresh_used(&mut self) {
        #[cfg(test)]
        if matches!(self.test_roster, quick::TestRoster::InMemory) {
            return;
        }
        if self.local {
            self.used = crate::claude_accounts::limits::used_in_memory();
        }
    }

    pub(super) fn summary_profile(&self) -> Option<String> {
        if !self.local {
            return None;
        }
        let saved = (!self.selected.is_empty()).then_some(self.selected.as_str());
        crate::claude_accounts::limits::select_profile(&self.names, saved, &self.used)
    }

    fn refresh_with(
        &mut self,
        load: impl FnOnce()
            -> std::collections::BTreeMap<String, crate::claude_accounts::limits::Limits>,
    ) {
        if self.local {
            self.limits = load();
            self.refreshed = Some(std::time::Instant::now());
        }
    }

    pub(super) fn open(&mut self) {
        self.load_roster(false, quick::StatusPolicy::ConsumeUnread);
        self.refresh_used();
        #[cfg(unix)]
        {
            let overview = self.summary_profile();
            if let Some(live) = &mut self.live {
                live.sync_overview_profile(overview.as_deref());
                live.open(&self.names, &self.identities, std::time::SystemTime::now());
            }
        }
        self.focus = self.focus.min(self.max_focus());
        if self.local {
            self.details.request(false);
        }
    }

    pub(super) fn reload(&mut self) {
        self.controls.clear_message();
        self.load_roster(true, quick::StatusPolicy::Clear);
        self.refresh_limits();
        self.refresh_used();
        #[cfg(unix)]
        {
            let overview = self.summary_profile();
            if let Some(live) = &mut self.live {
                let now = std::time::SystemTime::now();
                if live.is_open() {
                    live.sync_overview_profile(overview.as_deref());
                    live.refresh(&self.names, &self.identities, now);
                } else if live.is_active() {
                    live.refresh_overview(overview.as_deref(), &self.identities, now);
                }
            }
        }
        if self.local {
            self.request_open_view_details();
            self.reprobe_session_reminder_now();
        }
    }

    pub(super) fn clock_now(&self) -> std::time::SystemTime {
        #[cfg(test)]
        if let Some(now) = self.test_now {
            return now;
        }
        std::time::SystemTime::now()
    }

    pub(super) fn refresh_if_due(&mut self) -> Option<SwitchOrigin> {
        self.refresh_if_due_at(self.clock_now())
    }

    pub(super) fn refresh_if_due_at(&mut self, now: std::time::SystemTime) -> Option<SwitchOrigin> {
        self.details.poll();
        self.refresh_used();
        #[cfg(unix)]
        {
            let reloaded_for_unknown = self.maybe_reload_unknown_used();
            self.poll_live_at(now);
            if let (Some(live), Some(details)) = (
                &mut self.live,
                self.details.live_accounts(&self.names, &self.identities),
            ) {
                for (name, account) in details {
                    live.reconcile_account(
                        &name,
                        account.as_ref(),
                        self.details.sequence(&name).unwrap_or(0),
                    );
                }
            }
            self.poll_overview_details_after_live(now, reloaded_for_unknown);
        }
        #[cfg(not(unix))]
        let _ = now;
        self.poll_action();
        let open_usage = self.poll_in_place();
        self.poll_session_reminder_at(now);
        self.sync_limit_notices_at(now);
        if self.local
            && self
                .refreshed
                .is_none_or(|time| time.elapsed().as_secs() >= 30)
        {
            self.refresh_limits();
        }
        open_usage
    }

    pub(super) fn close(&mut self) {
        #[cfg(unix)]
        {
            let overview = self.summary_profile();
            if let Some(live) = &mut self.live {
                live.sync_overview_profile(overview.as_deref());
                live.close();
            }
        }
    }

    pub(super) fn shutdown(&mut self) {
        self.stop_session_switch();
        self.shutdown_session_reminder();
        self.details.cancel();
        #[cfg(unix)]
        if let Some(live) = &mut self.live {
            live.shutdown();
        }
    }

    pub(super) fn enter(&mut self) {
        self.load_roster(true, quick::StatusPolicy::Clear);
        self.refresh_used();
    }

    pub(super) fn start_monitor_once_at(&mut self, now: std::time::SystemTime) {
        #[cfg(unix)]
        {
            if !self.local || self.monitor_started {
                return;
            }
            self.monitor_started = true;
            self.record_seen_unknown_used();
            let overview = self.summary_profile();
            if let Some(live) = &mut self.live {
                live.start_overview(overview.as_deref(), &self.identities, now);
            }
            if let Some(name) = overview.as_deref() {
                self.request_overview_profile_details(name, false);
            }
        }
        #[cfg(not(unix))]
        let _ = now;
    }

    pub(super) fn reload_overview(&mut self) {
        self.reload_overview_at(std::time::SystemTime::now());
    }

    pub(super) fn reload_overview_at(&mut self, now: std::time::SystemTime) {
        if !self.local {
            return;
        }
        self.load_roster(false, quick::StatusPolicy::PreserveUnread);
        self.refresh_used();
        #[cfg(unix)]
        {
            let overview = self.summary_profile();
            if let Some(live) = &mut self.live {
                live.refresh_overview(overview.as_deref(), &self.identities, now);
            }
            if let Some(name) = overview.as_deref() {
                self.request_overview_profile_details(name, true);
            }
        }
        self.reprobe_session_reminder_now();
    }

    pub(super) fn stop_live_usage_for_profile(&mut self, name: &str) {
        #[cfg(unix)]
        if let Some(live) = &mut self.live {
            live.stop_profile(name);
        }
        #[cfg(not(unix))]
        let _ = name;
    }

    pub(super) fn set_live_blocked_profile(&mut self, name: Option<&str>) {
        #[cfg(unix)]
        if let Some(live) = &mut self.live {
            live.set_blocked_profile(name);
        }
        #[cfg(not(unix))]
        let _ = name;
    }

    pub(super) fn discard_live_usage_after_login(&mut self, name: &str) {
        #[cfg(unix)]
        if let Some(live) = &mut self.live {
            live.discard_after_login(name);
        }
        #[cfg(not(unix))]
        let _ = name;
    }

    pub(super) fn pause_live_usage(&mut self) {
        #[cfg(unix)]
        if let Some(live) = &mut self.live {
            live.pause();
        }
    }

    pub(super) fn resume_live_usage(&mut self) {
        #[cfg(unix)]
        {
            let overview = self.summary_profile();
            if let Some(live) = &mut self.live {
                live.set_blocked_profile(None);
                live.resume(
                    overview.as_deref(),
                    &self.names,
                    &self.identities,
                    std::time::SystemTime::now(),
                );
            }
        }
    }

    #[cfg(test)]
    pub(super) fn has_live_usage(&self) -> bool {
        #[cfg(unix)]
        {
            self.live.is_some()
        }
        #[cfg(not(unix))]
        {
            false
        }
    }

    #[cfg(all(test, unix))]
    pub(super) fn live_active_workers(&self) -> usize {
        self.live
            .as_ref()
            .map_or(0, live_usage::LiveUsage::active_workers)
    }

    #[cfg(all(test, unix))]
    pub(super) fn expire_overview_details_cooldown(&mut self) {
        let by = std::time::Duration::from_secs(30);
        if let Some(at) = &mut self.overview_auto_at {
            *at -= by;
        }
        for at in self.overview_profile_checked_at.values_mut() {
            *at -= by;
        }
    }

    fn load_roster(&mut self, clamp_panes: bool, policy: quick::StatusPolicy) -> bool {
        let held = self.held_claude_row();
        let loaded = self.load_profiles(clamp_panes, policy);
        self.hold_claude_row(held);
        self.reload_chat();
        loaded
    }

    fn load_profiles(&mut self, clamp_panes: bool, policy: quick::StatusPolicy) -> bool {
        #[cfg(unix)]
        {
            #[cfg(test)]
            if let Some(result) = self.take_test_roster() {
                return self.load_roster_policy(clamp_panes, policy, || result);
            }
            self.load_roster_policy(clamp_panes, policy, || {
                let roster = crate::claude_accounts::monitor_roster()?;
                Ok((
                    roster.names,
                    roster.identities,
                    roster.selected,
                    roster.overridden,
                ))
            })
        }
        #[cfg(not(unix))]
        {
            self.cancel();
            let _ = (clamp_panes, policy);
            false
        }
    }

    #[cfg(all(test, unix))]
    fn load_roster_with(
        &mut self,
        clamp_panes: bool,
        load: impl FnOnce() -> anyhow::Result<(
            Vec<String>,
            std::collections::BTreeMap<String, String>,
            String,
            bool,
        )>,
    ) {
        let policy = if clamp_panes {
            quick::StatusPolicy::Clear
        } else {
            quick::StatusPolicy::ConsumeUnread
        };
        self.load_roster_policy(clamp_panes, policy, load);
    }

    #[cfg(unix)]
    fn load_roster_policy(
        &mut self,
        clamp_panes: bool,
        policy: quick::StatusPolicy,
        load: impl FnOnce() -> anyhow::Result<(
            Vec<String>,
            std::collections::BTreeMap<String, String>,
            String,
            bool,
        )>,
    ) -> bool {
        self.cancel();
        if !self.local {
            return false;
        }
        self.overridden =
            std::env::var_os("CLAUDE_CONFIG_DIR").is_some_and(|value| !value.is_empty());
        let pane_offset = if self.entered || !self.names.is_empty() {
            self.focus.checked_sub(self.names.len())
        } else {
            None
        };
        self.entered = true;
        match load() {
            Ok((names, identities, selected, overridden)) => {
                let previous_selected = self.selected.clone();
                if let Some(live) = &mut self.live {
                    for (name, identity) in &self.identities {
                        if identities.get(name) != Some(identity) {
                            live.discard(name);
                        }
                    }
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
                self.on_roster_selection_changed(&previous_selected);
                self.reconcile_picker();
                true
            }
            Err(_) => {
                let previous_selected = self.selected.clone();
                self.remember_selected(&previous_selected);
                if let Some(live) = &mut self.live {
                    for name in self.identities.keys() {
                        live.discard(name);
                    }
                }
                self.names.clear();
                self.identities.clear();
                self.selected.clear();
                self.focus = pane_offset.unwrap_or(0);
                if clamp_panes {
                    self.focus = self.focus.min(self.max_focus());
                }
                self.picker = None;
                if self.overridden {
                    self.clear_session_reminder();
                }
                self.status = "Unable to load local profiles".into();
                self.plain_selection_status = false;
                self.keep_status = false;
                false
            }
        }
    }

    #[cfg(test)]
    pub(super) fn names(&self) -> &[String] {
        &self.names
    }
    #[cfg(test)]
    pub(super) fn set_test_roster(&mut self, names: &[&str], selected: &str) {
        self.names = names.iter().map(|name| (*name).to_owned()).collect();
        self.selected = selected.to_owned();
    }
    pub(super) fn confirmation_visible(&self) -> bool {
        (self.pending.is_some() && self.confirmation_visible) || self.controls.visible()
    }
    pub(super) fn confirming(&self) -> bool {
        self.pending.is_some() || self.controls.active()
    }
    pub(super) fn cancel(&mut self) {
        self.controls.cancel();
        self.pending = None;
        self.session_switch.in_place = None;
        self.confirmation_visible = false;
    }
    pub(super) fn down(&mut self) {
        if self.chat_down() {
            return;
        }
        self.focus = self.focus.saturating_add(1).min(self.max_focus());
    }
    pub(super) fn up(&mut self) {
        if self.chat_up() {
            return;
        }
        self.focus = self.focus.saturating_sub(1);
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod display_tests;

#[cfg(all(test, unix))]
mod picker_tests;

#[cfg(all(test, unix))]
mod event_tests;

#[cfg(all(test, unix))]
mod live_view_tests;

#[cfg(all(test, unix))]
mod chatgpt_view_tests;

#[cfg(all(test, unix))]
mod provider_view_tests;

#[cfg(all(test, unix))]
mod lifecycle_tests;

#[cfg(all(test, unix))]
mod overview_details_tests;

#[cfg(test)]
mod cards_tests;
