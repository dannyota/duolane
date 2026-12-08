use super::*;

pub(super) fn render_footer(
    frame: &mut ratatui::Frame<'_>,
    screen: &Screen,
    state: &mut Dashboard,
    area: Rect,
    compact: bool,
    footer_targets: &mut Vec<(Rect, mouse::FooterAction)>,
) {
    state.prompt_size = None;
    let footer = match &state.prompt {
        Some(Prompt::Quit(ids)) => {
            let text = format!("{} tasks running. Stop the bridge? y/N", ids.len());
            if cells::display_width(&text) <= usize::from(area.width) {
                state.prompt_size = Some((area.width, area.height));
            }
            Some(text)
        }
        Some(Prompt::Cancel(id, session, project)) => {
            let text = cancel_prompt(*id, session, project, area.width.into());
            if text.is_some() {
                state.prompt_size = Some((area.width, area.height));
            }
            text
        }
        None => state.note.clone(),
    };
    let footer_area = Rect::new(area.x, area.bottom() - 1, area.width, 1);
    if state.prompt.is_none() && state.note.is_none() && state.details.is_some() {
        details::footer(
            frame,
            screen,
            state.details.as_ref(),
            footer_area,
            compact,
            footer_targets,
        );
    } else if state.prompt.is_none()
        && state.note.is_none()
        && screen.processes_in_use >= screen.process_limit
    {
        frame.render_widget(
            Paragraph::new("Process limit reached · new operations fail until a slot is free")
                .style(Style::default().fg(RED).bg(PANEL_BG)),
            footer_area,
        );
    } else if state.prompt.is_none() && state.note.is_none() && compact {
        let running = screen
            .tasks
            .iter()
            .any(|task| Some(task.id) == state.selected && task.status == "running");
        let mut hints = vec![
            mouse::FooterHint::action("p proj", mouse::FooterAction::ProjectFilter),
            mouse::FooterHint::action("u plan", mouse::FooterAction::Usage),
            mouse::FooterHint::action("f filt", mouse::FooterAction::Filter),
            mouse::FooterHint::action_dimmed("c cancel", mouse::FooterAction::Cancel, !running),
        ];
        if state.has_filter() {
            hints.push(mouse::FooterHint::action(
                "Esc clear",
                mouse::FooterAction::Escape,
            ));
        }
        hints.push(mouse::FooterHint::action(
            "? help",
            mouse::FooterAction::Help,
        ));
        hints.push(mouse::FooterHint::action(
            "q quit",
            mouse::FooterAction::Quit,
        ));
        mouse::render_footer_hints(frame, footer_area, &hints, footer_targets);
    } else if state.prompt.is_none() && state.note.is_none() {
        let running = screen
            .tasks
            .iter()
            .any(|task| Some(task.id) == state.selected && task.status == "running");
        let enter_hint = if state.focus == Focus::Tasks {
            "Enter details"
        } else {
            "Enter filter"
        };
        let has_filter = state.has_filter();
        let mut hints = Vec::with_capacity(11);
        if !has_filter {
            hints.push(mouse::FooterHint::label("↑↓ move"));
        }
        hints.extend([
            mouse::FooterHint::action("Tab focus", mouse::FooterAction::Tab),
            mouse::FooterHint::label(enter_hint),
            mouse::FooterHint::action("p project", mouse::FooterAction::ProjectFilter),
            mouse::FooterHint::action("l live", mouse::FooterAction::ToggleDrawer),
            mouse::FooterHint::action("u usage", mouse::FooterAction::Usage),
            mouse::FooterHint::action("f filter", mouse::FooterAction::Filter),
            mouse::FooterHint::action_dimmed("c cancel", mouse::FooterAction::Cancel, !running),
        ]);
        if has_filter {
            hints.push(mouse::FooterHint::action(
                "Esc clear",
                mouse::FooterAction::Escape,
            ));
        }
        hints.push(mouse::FooterHint::action(
            "? help",
            mouse::FooterAction::Help,
        ));
        hints.push(mouse::FooterHint::action(
            "q quit",
            mouse::FooterAction::Quit,
        ));
        mouse::render_footer_hints(frame, footer_area, &hints, footer_targets);
    } else {
        frame.render_widget(
            Paragraph::new(
                footer
                    .map(|text| fit(&text, area.width.into()))
                    .unwrap_or_default(),
            )
            .style(Style::default().fg(TEAL).bg(PANEL_BG)),
            footer_area,
        );
    }
}

pub(super) fn render_help(frame: &mut ratatui::Frame<'_>, state: &Dashboard, area: Rect) {
    if !state.help {
        return;
    }
    let enter_action = if state.focus == Focus::Tasks {
        "details"
    } else {
        "filter"
    };
    let h = Rect::new(
        area.x + area.width / 4,
        area.y + area.height / 4,
        area.width / 2,
        9.min(area.height / 2),
    );
    frame.render_widget(ratatui::widgets::Clear, h);
    let help = if state.usage_open {
        "r refresh    click pane refresh\nDrag to copy    Esc back\nq / Ctrl+C quit\n? or Esc close help".to_owned()
    } else if state.details.is_some() {
        "↑↓ scroll    f follow    w wrap\nc cancel task    Esc back\nq / Ctrl+C quit\n? or Esc close help".to_owned()
    } else {
        format!(
            "↑↓ move    Tab focus\nEnter {enter_action}    p project    f filter\nl live drawer    u usage    r refresh plan\nc cancel task    Esc clear chip / project\nq / Ctrl+C quit    ? or Esc close help"
        )
    };
    frame.render_widget(
        Paragraph::new(help)
            .block(cells::panel("Keys", true))
            .style(Style::default().fg(WHITE)),
        h,
    );
}
