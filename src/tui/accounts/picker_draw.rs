use super::{
    BAR, Cells, Drawn, FooterButton, Provider, Section, SwitchRow, bar, name_color, pad,
    render_overlay_footer, render_overlay_frame,
};
use crate::text::terminal_text;
use crate::tui::accounts::Accounts;
use crate::tui::usage_limits::display::UsageDisplay;
use crate::tui::{DIM, DIM_WHITE, SELECTED_BG, TEAL, YELLOW, cells};
use crossterm::event::KeyCode;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

const WINDOW: usize = BAR + 5;
const NAME_MAX: usize = 16;
const ACCOUNT_MAX: usize = 28;
const ENTER: FooterButton = FooterButton::plain("Enter", " use  ", KeyCode::Enter);
const TAB: FooterButton = FooterButton::plain("Tab", " provider  ", KeyCode::Tab);
const SIGN_IN: FooterButton = FooterButton::plain("L", " sign in  ", KeyCode::Char('l'));
const ADD: FooterButton = FooterButton::plain("A", " add  ", KeyCode::Char('a'));
const MANAGE: FooterButton = FooterButton::plain("M", " manage  ", KeyCode::Char('m'));
const CLOSE: FooterButton = FooterButton::plain("Esc", " close", KeyCode::Esc);
const FOOTER: [FooterButton; 5] = [ENTER, SIGN_IN, ADD, MANAGE, CLOSE];
const ALONE_FOOTER: [FooterButton; 2] = [ADD, CLOSE];
const ALONE_TEXT: &str = " Only one profile. Press A to add another.";
const MIN_HEIGHT: u16 = 6;

fn heading(provider: Provider) -> &'static str {
    match provider {
        Provider::Claude => " Claude: next duolane claude you start",
        Provider::ChatGpt => " ChatGPT: open sessions, next request",
    }
}

fn width_of(items: &[FooterButton]) -> usize {
    items.iter().map(|item| item.width()).sum()
}

fn fitted_footer(width: u16, tab: bool) -> Vec<FooterButton> {
    let mut items = vec![ENTER];
    items.extend(tab.then_some(TAB));
    items.extend([SIGN_IN, ADD, MANAGE, CLOSE]);
    for dropped in [MANAGE, ADD, SIGN_IN, TAB] {
        if width_of(&items) + 3 <= usize::from(width) {
            break;
        }
        items.retain(|item| item.code() != dropped.code());
    }
    items
}

struct Widths {
    name: usize,
    account: usize,
    slot: usize,
    shows_account: bool,
}

impl Widths {
    fn fit(sections: &[Section], room: usize) -> Self {
        let rows = || sections.iter().flat_map(|section| &section.rows);
        let name = rows()
            .map(|row| cells::display_width(&row.name))
            .chain([7])
            .max()
            .unwrap_or(7)
            .min(NAME_MAX);
        let account = rows()
            .map(|row| cells::display_width(&row.email))
            .chain([7])
            .max()
            .unwrap_or(7)
            .min(ACCOUNT_MAX);
        let min_slot = WINDOW + 2 + WINDOW;
        let shows_account = 4 + name + 2 + min_slot + 2 + account <= room;
        let max_slot = if shows_account {
            room - (4 + name + 2 + 2 + account)
        } else {
            min_slot
        };
        let slot = rows()
            .filter_map(|row| match &row.cells {
                Cells::Text {
                    text, widens: true, ..
                } => Some(cells::display_width(text)),
                _ => None,
            })
            .fold(min_slot, usize::max)
            .min(max_slot);
        Self {
            name,
            account,
            slot,
            shows_account,
        }
    }

    fn base(&self) -> usize {
        4 + self.name + 2 + self.slot
    }

    fn content(&self) -> usize {
        self.base()
            + if self.shows_account {
                2 + self.account
            } else {
                0
            }
    }

