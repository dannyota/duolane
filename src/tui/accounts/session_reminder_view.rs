use crate::monitor::snapshot::{MonitorSnapshot, SessionSnapshot};
use crate::tui::accounts::Accounts;
use crate::tui::accounts::notices::{clean_field, fit_notice_forms};
use crate::tui::accounts::picker::{
    FooterButton, pad, render_overlay_footer, render_overlay_frame,
};
use crate::tui::{DIM, DIM_WHITE, SELECTED_BG, TEAL, WHITE, YELLOW, cells};
use crossterm::event::KeyCode;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use std::collections::HashMap;
use std::time::SystemTime;

const MAX_ROWS: usize = 64;
const BANNER_PROJECT_MAX: usize = 16;
const OVERLAY_PROJECT_MAX: usize = 22;
const SESSION_WIDTH: usize = 8;
const AGE_WIDTH: usize = 6;
const MIN_OVERLAY_WIDTH: u16 = 47;
const MIN_OVERLAY_HEIGHT: u16 = 6;

const OVERLAY_FOOTER: [FooterButton; 3] = [
    FooterButton::bracketed("S", " Switch and resume", "  ", KeyCode::Char('s')),
    FooterButton::full("D", " dismiss", "  ", KeyCode::Char('d')),
    FooterButton::full("Esc", " close", "", KeyCode::Esc),
];

pub(super) struct ActiveReminder {
    pub(super) profile: String,
    pub(super) sessions: Vec<String>,
    pub(super) focused_uuid: Option<String>,
    pub(super) focused_index: usize,
    pub(super) first: usize,
    pub(super) overlay_open: bool,
    pub(super) drawn_order: Vec<String>,
    pub(super) drawn_focused_uuid: Option<String>,
    pub(super) drawn_rows: Vec<(Rect, String)>,
    pub(super) drawn_buttons: Vec<(Rect, KeyCode)>,
    pub(super) drawn_size: (u16, u16),
}

impl ActiveReminder {
    pub(super) fn new(profile: String, sessions: Vec<String>) -> Self {
        Self {
            profile,
            sessions,
            focused_uuid: None,
            focused_index: 0,
            first: 0,
            overlay_open: false,
            drawn_order: Vec::new(),
            drawn_focused_uuid: None,
            drawn_rows: Vec::new(),
            drawn_buttons: Vec::new(),
            drawn_size: (0, 0),
        }
    }

    pub(super) fn update_sessions(&mut self, new_sessions: Vec<String>) {
        self.sessions = new_sessions;
        if self
            .focused_uuid
            .as_deref()
            .is_some_and(|uuid| !self.sessions.iter().any(|item| item == uuid))
        {
            self.focused_uuid = None;
        }
    }

    fn reconcile_rows(&mut self, snapshot: &MonitorSnapshot, now: SystemTime) -> Vec<ReminderRow> {
        let rows = build_rows(&self.sessions, snapshot, now);
        if rows.is_empty() {
            self.focused_uuid = None;
            self.focused_index = 0;
            return rows;
        }
        if let Some(pos) = self
            .focused_uuid
            .as_deref()
            .and_then(|uuid| rows.iter().position(|row| row.session == uuid))
        {
            self.focused_index = pos;
        } else {
            let clamped = self.focused_index.min(rows.len() - 1);
            self.focused_index = clamped;
            self.focused_uuid = Some(rows[clamped].session.clone());
        }
        rows
    }

    fn clear_drawn(&mut self) {
        self.drawn_order.clear();
        self.drawn_focused_uuid = None;
        self.drawn_rows.clear();
        self.drawn_buttons.clear();
        self.drawn_size = (0, 0);
    }

    pub(super) fn open_overlay(&mut self) {
        self.overlay_open = true;
        self.clear_drawn();
    }

    pub(super) fn close_overlay(&mut self) {
        self.overlay_open = false;
        self.clear_drawn();
    }

    pub(super) fn step_focus(
        &mut self,
        forward: bool,
        snapshot: &MonitorSnapshot,
        now: SystemTime,
    ) {
        let Some(anchor_uuid) = self.drawn_focused_uuid.as_deref() else {
            return;
        };
        let Some(anchor) = self.drawn_order.iter().position(|uuid| uuid == anchor_uuid) else {
            return;
        };
        let rows = build_rows(&self.sessions, snapshot, now);
        let candidate = if forward {
            self.drawn_order[anchor + 1..].iter().find_map(|uuid| {
                rows.iter()
                    .position(|row| row.session == *uuid)
                    .map(|pos| (pos, uuid.clone()))
            })
        } else {
            self.drawn_order[..anchor].iter().rev().find_map(|uuid| {
                rows.iter()
                    .position(|row| row.session == *uuid)
                    .map(|pos| (pos, uuid.clone()))
            })
        };
        if let Some((pos, uuid)) = candidate {
            self.focused_index = pos;
            self.focused_uuid = Some(uuid.clone());
            self.drawn_focused_uuid = Some(uuid);
        }
    }

