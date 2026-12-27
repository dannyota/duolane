use super::Accounts;
use crate::monitor::snapshot::MonitorSnapshot;
use crate::tui::usage_limits::pace::{FIVE_HOUR_SECONDS, SEVEN_DAY_SECONDS};
use crate::tui::usage_limits::relative_span;
use crate::tui::{PURPLE, TEAL};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub(in crate::tui) struct CardWindow {
    pub(in crate::tui) label: &'static str,
    pub(in crate::tui) short_label: &'static str,
    pub(in crate::tui) used_percent: Option<f64>,
    pub(in crate::tui) length_secs: Option<u64>,
    pub(in crate::tui) reset_at: Option<u64>,
}

pub(in crate::tui) enum CardHeaderRight {
    None,
    Button {
        refreshing: bool,
        age: Option<(Duration, bool)>,
    },
    AgeText {
        age: Duration,
        stale: bool,
    },
    Proxy {
        age: Duration,
    },
}

pub(in crate::tui) enum CardContent {
    Windows {
        windows: [Option<CardWindow>; 2],
        reported_stale: Option<Duration>,
    },
    State {
        text: String,
        warning: bool,
    },
    Unusable(String),
}

pub(in crate::tui) struct PlanCardData {
    pub(in crate::tui) title: String,
    pub(in crate::tui) lane: ratatui::style::Color,
    pub(in crate::tui) decimals: bool,
    pub(in crate::tui) header_right: CardHeaderRight,
    pub(in crate::tui) refresh_source: Option<crate::tui::mouse::CardRefresh>,
    pub(in crate::tui) content: CardContent,
    pub(in crate::tui) extra_line: Option<String>,
}

fn elapsed(now: SystemTime, then: SystemTime) -> Duration {
    now.duration_since(then).unwrap_or_default()
}

fn valid_percent(value: Option<f64>) -> Option<f64> {
    value.filter(|v| v.is_finite() && (0.0..=100.0).contains(v))
}

fn codex_labels(minutes: Option<u64>, fallback: &'static str) -> (&'static str, &'static str) {
    match minutes {
        Some(300) => ("5h", "5h"),
        Some(10_080) => ("week", "wk"),
        _ => (fallback, fallback),
    }
}

fn is_codex_quota_stale(quota: &crate::monitor::CodexQuotaSnapshot, now: SystemTime) -> bool {
    let Ok(age) = now.duration_since(quota.observed_at) else {
        return true;
    };
    let now_secs = now.duration_since(UNIX_EPOCH).ok().map(|v| v.as_secs());
    age >= Duration::from_secs(900)
        || [quota.primary.as_ref(), quota.secondary.as_ref()]
            .into_iter()
            .flatten()
            .any(|window| {
                window
                    .reset_at
                    .filter(|v| (1..=253_402_300_799).contains(v))
                    .zip(now_secs)
                    .is_some_and(|(reset, now)| reset <= now)
            })
}

fn api_key_request_count(snapshot: &MonitorSnapshot) -> usize {
    let is_api_key = |source: Option<&str>| {
        source.is_some_and(|label| label == "api key" || label.starts_with("api key (from "))
    };
    let active = snapshot
        .active
        .iter()
        .filter(|row| is_api_key(row.codex_source.as_deref()))
        .count();
    let recent = snapshot
        .recent
        .iter()
        .filter(|row| is_api_key(row.codex_source.as_deref()))
        .count();
    active + recent
}

fn codex_reported_card(snapshot: &MonitorSnapshot, now: SystemTime, extra: String) -> PlanCardData {
    let quota = snapshot
        .codex_quota
        .as_ref()
        .filter(|q| now.duration_since(q.observed_at).is_ok());
    let has_window = quota.is_some_and(|q| {
        [q.primary.as_ref(), q.secondary.as_ref()]
            .into_iter()
            .flatten()
            .any(|w| valid_percent(w.used_percent).is_some())
    });
    if let Some(quota) = quota.filter(|_| has_window) {
        let age = elapsed(now, quota.observed_at);
        let stale = is_codex_quota_stale(quota, now);
        let map_window = |window: Option<&crate::monitor::CodexQuotaWindow>,
                          fallback: &'static str| {
            window.map(|w| {
                let (label, short_label) = codex_labels(w.window_minutes, fallback);
                let length_secs = w
                    .window_minutes
                    .filter(|n| (1..=525_600_000).contains(n))
                    .and_then(|n| n.checked_mul(60));
                CardWindow {
                    label,
                    short_label,
                    used_percent: valid_percent(w.used_percent),
                    length_secs,
                    reset_at: w.reset_at,
                }
            })
        };
        PlanCardData {
            title: "Codex".into(),
            lane: TEAL,
            decimals: true,
            header_right: CardHeaderRight::AgeText { age, stale },
            refresh_source: None,
            content: CardContent::Windows {
                windows: [
                    map_window(quota.primary.as_ref(), "Primary"),
                    map_window(quota.secondary.as_ref(), "Secondary"),
                ],
                reported_stale: stale.then_some(age),
            },
            extra_line: Some(extra),
        }
    } else {
        PlanCardData {
            title: "Codex".into(),
            lane: TEAL,
            decimals: true,
            header_right: CardHeaderRight::None,
            refresh_source: None,
            content: CardContent::State {
                text: "Unknown".into(),
                warning: false,
            },
            extra_line: Some(extra),
        }
    }
}