    fn header(&self, name: &str, display: UsageDisplay) -> Line<'static> {
        let mut header = format!("   {}", pad(name, self.name));
        if self.shows_account {
            header.push_str(&format!("  {}", pad("ACCOUNT", self.account)));
        }
        for window in ["5H", "WEEK"] {
            let title = format!("{window}{}", display.header_suffix());
            header.push_str(&format!("  {}", pad(&title, WINDOW)));
        }
        Line::from(Span::styled(header, Style::default().fg(DIM)))
    }

    fn row(&self, row: &SwitchRow, focused: bool, display: UsageDisplay) -> Line<'static> {
        let dim = Style::default().fg(DIM);
        let mark = if row.saved {
            Span::styled(" ✓ ", Style::default().fg(TEAL))
        } else if row.suggested {
            Span::styled(" ★ ", Style::default().fg(TEAL))
        } else {
            Span::raw("   ")
        };
        let weight = if row.saved {
            Modifier::BOLD
        } else {
            Modifier::empty()
        };
        let mut spans = vec![
            mark,
            Span::styled(
                pad(&terminal_text(&row.name), self.name),
                Style::default()
                    .fg(name_color(row.saved, row.tone))
                    .add_modifier(weight),
            ),
        ];
        if self.shows_account {
            spans.push(Span::raw("  "));
            spans.push(Span::styled(pad(&row.email, self.account), dim));
        }
        spans.push(Span::raw("  "));
        match &row.cells {
            Cells::Text { text, color, .. } => {
                spans.push(Span::styled(
                    pad(text, self.slot),
                    Style::default().fg(*color),
                ));
            }
            Cells::Bars { five, week, empty } => {
                let window = |percent: &Option<u64>, empty: &str| match percent {
                    Some(percent) => bar(*percent, BAR, display, false),
                    None => vec![Span::styled(pad(empty, WINDOW), dim)],
                };
                spans.extend(window(five, empty));
                spans.push(Span::raw("  "));
                spans.extend(window(week, "-"));
            }
        }
        let style = if focused {
            Style::default().bg(SELECTED_BG)
        } else {
            Style::default()
        };
        Line::from(spans).style(style)
    }
}

enum Entry {
    Heading(Provider, Style),
    Note(String, Style),
    Row(Provider, String, Line<'static>),
}

impl Entry {
    fn width(&self) -> usize {
        match self {
            Self::Heading(provider, _) => heading(*provider).len() + 1,
            Self::Note(text, _) => cells::display_width(text) + 1,
            Self::Row(..) => 0,
        }
    }

    fn line(&self, width: usize) -> Line<'static> {
        match self {
            Self::Heading(provider, style) => {
                Line::styled(cells::ellipsize(heading(*provider), width), *style)
            }
            Self::Note(text, style) => Line::styled(cells::ellipsize(text, width), *style),
            Self::Row(_, _, line) => line.clone(),
        }
    }
}

impl Accounts {
    pub(in crate::tui) fn render_picker(&mut self, frame: &mut ratatui::Frame<'_>, area: Rect) {
        self.render_picker_at(frame, area, self.clock_now());
    }

    fn picker_entries(&self, sections: &[Section], widths: &Widths, headings: bool) -> Vec<Entry> {
        let Some(picker) = &self.picker else {
            return Vec::new();
        };
        let dim = Style::default().fg(DIM);
        let mut entries = Vec::new();
        for section in sections {
            if headings {
                let style = Style::default().fg(DIM_WHITE).add_modifier(Modifier::BOLD);
                entries.push(Entry::Heading(section.provider, style));
            }
            if let Some(blocked) = &section.blocked
                && headings
            {
                let style = Style::default().fg(YELLOW);
                entries.push(Entry::Note(format!(" {blocked}"), style));
                continue;
            }
            let mut signed_out = false;
            for row in section.ordered() {
                if row.out && !signed_out && section.provider == Provider::Claude {
                    entries.push(Entry::Note(" Signed out".into(), dim));
                }
                signed_out |= row.out;
                let focused = section.provider == picker.provider && row.name == picker.focus;
                let line = widths.row(row, focused, self.display);
                entries.push(Entry::Row(section.provider, row.name.clone(), line));
            }
        }
        entries
    }