    pub(super) fn focus_drawn_row(
        &mut self,
        uuid: &str,
        snapshot: &MonitorSnapshot,
        now: SystemTime,
    ) {
        if !self.drawn_order.iter().any(|item| item == uuid) {
            return;
        }
        let rows = build_rows(&self.sessions, snapshot, now);
        if let Some(pos) = rows.iter().position(|row| row.session == uuid) {
            self.focused_index = pos;
            self.focused_uuid = Some(uuid.to_owned());
            self.drawn_focused_uuid = Some(uuid.to_owned());
        }
    }

    pub(super) fn take_switch_target(
        &mut self,
        snapshot: &MonitorSnapshot,
        now: SystemTime,
    ) -> Option<(String, Option<String>, String)> {
        let focused = self.drawn_focused_uuid.as_deref()?;
        let rows = build_rows(&self.sessions, snapshot, now);
        let row = rows.into_iter().find(|row| row.session == focused)?;
        let profile = self.profile.clone();
        self.close_overlay();
        Some((row.session, row.raw_project, profile))
    }
}

pub(super) struct ReminderRow {
    pub(super) session: String,
    pub(super) short_id: String,
    pub(super) raw_project: Option<String>,
    pub(super) project: String,
    pub(super) last_seen: Option<SystemTime>,
    pub(super) age: String,
}

pub(in crate::tui::accounts::session_reminder) fn build_rows(
    sessions: &[String],
    snapshot: &MonitorSnapshot,
    now: SystemTime,
) -> Vec<ReminderRow> {
    let mut by_uuid: HashMap<String, &SessionSnapshot> = HashMap::new();
    for item in &snapshot.sessions {
        let Some(canonical) = item
            .session_id
            .as_deref()
            .and_then(crate::intercept::canonical_session)
        else {
            continue;
        };
        match by_uuid.get(&canonical) {
            Some(existing) if existing.last_seen >= item.last_seen => {}
            _ => {
                by_uuid.insert(canonical, item);
            }
        }
    }
    let mut rows: Vec<ReminderRow> = sessions
        .iter()
        .map(|uuid| {
            let snap = by_uuid.get(uuid).copied();
            let short_id: String = uuid.chars().take(SESSION_WIDTH).collect();
            let raw_project = snap.and_then(|item| item.project.clone());
            let project = crate::tui::accounts::session_switch::label(raw_project.as_deref(), uuid);
            let last_seen = snap.map(|item| item.last_seen);
            let age = last_seen.map_or_else(
                || "-".to_owned(),
                |seen| {
                    let secs = now.duration_since(seen).unwrap_or_default().as_secs();
                    crate::claude_accounts::roster::span(secs)
                },
            );
            ReminderRow {
                session: uuid.clone(),
                short_id,
                raw_project,
                project,
                last_seen,
                age,
            }
        })
        .collect();
    rows.sort_by(|a, b| match (a.last_seen, b.last_seen) {
        (Some(ta), Some(tb)) => tb.cmp(&ta).then_with(|| a.session.cmp(&b.session)),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => a.session.cmp(&b.session),
    });
    rows.truncate(MAX_ROWS);
    rows
}

fn format_reminder_banner(profile: &str, rows: &[ReminderRow], width: usize) -> Line<'static> {
    let budget = width.saturating_sub(1);
    let yellow = Style::default().fg(YELLOW);
    let teal = Style::default().fg(TEAL);
    let text = Style::default().fg(DIM_WHITE);
    let prev = clean_field(profile);
    let count = rows.len();
    let noun = if count == 1 { "session" } else { "sessions" };
    let head = format!(" {count} {noun} still on {prev}");

    let mut items: Vec<String> = rows
        .iter()
        .take(2)
        .map(|row| {
            format!(
                "{} {}",
                cells::ellipsize(&row.project, BANNER_PROJECT_MAX),
                row.age
            )
        })
        .collect();
    if count > 2 {
        items.push(format!("+{}", count - 2));
    }
    let with_items = vec![
        Span::styled("!", yellow),
        Span::styled(format!("{head} ({}) · ", items.join(", ")), text),
        Span::styled("o", teal),
        Span::styled(" switch", text),
    ];
    let compact = vec![
        Span::styled("!", yellow),
        Span::styled(format!("{head} · "), text),
        Span::styled("o", teal),
        Span::styled(" switch", text),
    ];
    let fallback_text = format!("!{head} · o switch");
    let clipped = cells::ellipsize(&fallback_text, budget);
    let fallback = if let Some(rest) = clipped.strip_prefix('!') {
        Line::from(vec![
            Span::raw(" "),
            Span::styled("!", yellow),
            Span::styled(rest.to_owned(), text),
        ])
    } else {
        Line::from(vec![Span::raw(" "), Span::styled(clipped, yellow)])
    };
    fit_notice_forms(vec![with_items, compact], None, fallback, width)
}