impl Accounts {
    pub(in crate::tui) fn claude_card(&self, now: SystemTime) -> PlanCardData {
        if !self.local {
            return PlanCardData {
                title: "Claude".into(),
                lane: PURPLE,
                decimals: false,
                header_right: CardHeaderRight::None,
                refresh_source: None,
                content: CardContent::State {
                    text: "Unknown".into(),
                    warning: false,
                },
                extra_line: None,
            };
        }
        #[cfg(unix)]
        {
            self.claude_card_local(now)
        }
        #[cfg(not(unix))]
        {
            let _ = now;
            PlanCardData {
                title: "Claude".into(),
                lane: PURPLE,
                decimals: false,
                header_right: CardHeaderRight::None,
                refresh_source: None,
                content: CardContent::State {
                    text: "Unknown".into(),
                    warning: false,
                },
                extra_line: None,
            }
        }
    }

    pub(in crate::tui) fn codex_card(
        &self,
        snapshot: &MonitorSnapshot,
        now: SystemTime,
    ) -> PlanCardData {
        let requests = api_key_request_count(snapshot);
        let extra = format!("API key requests {requests} · outside the plan");
        if !self.local {
            return codex_reported_card(snapshot, now, extra);
        }
        #[cfg(unix)]
        {
            let extra = self.other_accounts(requests, now).unwrap_or(extra);
            self.name_login_in_use(self.codex_card_local(now, extra))
        }
        #[cfg(not(unix))]
        {
            codex_reported_card(snapshot, now, extra)
        }
    }