    pub(in crate::tui::accounts) fn render_picker_at(
        &mut self,
        frame: &mut ratatui::Frame<'_>,
        area: Rect,
        now: std::time::SystemTime,
    ) {
        let Some((provider, focus, scrolled)) = self
            .picker
            .as_ref()
            .map(|picker| (picker.provider, picker.focus.clone(), picker.first))
        else {
            return;
        };
        let providers = self.chat.is_some();
        let alone = !providers && self.names.len() <= 1;
        let sections = if alone {
            Vec::new()
        } else {
            self.sections(now)
        };
        let widths = Widths::fit(&sections, usize::from(area.width.saturating_sub(4)));
        let both = sections
            .iter()
            .filter(|section| section.takes_focus())
            .count()
            == 2;
        let footer = if alone {
            ALONE_FOOTER.to_vec()
        } else if providers {
            fitted_footer(area.width, both)
        } else {
            FOOTER.to_vec()
        };
        let footer_width = width_of(&footer);
        let min_width = if providers {
            let headings = sections
                .iter()
                .map(|section| heading(section.provider).len());
            headings.fold(widths.base().max(footer_width + 1), usize::max) + 2
        } else {
            footer_width.max(ALONE_TEXT.len()) + 3
        };
        if usize::from(area.width) < min_width || area.height < MIN_HEIGHT {
            self.picker = None;
            return;
        }
        let listed = sections
            .iter()
            .any(|section| section.provider == provider && section.has(&focus));
        if !alone && !focus.is_empty() && !listed {
            self.picker = None;
            match provider {
                Provider::Claude => self.report_missing_profile(&focus),
                Provider::ChatGpt => self.report_missing_account(&focus),
            }
            return;
        }
        let entries = self.picker_entries(&sections, &widths, providers);
        let content = if alone {
            ALONE_TEXT.len() + 1
        } else if providers {
            entries
                .iter()
                .map(Entry::width)
                .fold(widths.content(), usize::max)
        } else {
            widths.content()
        };
        let width = (content.max(footer_width + 1) + 2).min(usize::from(area.width)) as u16;
        let wanted = 5 + if alone { 1 } else { entries.len() };
        let height = (wanted as u16).min(area.height);
        let title = if providers {
            " Switch account "
        } else {
            " Claude profile "
        };
        let chrome = render_overlay_frame(frame, area, width, height, title);
        let inner = chrome.inner;
        let body = chrome.body;
        let mut lines = Vec::new();
        let mut rows = Vec::new();
        let mut chat_rows = Vec::new();
        let mut first = scrolled;
        if alone {
            first = 0;
            lines.push(Line::from(Span::styled(
                ALONE_TEXT,
                Style::default().fg(DIM_WHITE),
            )));
        } else {
            let show_header = body.height >= 2;
            let visible = usize::from(body.height.saturating_sub(u16::from(show_header)));
            if show_header {
                let name = if providers { "NAME" } else { "PROFILE" };
                lines.push(widths.header(name, self.display));
            }
            let at = entries.iter().position(|entry| {
                matches!(entry, Entry::Row(of, name, _) if *of == provider && *name == focus)
            });
            let heads = entries
                .iter()
                .position(|entry| matches!(entry, Entry::Heading(of, _) if *of == provider));
            if visible == 0 {
                first = 0;
            } else {
                first = first.min(entries.len().saturating_sub(visible));
                if let Some(at) = at {
                    if at < first {
                        first = at;
                    } else if at >= first + visible {
                        first = at + 1 - visible;
                    }
                    if visible > 1 && at == first && heads.is_some_and(|heads| heads < at) {
                        first -= 1;
                    }
                }
            }
            let pinned = heads.filter(|heads| visible > 1 && *heads < first);
            let shown = pinned.into_iter().chain(
                (first + usize::from(pinned.is_some())..entries.len())
                    .take(visible - usize::from(pinned.is_some())),
            );
            for index in shown {
                let entry = &entries[index];
                let y = inner.y + lines.len() as u16;
                let area = Rect::new(inner.x, y, inner.width, 1);
                if let Entry::Row(of, name, _) = entry {
                    match of {
                        Provider::Claude => rows.push((area, name.clone())),
                        Provider::ChatGpt => chat_rows.push((area, name.clone())),
                    }
                }
                lines.push(entry.line(usize::from(inner.width)));
            }
        }
        frame.render_widget(Paragraph::new(lines), body);
        let buttons = render_overlay_footer(frame, inner, chrome.footer_y, &footer);
        let drawn = Drawn {
            identities: self.identities.clone(),
            saved: self.selected.clone(),
            chat: self.chat_bindings(),
            selection: self.chat_selection(),
        };
        if let Some(picker) = &mut self.picker {
            picker.first = first;
            picker.rows = rows;
            picker.chat_rows = chat_rows;
            picker.buttons = buttons;
            picker.drawn = Some(drawn);
        }
    }
}
