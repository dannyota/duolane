use super::*;
use ratatui::text::{Line, Span};

#[cfg(test)]
pub(super) fn render_header(
    frame: &mut ratatui::Frame<'_>,
    area: Rect,
    app: &MonitorApp,
    state: &MonitorSnapshot,
) {
    render_chrome_header(frame, area, app, state, &mut MouseTargets::default());
}

pub(super) fn render_chrome_header(
    frame: &mut ratatui::Frame<'_>,
    area: Rect,
    app: &MonitorApp,
    state: &MonitorSnapshot,
    targets: &mut MouseTargets,
) {
    frame.render_widget(
        Paragraph::new("").style(Style::default().bg(PANEL_BG)),
        area,
    );
    let mut x = area.x;
    let right = area.right();
    let title = " duolane ";
    let w = (title.len() as u16).min(right.saturating_sub(x));
    frame.render_widget(
        Paragraph::new(title).style(
            Style::default()
                .fg(TEAL)
                .bg(PANEL_BG)
                .add_modifier(Modifier::BOLD),
        ),
        Rect::new(x, area.y, w, area.height),
    );
    x += w;
    if app.usage_open {
        let label = " Usage ";
        let width = (label.len() as u16).min(right.saturating_sub(x));
        if width > 0 {
            frame.render_widget(
                Paragraph::new(label).style(Style::default().fg(DIM_WHITE).bg(PANEL_BG)),
                Rect::new(x, area.y, width, area.height),
            );
            x += width;
        }
    }
    let fits = render_chips(frame, area, app, &mut x, targets);
    let info = [
        format!("  {}", app.listen_url),
        format!("  uptime {}", format_duration(state.uptime)),
        format!("  sessions {}", state.sessions.len()),
        format!("  active {}", state.active.len()),
    ];
    let mut end = if fits { info.len() } else { 0 };
    while end > 0
        && info[..end].iter().map(String::len).sum::<usize>() > usize::from(right.saturating_sub(x))
    {
        end -= 1;
    }
    let text = info[..end].concat();
    let width = text.len() as u16;
    if width > 0 {
        frame.render_widget(
            Paragraph::new(text).style(Style::default().fg(DIM_WHITE).bg(PANEL_BG)),
            Rect::new(right - width, area.y, width, area.height),
        );
    }
}

fn chip_line(
    provider: accounts::Provider,
    chip: Option<(&str, Option<(&str, u64)>)>,
    mark: Option<&str>,
    tone: Color,
    bars: bool,
    display: usage_limits::display::UsageDisplay,
) -> Line<'static> {
    let dim = Style::default().fg(DIM_WHITE).bg(PANEL_BG);
    let label = match provider {
        accounts::Provider::Claude => "Claude ",
        accounts::Provider::ChatGpt => "ChatGPT ",
    };
    let mut spans = vec![
        Span::styled("  ● ", Style::default().fg(tone).bg(PANEL_BG)),
        Span::styled(label, dim),
    ];
    let Some((name, window)) = chip else {
        spans.push(Span::styled("not usable", dim));
        return Line::from(spans);
    };
    spans.push(Span::styled(
        cells::ellipsize(name, 16),
        Style::default()
            .fg(WHITE)
            .bg(PANEL_BG)
            .add_modifier(Modifier::BOLD),
    ));
    if let Some((label, percent)) = window {
        spans.push(Span::styled(format!("  {label} "), dim));
        if bars {
            spans.extend(accounts::picker_bar(percent, display));
        } else {
            let word = if display.is_left() { " left" } else { "" };
            spans.push(Span::raw(format!("{}%{word}", display.shown(percent))));
        }
    }
    if let Some(mark) = mark {
        spans.push(Span::styled(format!("  {mark}"), dim));
    }
    Line::from(spans)
}