    #[cfg(unix)]
    fn claude_card_local(&self, now: SystemTime) -> PlanCardData {
        use super::live_usage::CardRow;

        let Some(name) = self.summary_profile() else {
            return PlanCardData {
                title: "Claude".into(),
                lane: PURPLE,
                decimals: false,
                header_right: CardHeaderRight::None,
                refresh_source: None,
                content: CardContent::State {
                    text: "not checked".into(),
                    warning: false,
                },
                extra_line: None,
            };
        };
        let title = format!("Claude · {}", crate::text::terminal_text(&name));
        let details = self.details.live_accounts(&self.names, &self.identities);
        let detail_account = details
            .as_ref()
            .and_then(|map| map.get(&name))
            .and_then(Option::as_ref);
        let live_account = self.live.as_ref().and_then(|live| {
            live.account_for_identity(&name, self.identities.get(&name).map(String::as_str))
        });
        let extra_line =
            self.claude_extra_line(&name, detail_account, live_account, details.as_ref(), now);
        let row = self
            .live
            .as_ref()
            .map_or(CardRow::Unknown, |live| live.card_claude(&name, now));
        let row = match row {
            CardRow::Fresh {
                observed,
                refreshing: true,
                ..
            } if self.newer_reading(&name, observed, now) => CardRow::Refreshing,
            row => row,
        };
        let (header_right, content) = match row {
            CardRow::Fresh {
                value,
                account,
                observed,
                identity,
                refreshing,
            } => {
                let verified = self.identities.get(&name).map(String::as_str)
                    == identity.as_deref()
                    && detail_account == Some(&account);
                if verified {
                    let age = elapsed(now, observed);
                    let header_right = CardHeaderRight::Button {
                        refreshing,
                        age: Some((age, false)),
                    };
                    let content = if value.five_hour.is_none() && value.seven_day.is_none() {
                        CardContent::State {
                            text: "no limits reported".into(),
                            warning: false,
                        }
                    } else {
                        let map_win =
                            |window: Option<crate::claude_accounts::live_usage::LiveWindow>,
                             label: &'static str,
                             short_label: &'static str,
                             length_secs: u64| {
                                window.map(|w| CardWindow {
                                    label,
                                    short_label,
                                    used_percent: Some(f64::from(w.used_percent)),
                                    length_secs: Some(length_secs),
                                    reset_at: w
                                        .resets_at
                                        .and_then(|reset| u64::try_from(reset.as_second()).ok()),
                                })
                            };
                        CardContent::Windows {
                            windows: [
                                map_win(value.five_hour, "5h", "5h", FIVE_HOUR_SECONDS),
                                map_win(value.seven_day, "week", "wk", SEVEN_DAY_SECONDS),
                            ],
                            reported_stale: None,
                        }
                    };
                    (header_right, content)
                } else if refreshing {
                    (
                        CardHeaderRight::Button {
                            refreshing: true,
                            age: None,
                        },
                        CardContent::State {
                            text: "refreshing".into(),
                            warning: false,
                        },
                    )
                } else {
                    (
                        CardHeaderRight::Button {
                            refreshing: false,
                            age: None,
                        },
                        CardContent::State {
                            text: "not checked".into(),
                            warning: false,
                        },
                    )
                }
            }
            CardRow::Refreshing => (
                CardHeaderRight::Button {
                    refreshing: true,
                    age: None,
                },
                CardContent::State {
                    text: "refreshing".into(),
                    warning: false,
                },
            ),
            CardRow::Stale { age } => (
                CardHeaderRight::Button {
                    refreshing: false,
                    age: Some((age, true)),
                },
                CardContent::State {
                    text: format!("stale {}", relative_span(age.as_secs())),
                    warning: true,
                },
            ),
            CardRow::Failed(error) => (
                CardHeaderRight::Button {
                    refreshing: false,
                    age: None,
                },
                CardContent::State {
                    text: format!("unknown · {error}"),
                    warning: false,
                },
            ),
            CardRow::Unknown => (
                CardHeaderRight::Button {
                    refreshing: false,
                    age: None,
                },
                CardContent::State {
                    text: "not checked".into(),
                    warning: false,
                },
            ),
        };
        let (header_right, content) = self
            .reading_card(&name, now)
            .unwrap_or((header_right, content));
        let refresh_source = matches!(
            header_right,
            CardHeaderRight::Button { .. } | CardHeaderRight::Proxy { .. }
        )
        .then_some(crate::tui::mouse::CardRefresh::Claude(name));
        PlanCardData {
            title,
            lane: PURPLE,
            decimals: false,
            header_right,
            refresh_source,
            content,
            extra_line,
        }
    }

    #[cfg(unix)]
    fn claude_extra_line(
        &self,
        card_name: &str,
        detail_account: Option<&crate::claude_accounts::live_usage::LiveAccount>,
        live_account: Option<&crate::claude_accounts::live_usage::LiveAccount>,
        details: Option<
            &std::collections::BTreeMap<
                String,
                Option<crate::claude_accounts::live_usage::LiveAccount>,
            >,
        >,
        now: SystemTime,
    ) -> Option<String> {
        use super::live_usage::CardRow;

        let mut other_count = 0usize;
        let mut best: Option<(&str, u8, Option<String>)> = None;
        let live = self.live.as_ref();
        let resolved = self.resolved(now);
        let counted = |account: &crate::claude_accounts::live_usage::LiveAccount| {
            detail_account != Some(account) && live_account != Some(account)
        };
        for name in &self.names {
            if name == card_name {
                continue;
            }
            other_count += 1;
            let found = if let Some(shown) = resolved.get(name) {
                shown.week(now).filter(|_| counted(&shown.account))
            } else if let Some(live) = live
                && let CardRow::Fresh {
                    value,
                    account,
                    identity,
                    refreshing: false,
                    ..
                } = live.card_claude(name, now)
            {
                let verified = self.identities.get(name).map(String::as_str) == identity.as_deref()
                    && details.and_then(|map| map.get(name)) == Some(&Some(account.clone()));
                value
                    .seven_day
                    .filter(|_| verified && counted(&account))
                    .map(|week| (week.used_percent, None))
            } else {
                None
            };
            let Some((used, mark)) = found else {
                continue;
            };
            if best.as_ref().is_none_or(|(_, most, _)| used > *most) {
                best = Some((name.as_str(), used, mark));
            }
        }
        if other_count == 0 {
            return None;
        }
        if let Some((profile, used, mark)) = best {
            let profile = crate::text::terminal_text(profile);
            let (extreme, pct) = if self.display.is_left() {
                ("lowest", format!("{}% left", 100u8.saturating_sub(used)))
            } else {
                ("fullest", format!("{used}%"))
            };
            let mark = mark.map(|mark| format!("{mark} · ")).unwrap_or_default();
            Some(format!(
                "{other_count} more · {mark}{extreme} week {pct} {profile}"
            ))
        } else {
            Some(format!("{other_count} more profiles · none fresh"))
        }
    }