pub(super) fn render_overlay(
    active: &mut ActiveReminder,
    frame: &mut ratatui::Frame<'_>,
    area: Rect,
    snapshot: &MonitorSnapshot,
    now: SystemTime,
) -> bool {
    if area.width < MIN_OVERLAY_WIDTH || area.height < MIN_OVERLAY_HEIGHT {
        active.close_overlay();
        return true;
    }
    let rows = active.reconcile_rows(snapshot, now);
    if rows.is_empty() {
        return false;
    }
    let title_text = format!(" Sessions on {} ", clean_field(&active.profile));
    let title = cells::ellipsize(&title_text, usize::from(area.width.saturating_sub(2)));
    let project_width = rows
        .iter()
        .map(|row| cells::display_width(&row.project))
        .chain([7])
        .max()
        .unwrap_or(7)
        .min(OVERLAY_PROJECT_MAX);
    let row_content = 1 + project_width + 2 + SESSION_WIDTH + 2 + AGE_WIDTH + 1;
    let footer_width = OVERLAY_FOOTER
        .iter()
        .map(|item| item.width())
        .sum::<usize>();
    let inner_width = row_content
        .max(footer_width + 2)
        .max(cells::display_width(&title))
        .min(usize::from(area.width.saturating_sub(2)));
    let width =
        (inner_width + 2).clamp(usize::from(MIN_OVERLAY_WIDTH), usize::from(area.width)) as u16;
    let height = ((rows.len() + 5) as u16).min(area.height);
    let chrome = render_overlay_frame(frame, area, width, height, &title);
    let dim = Style::default().fg(DIM);
    let header = format!(
        " {}  {}  {}",
        pad("PROJECT", project_width),
        pad("SESSION", SESSION_WIDTH),
        pad("AGE", AGE_WIDTH)
    );
    let mut lines = vec![Line::from(Span::styled(header, dim))];
    let visible = usize::from(chrome.body.height.saturating_sub(1));
    let mut first = active.first;
    if visible == 0 {
        first = 0;
    } else {
        first = first.min(rows.len().saturating_sub(visible));
        if active.focused_index < first {
            first = active.focused_index;
        } else if active.focused_index >= first + visible {
            first = active.focused_index + 1 - visible;
        }
    }
    let mut drawn_rows = Vec::new();
    for (offset, row) in rows.iter().skip(first).take(visible).enumerate() {
        let row_index = first + offset;
        let row_style = if row_index == active.focused_index {
            Style::default().bg(SELECTED_BG)
        } else {
            Style::default()
        };
        let y = chrome.body.y + lines.len() as u16;
        drawn_rows.push((
            Rect::new(chrome.inner.x, y, chrome.inner.width, 1),
            row.session.clone(),
        ));
        lines.push(
            Line::from(vec![
                Span::raw(" "),
                Span::styled(pad(&row.project, project_width), Style::default().fg(WHITE)),
                Span::raw("  "),
                Span::styled(pad(&row.short_id, SESSION_WIDTH), Style::default().fg(TEAL)),
                Span::raw("  "),
                Span::styled(pad(&row.age, AGE_WIDTH), Style::default().fg(DIM_WHITE)),
            ])
            .style(row_style),
        );
    }
    frame.render_widget(Paragraph::new(lines), chrome.body);
    let drawn_buttons =
        render_overlay_footer(frame, chrome.inner, chrome.footer_y, &OVERLAY_FOOTER);
    active.first = first;
    active.drawn_order = rows.iter().map(|row| row.session.clone()).collect();
    active.drawn_focused_uuid = active.focused_uuid.clone();
    active.drawn_rows = drawn_rows;
    active.drawn_buttons = drawn_buttons;
    active.drawn_size = (area.width, area.height);
    true
}

impl Accounts {
    pub(in crate::tui) fn render_session_reminder_banner(
        &self,
        snapshot: &MonitorSnapshot,
        width: usize,
        now: SystemTime,
    ) -> Option<Line<'static>> {
        if !self.has_session_reminder() || width == 0 {
            return None;
        }
        let active = self.session_reminder.active.as_ref()?;
        let rows = build_rows(&active.sessions, snapshot, now);
        if rows.is_empty() {
            return None;
        }
        Some(format_reminder_banner(&active.profile, &rows, width))
    }
}