fn render_chips(
    frame: &mut ratatui::Frame<'_>,
    area: Rect,
    app: &MonitorApp,
    x: &mut u16,
    targets: &mut MouseTargets,
) -> bool {
    use crate::claude_accounts::profile_state::Tone;
    use accounts::{ChatChip, Provider};
    let color = |tone| match tone {
        Tone::Bad => RED,
        Tone::Warn => YELLOW,
        _ => TEAL,
    };
    let display = app.accounts.display();
    let claude = app.accounts.chip();
    let chat = app.accounts.chat_chip();
    let line_up = |bars: bool, chat_window: bool, with_chat: bool, number: bool| {
        let mut lines = Vec::new();
        if let Some(chip) = &claude {
            let mark = chip.mark.as_deref();
            let window = chip.window.as_ref().filter(|_| number || mark.is_none());
            let window = window.map(|(label, percent)| (label.as_ref(), *percent));
            let shown = Some((chip.name.as_str(), window));
            let tone = color(chip.tone);
            let line = chip_line(Provider::Claude, shown, mark, tone, bars, display);
            lines.push((Provider::Claude, line));
        }
        if let Some(chip) = chat.as_ref().filter(|_| with_chat) {
            let (shown, tone) = match chip {
                ChatChip::NotUsable => (None, RED),
                ChatChip::Account(chip) => {
                    let window = chip.window.as_ref().filter(|_| chat_window);
                    let window = window.map(|(label, percent)| (label.as_ref(), *percent));
                    (Some((chip.name.as_str(), window)), color(chip.tone))
                }
            };
            let line = chip_line(Provider::ChatGpt, shown, None, tone, bars, display);
            lines.push((Provider::ChatGpt, line));
        }
        lines
    };
    let room = usize::from(area.right().saturating_sub(*x));
    let width = |lines: &[(Provider, Line<'_>)]| -> usize {
        lines.iter().map(|(_, line)| line.width()).sum()
    };
    let mut lines = line_up(true, true, true, true);
    let fits = width(&lines) <= room;
    for (bars, chat_window, with_chat, number) in [
        (false, true, true, true),
        (false, false, true, true),
        (false, false, false, true),
        (false, false, false, false),
    ] {
        if width(&lines) <= room {
            break;
        }
        lines = line_up(bars, chat_window, with_chat, number);
    }
    while width(&lines) > room && lines.pop().is_some() {}
    for (provider, line) in lines {
        let width = (line.width() as u16).min(area.right().saturating_sub(*x));
        let rect = Rect::new(*x, area.y, width, area.height);
        frame.render_widget(
            Paragraph::new(line).style(Style::default().bg(PANEL_BG)),
            rect,
        );
        targets.chips.push((rect, provider));
        *x += width;
    }
    fits
}

pub(super) fn render_connection_error(
    frame: &mut ratatui::Frame<'_>,
    app: &mut MonitorApp,
    targets: &mut MouseTargets,
    error: &str,
) {
    app.accounts.clear_drawn_footer_notice();
    let area = frame.area();
    let banner = Rect::new(
        area.x,
        area.y + area.height.saturating_sub(1),
        area.width,
        1,
    );
    targets.keys.retain(|(rect, _)| rect.y != banner.y);
    frame.render_widget(ratatui::widgets::Clear, banner);
    frame.render_widget(
        Paragraph::new(format!("Reconnecting; showing last snapshot: {error}"))
            .style(Style::default().fg(YELLOW).bg(BG)),
        banner,
    );
}

enum FooterItem {
    Key(&'static str, &'static str, KeyCode),
    Text(&'static str),
}

impl FooterItem {
    fn width(&self) -> usize {
        match self {
            Self::Key(label, description, _) => label.len() + description.len(),
            Self::Text(text) => text.chars().count(),
        }
    }
}

fn fit_footer(mut items: Vec<(Option<u8>, FooterItem)>, width: u16) -> (Vec<FooterItem>, u16) {
    let needed = |items: &[(Option<u8>, FooterItem)], gap: usize| {
        let content: usize = items.iter().map(|(_, item)| item.width()).sum();
        1 + content + items.len().saturating_sub(1) * gap
    };
    for dropped in 0..=5 {
        if needed(&items, 1) <= usize::from(width) {
            break;
        }
        items.retain(|(rank, _)| *rank != Some(dropped));
    }
    let gap = if needed(&items, 2) <= usize::from(width) {
        2
    } else {
        1
    };
    (items.into_iter().map(|(_, item)| item).collect(), gap)
}

pub(super) fn render_chrome_footer(
    frame: &mut ratatui::Frame<'_>,
    area: Rect,
    app: &mut MonitorApp,
    state: &MonitorSnapshot,
    targets: &mut MouseTargets,
    now: std::time::SystemTime,
    zone: &jiff::tz::TimeZone,
) {
    app.accounts.clear_drawn_footer_notice();
    frame.render_widget(
        Paragraph::new("").style(Style::default().bg(PANEL_BG)),
        area,
    );
    if !app.usage_open
        && let Some(banner) = app.accounts.overview_banner()
    {
        frame.render_widget(
            Paragraph::new(cells::ellipsize(banner, usize::from(area.width)))
                .style(Style::default().fg(YELLOW).bg(PANEL_BG)),
            area,
        );
        return;
    }
    if app.phase == MonitorPhase::Running
        && !app.show_help
        && !app.show_setup
        && !app.accounts.confirming()
        && !app.accounts.picker_open()
        && !app.accounts.reminder_open()
        && !app.accounts.suppress_copy_notice()
        && let Some(notice) = app.active_resize.selection.notice()
    {
        frame.render_widget(
            Paragraph::new(notice).style(Style::default().fg(TEAL).bg(PANEL_BG)),
            area,
        );
        return;
    }
    #[cfg(unix)]
    if !app.usage_open
        && app.phase == MonitorPhase::Running
        && let Some((account, line)) =
            app.accounts
                .render_limit_notice(usize::from(area.width), now, zone)
    {
        app.accounts.record_drawn_footer_limit(account);
        frame.render_widget(
            Paragraph::new(line).style(Style::default().bg(PANEL_BG)),
            area,
        );
        return;
    }
    #[cfg(unix)]
    if !app.usage_open
        && app.phase == MonitorPhase::Running
        && let Some(line) =
            app.accounts
                .render_session_reminder_banner(state, usize::from(area.width), now)
    {
        app.accounts.record_drawn_footer_session_reminder();
        frame.render_widget(
            Paragraph::new(line).style(Style::default().bg(PANEL_BG)),
            area,
        );
        return;
    }
    #[cfg(not(unix))]
    let _ = (now, zone);
    let usage = app.usage_open;
    let switch_hint = app.can_switch_session(state) && !app.accounts.overridden();
    let items = [
        Some((
            None,
            FooterItem::Key(
                "q",
                if app.is_attached() {
                    " detach"
                } else {
                    " quit"
                },
                KeyCode::Char('q'),
            ),
        )),
        Some((None, FooterItem::Key("?", " help", KeyCode::Char('?')))),
        Some((Some(0), FooterItem::Key("b", " setup", KeyCode::Char('b')))),
        Some((
            Some(1),
            FooterItem::Text(if usage {
                "↑↓ move"
            } else {
                "↑↓/j/k move"
            }),
        )),
        (!usage).then_some((Some(4), FooterItem::Key("Tab", " pane", KeyCode::Tab))),
        Some((
            usage.then_some(3),
            FooterItem::Key(
                "Enter",
                if usage { " use" } else { " open" },
                KeyCode::Enter,
            ),
        )),
        (!usage).then_some((None, FooterItem::Key("u", " usage", KeyCode::Char('u')))),
        (!usage).then_some((Some(3), FooterItem::Key("f", " filter", KeyCode::Char('f')))),
        (!usage).then_some((Some(2), FooterItem::Key("l", " detail", KeyCode::Char('l')))),
        usage.then_some((
            Some(2),
            FooterItem::Key("r", " refresh", KeyCode::Char('r')),
        )),
        usage.then_some((None, FooterItem::Key("Esc", " back", KeyCode::Esc))),
        (app.accounts.local && app.accounts.switch_help().n.is_some())
            .then_some((None, FooterItem::Key("n", " switch", KeyCode::Char('n')))),
        switch_hint.then_some((
            Some(5),
            FooterItem::Key("s", " session", KeyCode::Char('s')),
        )),
    ];
    let (items, gap) = fit_footer(items.into_iter().flatten().collect(), area.width);
    let mut x = area.x.saturating_add(1);
    for (index, item) in items.into_iter().enumerate() {
        if index > 0 {
            x = x.saturating_add(gap.min(area.right().saturating_sub(x)));
        }
        match item {
            FooterItem::Key(label, description, key) => {
                let width = (label.len() as u16).min(area.right().saturating_sub(x));
                let rect = Rect::new(x, area.y, width, area.height);
                let clickable = !matches!(key, KeyCode::Enter | KeyCode::Char('s'));
                frame.render_widget(
                    Paragraph::new(label).style(if clickable {
                        Style::default().fg(TEAL).bg(SELECTED_BG)
                    } else {
                        Style::default().fg(DIM).bg(PANEL_BG)
                    }),
                    rect,
                );
                if clickable && width > 0 {
                    targets.keys.push((rect, key));
                }
                x = x.saturating_add(width);
                let width = (description.len() as u16).min(area.right().saturating_sub(x));
                frame.render_widget(
                    Paragraph::new(description).style(Style::default().fg(DIM).bg(PANEL_BG)),
                    Rect::new(x, area.y, width, area.height),
                );
                x = x.saturating_add(width);
            }
            FooterItem::Text(text) => {
                let width = (text.chars().count() as u16).min(area.right().saturating_sub(x));
                frame.render_widget(
                    Paragraph::new(text).style(Style::default().fg(DIM).bg(PANEL_BG)),
                    Rect::new(x, area.y, width, area.height),
                );
                x = x.saturating_add(width);
            }
        }
    }
}