    #[cfg(unix)]
    fn codex_card_local(&self, now: SystemTime, extra: String) -> PlanCardData {
        use super::live_usage::CardRow;
        use crate::providers::codex::live_usage::LiveChatGptFailure;

        let current_tag = self
            .chat_monitor
            .as_ref()
            .filter(|_| !self.chat_loaded())
            .and_then(|m| m.codex_quota_account_tag());
        let row = self.live.as_ref().map_or(CardRow::Unknown, |live| {
            live.card_chatgpt(current_tag.as_deref(), now)
        });
        let (header_right, content) = match row {
            CardRow::Fresh {
                value,
                observed,
                refreshing,
                ..
            } => {
                let age = elapsed(now, observed);
                let has_window = [value.primary.as_ref(), value.secondary.as_ref()]
                    .into_iter()
                    .flatten()
                    .any(|w| valid_percent(w.used_percent).is_some());
                let header_right = CardHeaderRight::Button {
                    refreshing,
                    age: Some((age, false)),
                };
                if has_window {
                    let map_win =
                        |window: Option<crate::providers::codex::live_usage::LiveChatGptWindow>,
                         fallback: &'static str| {
                            window.map(|w| {
                                let minutes = (w.window_seconds > 0 && w.window_seconds % 60 == 0)
                                    .then_some(w.window_seconds / 60);
                                let (label, short_label) = codex_labels(minutes, fallback);
                                CardWindow {
                                    label,
                                    short_label,
                                    used_percent: valid_percent(w.used_percent),
                                    length_secs: (w.window_seconds > 0).then_some(w.window_seconds),
                                    reset_at: Some(w.reset_at),
                                }
                            })
                        };
                    (
                        header_right,
                        CardContent::Windows {
                            windows: [
                                map_win(value.primary, "Primary"),
                                map_win(value.secondary, "Secondary"),
                            ],
                            reported_stale: None,
                        },
                    )
                } else {
                    (
                        header_right,
                        CardContent::State {
                            text: "Unknown".into(),
                            warning: false,
                        },
                    )
                }
            }
            CardRow::Refreshing => (
                CardHeaderRight::Button {
                    refreshing: true,
                    age: None,
                },
                CardContent::State {
                    text: "refreshing".into(),
                    warning: false,
                },
            ),
            CardRow::Stale { age } => (
                CardHeaderRight::Button {
                    refreshing: false,
                    age: Some((age, true)),
                },
                CardContent::State {
                    text: format!("stale {}", relative_span(age.as_secs())),
                    warning: true,
                },
            ),
            CardRow::Failed(LiveChatGptFailure::NotConfigured) => (
                CardHeaderRight::None,
                CardContent::State {
                    text: "Unknown".into(),
                    warning: false,
                },
            ),
            CardRow::Failed(error) => (
                CardHeaderRight::Button {
                    refreshing: false,
                    age: None,
                },
                CardContent::State {
                    text: error
                        .reason()
                        .map_or_else(|| "Unknown".into(), |reason| format!("unknown · {reason}")),
                    warning: false,
                },
            ),
            CardRow::Unknown => {
                if self.chat_configured {
                    (
                        CardHeaderRight::Button {
                            refreshing: false,
                            age: None,
                        },
                        CardContent::State {
                            text: "not checked".into(),
                            warning: false,
                        },
                    )
                } else {
                    (
                        CardHeaderRight::None,
                        CardContent::State {
                            text: "Unknown".into(),
                            warning: false,
                        },
                    )
                }
            }
        };
        let refresh_source = matches!(header_right, CardHeaderRight::Button { .. })
            .then_some(crate::tui::mouse::CardRefresh::Codex);
        PlanCardData {
            title: "Codex".into(),
            lane: TEAL,
            decimals: true,
            header_right,
            refresh_source,
            content,
            extra_line: Some(extra),
        }
    }
}
