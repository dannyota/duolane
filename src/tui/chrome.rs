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
    if let Some(chip) = app.accounts.chip() {
        let tone = match chip.tone {
            crate::claude_accounts::profile_state::Tone::Bad => RED,
            crate::claude_accounts::profile_state::Tone::Warn => YELLOW,
            _ => TEAL,
        };
        let mut spans = vec![
            Span::styled("  ● ", Style::default().fg(tone).bg(PANEL_BG)),
            Span::styled("Claude ", Style::default().fg(DIM_WHITE).bg(PANEL_BG)),
            Span::styled(
                cells::ellipsize(&chip.name, 16),
                Style::default()
                    .fg(WHITE)
                    .bg(PANEL_BG)
                    .add_modifier(Modifier::BOLD),
            ),
        ];
        if let Some((label, percent)) = chip.window {
            spans.push(Span::styled(
                format!("  {label} "),
                Style::default().fg(DIM_WHITE).bg(PANEL_BG),
            ));
            spans.extend(accounts::picker_bar(percent, app.accounts.display()));
        }
        let line = Line::from(spans);
        let width = (line.width() as u16).min(right.saturating_sub(x));
        let rect = Rect::new(x, area.y, width, area.height);
        frame.render_widget(
            Paragraph::new(line).style(Style::default().bg(PANEL_BG)),
            rect,
        );
        targets.keys.push((rect, KeyCode::Char('n')));
        x += width;
    }
    let info = [
        format!("  {}", app.listen_url),
        format!("  uptime {}", format_duration(state.uptime)),
        format!("  sessions {}", state.sessions.len()),
        format!("  active {}", state.active.len()),
    ];
    let mut end = info.len();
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
            Paragraph::new(banner).style(Style::default().fg(YELLOW).bg(PANEL_BG)),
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
    enum FooterItem<'a> {
        Key(&'a str, &'a str, KeyCode),
        Text(&'a str),
    }

    let usage = app.usage_open;
    let switch_hint = app.can_switch_session(state) && !app.accounts.overridden();
    let items: Vec<FooterItem<'_>> =
        [
            Some(FooterItem::Key(
                "q",
                if app.is_attached() {
                    " detach"
                } else {
                    " quit"
                },
                KeyCode::Char('q'),
            )),
            Some(FooterItem::Key("?", " help", KeyCode::Char('?'))),
            Some(FooterItem::Key("b", " setup", KeyCode::Char('b'))),
            Some(FooterItem::Text(if usage {
                "↑↓ move"
            } else {
                "↑↓/j/k move"
            })),
            (!usage).then_some(FooterItem::Key("Tab", " pane", KeyCode::Tab)),
            Some(FooterItem::Key(
                "Enter",
                if usage { " use" } else { " open" },
                KeyCode::Enter,
            )),
            (!usage).then_some(FooterItem::Key("u", " usage", KeyCode::Char('u'))),
            (!usage).then_some(FooterItem::Key("f", " filter", KeyCode::Char('f'))),
            (!usage).then_some(FooterItem::Key("l", " detail", KeyCode::Char('l'))),
            usage.then_some(FooterItem::Key("r", " refresh", KeyCode::Char('r'))),
            usage.then_some(FooterItem::Key("Esc", " back", KeyCode::Esc)),
            (app.accounts.local && !(usage && app.accounts.chat_focused()))
                .then_some(FooterItem::Key("n", " profile", KeyCode::Char('n'))),
            switch_hint.then_some(FooterItem::Key("s", " session", KeyCode::Char('s'))),
        ]
        .into_iter()
        .flatten()
        .collect();
    let content_width: usize = items
        .iter()
        .map(|item| match item {
            FooterItem::Key(label, desc, _) => label.len() + desc.len(),
            FooterItem::Text(text) => text.chars().count(),
        })
        .sum();
    let gaps = items.len().saturating_sub(1);
    let gap: u16 = if 1 + content_width + gaps * 2 <= usize::from(area.width) {
        2
    } else {
        1
    };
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
