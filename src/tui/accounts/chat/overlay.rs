use super::super::Accounts;
use super::super::controls::popup;
use super::super::quick::{confirmation_area, draw_confirmation};
use super::actions::{ChatAction, ChatKind, Overlay};
use super::table::account;
use crate::codex_accounts::view::{State, override_sentence};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};

const SIGN_IN: &str = "Opens the Codex sign-in in this terminal";

impl ChatKind {
    pub(super) fn title(self, state: State) -> &'static str {
        match self {
            Self::Use => "Use this ChatGPT account?",
            Self::Add => "Add ChatGPT account and sign in?",
            Self::Login if state == State::NotSignedIn => "Sign in to ChatGPT account?",
            Self::Login => "Sign in to ChatGPT again?",
            Self::Remove => "Sign out and delete this account?",
        }
    }
}

fn render_use(action: &ChatAction, frame: &mut Frame<'_>, area: Rect) -> bool {
    let title = action.title;
    let required_height = u16::try_from(action.details.len() + 5).unwrap_or(u16::MAX);
    let popup = confirmation_area(area, required_height);
    let inner = usize::from(popup.width.saturating_sub(2));
    let dim = Style::default().fg(crate::tui::DIM_WHITE);
    let key = Style::default().fg(crate::tui::TEAL);
    let mut lines = vec![
        Line::styled(
            title,
            Style::default()
                .fg(crate::tui::WHITE)
                .add_modifier(Modifier::BOLD),
        ),
        Line::styled(action.name.clone(), key.add_modifier(Modifier::BOLD)),
    ];
    lines.extend(
        action
            .details
            .iter()
            .map(|detail| Line::styled(crate::tui::cells::ellipsize(detail, inner), dim)),
    );
    lines.push(Line::from(vec![
        Span::styled("Enter", key),
        Span::styled(" use  ", dim),
        Span::styled("Esc", key),
        Span::styled(" cancel", dim),
    ]));
    draw_confirmation(frame, popup, None, lines);
    inner >= action.name.len().max(title.len()) && popup.height >= required_height
}

impl Accounts {
    pub(super) fn confirmation_details(&self, kind: ChatKind, index: usize) -> Vec<String> {
        let Some(chat) = &self.chat else {
            return Vec::new();
        };
        let view = &chat.view;
        let row = view.rows.get(index);
        let mut details: Vec<String> = row.map(account).into_iter().collect();
        match (kind, row) {
            (ChatKind::Use, _) => {
                details.extend(self.chat_usage_detail(index, self.clock_now()));
                if let Some(selected) = &view.selected {
                    details.push(format!("Running requests finish on {selected}"));
                }
            }
            (ChatKind::Login, Some(row)) => {
                details.push(if row.state == State::NotSignedIn {
                    SIGN_IN.into()
                } else {
                    "Signs this account out first, even if you cancel later".into()
                });
                let home = &row.binding.home;
                let in_use = view.login_row().map(|login| &login.binding.home);
                if home.is_some() && in_use == Some(home) {
                    details.push("Codex requests fail until the sign-in finishes".into());
                }
            }
            (ChatKind::Remove, Some(row)) => {
                details.push("~/.codex stays in place".into());
                if view.overridden.is_none() && chat.is_selected(row) {
                    details.push("Codex requests then use default".into());
                }
            }
            (ChatKind::Add | ChatKind::Login | ChatKind::Remove, _) => {
                details.push(SIGN_IN.into());
            }
        }
        if let Some(variable) = view.overridden
            && kind != ChatKind::Use
        {
            details.push(override_sentence(variable));
        }
        details
    }

    pub(in crate::tui::accounts) fn render_chat_overlay(
        &self,
        frame: &mut Frame<'_>,
        area: Rect,
    ) -> bool {
        match &self.controls.chat {
            None => false,
            Some(Overlay::Name(input)) => {
                let result = self.chat.as_ref().and_then(|chat| chat.result.as_ref());
                let lines = [
                    "New ChatGPT account name".to_owned(),
                    format!("> {input}_"),
                    result.map(|(_, text)| text.clone()).unwrap_or_default(),
                    "Enter next  Esc cancel".into(),
                ];
                popup(frame, area, &lines, None)
            }
            Some(Overlay::Confirm(action)) if action.kind == ChatKind::Use => {
                render_use(action, frame, area)
            }
            Some(Overlay::Confirm(action)) => {
                let mut lines = vec![action.title.to_owned(), action.name.clone()];
                lines.extend(action.details.iter().cloned());
                lines.push("Enter confirm  Esc cancel".into());
                popup(frame, area, &lines, Some(&action.name))
            }
        }
    }
}
