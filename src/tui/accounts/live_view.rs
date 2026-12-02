use super::Accounts;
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
        self.names
            .iter()
            .filter_map(|name| {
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
                    crate::tui::profile_table::RowLabel { text, warning },
                ))
            })
            .collect()
    }

    #[cfg(unix)]
    pub(super) fn poll_live(&mut self) {
        let Some(live) = &mut self.live else { return };
        if live.is_open()
            && self
                .identity_checked
                .is_none_or(|at| at.elapsed() >= std::time::Duration::from_secs(1))
        {
            self.identity_checked = Some(std::time::Instant::now());
            let identities = crate::claude_accounts::monitor_roster()
                .ok()
                .map(|roster| roster.identities)
                .unwrap_or_default();
            let mut changed = false;
            for name in &self.names {
                if self.identities.get(name) != identities.get(name) {
                    live.discard(name);
                    changed = true;
                }
            }
            self.identities = identities;
            live.set_identities(&self.identities);
            if changed {
                self.details.request(true);
            }
        }
        live.tick(SystemTime::now());
    }
    #[cfg(not(unix))]
    pub(super) fn usage_limits(&self, _: SystemTime) -> BTreeMap<String, Limits> {
        BTreeMap::new()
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
}
