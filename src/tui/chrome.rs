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
    for (label, key, active) in [
        (" 1 Overview ", KeyCode::Char('1'), !app.usage_open),
        (" 2 Usage ", KeyCode::Char('2'), app.usage_open),
    ] {
        let width = (label.len() as u16).min(right.saturating_sub(x));
        let rect = Rect::new(x, area.y, width, area.height);
        let style = if active {
            Style::default()
                .fg(BG)
                .bg(TEAL)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(WHITE).bg(SELECTED_BG)
        };
        frame.render_widget(Paragraph::new(label).style(style), rect);
        targets.keys.push((rect, key));
        x += width;
    }
    if let Some(chip) = app.accounts.chip() {
        let tone = match chip.tone {
            crate::claude_accounts::profile_state::Tone::Bad => RED,
            crate::claude_accounts::profile_state::Tone::Warn => YELLOW,
            _ => TEAL,
        };
        let mut spans = vec![
            Span::styled("  ● ", Style::default().fg(tone).bg(PANEL_BG)),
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

pub(super) fn render_chrome_footer(
    frame: &mut ratatui::Frame<'_>,
    area: Rect,
    app: &MonitorApp,
    state: &MonitorSnapshot,
    targets: &mut MouseTargets,
) {
    frame.render_widget(Paragraph::new("").style(Style::default().bg(BG)), area);
    if !app.usage_open
        && let Some(banner) = app.accounts.overview_banner()
    {
        frame.render_widget(
            Paragraph::new(banner).style(Style::default().fg(YELLOW).bg(BG)),
            area,
        );
        return;
    }
    if app.phase == MonitorPhase::Running
        && !app.show_help
        && !app.show_setup
        && !app.accounts.confirming()
        && !app.accounts.picker_open()
        && !app.accounts.suppress_copy_notice()
        && let Some(notice) = app.active_resize.selection.notice()
    {
        frame.render_widget(
            Paragraph::new(notice).style(Style::default().fg(TEAL).bg(BG)),
            area,
        );
        return;
    }
    let usage = app.usage_open;
    let switch_hint = app.can_switch_session(state) && !app.accounts.overridden();
    let hints = [
        Some((
            "q",
            if app.is_attached() {
                " detach  "
            } else {
                " quit  "
            },
            KeyCode::Char('q'),
        )),
        Some(("?", " help  ", KeyCode::Char('?'))),
        Some(("b", " setup  ", KeyCode::Char('b'))),
        (!usage).then_some(("Tab", " pane  ", KeyCode::Tab)),
        Some((
            "Enter",
            if usage { " use  " } else { " open  " },
            KeyCode::Enter,
        )),
        usage.then_some(("r", " refresh  ", KeyCode::Char('r'))),
        app.accounts
            .local
            .then_some(("n", " switch profile  ", KeyCode::Char('n'))),
        switch_hint.then_some(("s", " switch session  ", KeyCode::Char('s'))),
        Some(("1", " overview  ", KeyCode::Char('1'))),
        Some(("2", " usage  ", KeyCode::Char('2'))),
    ];
    let mut x = area.x.saturating_add(1);
    for (label, description, key) in hints.into_iter().flatten() {
        let width = (label.len() as u16).min(area.right().saturating_sub(x));
        let rect = Rect::new(x, area.y, width, area.height);
        let clickable = !matches!(key, KeyCode::Enter | KeyCode::Char('s'));
        frame.render_widget(
            Paragraph::new(label).style(if clickable {
                Style::default().fg(TEAL).bg(SELECTED_BG)
            } else {
                Style::default().fg(DIM)
            }),
            rect,
        );
        if clickable {
            targets.keys.push((rect, key));
        }
        x = x.saturating_add(width);
        let width = (description.len() as u16).min(area.right().saturating_sub(x));
        frame.render_widget(
            Paragraph::new(description).style(Style::default().fg(DIM)),
            Rect::new(x, area.y, width, area.height),
        );
        x = x.saturating_add(width);
        if key == KeyCode::Char('b') {
            let text = if usage {
                "↑↓ move  "
            } else {
                "↑↓/j/k move  "
            };
            let width = (text.chars().count() as u16).min(area.right().saturating_sub(x));
            frame.render_widget(
                Paragraph::new(text).style(Style::default().fg(DIM)),
                Rect::new(x, area.y, width, area.height),
            );
            x = x.saturating_add(width);
        }
    }
}
