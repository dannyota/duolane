use super::*;

#[cfg(test)]
pub(in crate::tui::agy_bridge) fn render(
    frame: &mut ratatui::Frame<'_>,
    screen: &Screen,
    state: &mut Dashboard,
    review: bool,
) {
    let _ = render_with_targets(frame, screen, state, review);
}

pub(in crate::tui::agy_bridge) fn render_with_targets(
    frame: &mut ratatui::Frame<'_>,
    screen: &Screen,
    state: &mut Dashboard,
    review: bool,
) -> mouse::MouseTargets {
    state.sync(screen);
    let area = frame.area();
    state.prompt_size = None;
    if area.width < 60 || area.height < 16 {
        frame.render_widget(Block::default().style(Style::default().bg(BG)), area);
        let mut text = if area.width < 35 {
            format!("{}×{} · need 60×16", area.width, area.height)
        } else {
            format!("Terminal {}×{} · needs 60×16", area.width, area.height)
        };
        if review && screen.pending_count > 0 {
            let remaining = screen
                .pending
                .as_ref()
                .map(|p| {
                    p.deadline
                        .saturating_duration_since(Instant::now())
                        .as_secs()
                })
                .unwrap_or(0);
            if area.height == 1 {
                text = format!(
                    "{} waiting · {}s · {}",
                    screen.pending_count, remaining, text
                );
            } else if area.width < 35 {
                text.push_str(&format!(
                    "\n{} waiting · {}s",
                    screen.pending_count, remaining
                ));
            } else {
                text.push_str(&format!(
                    "\n{} waiting · oldest expires in {}s",
                    screen.pending_count, remaining
                ));
            }
        }
        if let Some(Prompt::Quit(ids)) = &state.prompt {
            let hint = quit_hint(ids.len() as u64, area.width);
            if cells::display_width(&hint) <= usize::from(area.width) && area.height > 0 {
                text = hint;
                state.prompt_size = Some((area.width, area.height));
            }
        }
        frame.render_widget(
            Paragraph::new(text).style(Style::default().fg(YELLOW)),
            area,
        );
        return mouse::MouseTargets::empty(mouse::ScreenLayer::Small, (area.width, area.height));
    }
    let compact = area.width < 100 || area.height < 30;
    state.compact = compact;
    if compact {
        state.focus = Focus::Tasks;
    }
    let layer = mouse::usage_layer(
        mouse::active_layer(
            (area.width, area.height),
            false,
            state.prompt.is_some(),
            state.help,
            state.details_id(),
        ),
        state.usage_open,
    );
    let mut targets = mouse::MouseTargets::for_frame(layer, (area.width, area.height));
    let dashboard_visible = state.details.is_none() && !state.usage_open;
    state.usage.poll();
    let now = Instant::now();
    let wall_now = std::time::SystemTime::now();
    frame.render_widget(Block::default().style(Style::default().bg(BG)), area);
    let header = Rect::new(area.x, area.y, area.width, 1);
    frame.render_widget(
        Paragraph::new("").style(Style::default().bg(PANEL_BG)),
        header,
    );
    let badge = if review { " REVIEW " } else { " BYPASS " };
    let mut spans = vec![Span::styled(
        " duolane agy ",
        Style::default().fg(TEAL).add_modifier(Modifier::BOLD),
    )];
    if state.usage_open {
        spans.push(Span::styled(
            "Usage ",
            Style::default().fg(DIM_WHITE).bg(PANEL_BG),
        ));
    }
    spans.push(Span::styled(
        badge,
        Style::default()
            .fg(BG)
            .bg(if review { GREEN } else { YELLOW })
            .add_modifier(Modifier::BOLD),
    ));
    if review && screen.pending_count > 0 {
        spans.push(Span::styled(
            format!(" {} pending ", screen.pending_count),
            Style::default().fg(BG).bg(YELLOW),
        ));
    }
    frame.render_widget(Paragraph::new(Line::from(spans)), header);
    let info = if compact {
        format!("agy {}/{} ", screen.processes_in_use, screen.process_limit)
    } else {
        format!(
            "uptime {}  agy {}/{} ",
            age(now, screen.started),
            screen.processes_in_use,
            screen.process_limit
        )
    };
    let color = if screen.processes_in_use >= screen.process_limit {
        RED
    } else if screen.processes_in_use >= 40 {
        YELLOW
    } else {
        DIM_WHITE
    };
    frame.render_widget(
        Paragraph::new(info)
            .alignment(Alignment::Right)
            .style(Style::default().fg(color)),
        header,
    );
    let band_mode = cards::band_mode(area);
    let band_height = cards::band_height(band_mode);
    let band_area = Rect::new(area.x, area.y + 1, area.width, band_height);
    if dashboard_visible {
        cards::render(
            frame,
            band_area,
            band_mode,
            screen,
            &state.usage,
            wall_now,
            &mut targets,
        );
    }
    let ps = projects(screen);
    let pi = ps
        .iter()
        .position(|p| Some(&p.path) == state.project.as_ref())
        .unwrap_or(0);
    let start = pi.saturating_sub(4);
    let end = (start + 5).min(ps.len());
    let pheight = if compact {
        1
    } else {
        (ps.len().min(5) as u16 + 3)
            .max(4)
            .min(area.height.saturating_sub(band_height + 6))
    };
    let parea = Rect::new(area.x, band_area.bottom(), area.width, pheight);
    let title = if ps.len() > 5 {
        format!("Projects {}–{} of {}", start + 1, end, ps.len())
    } else {
        "Projects".into()
    };
    let rows = ps[start..end].iter().map(|p| {
        let selected = state.project.as_ref() == Some(&p.path) && state.focus == Focus::Projects;
        Row::new(vec![
            Cell::from(fit_middle(
                &path_text(&p.path, state.home.as_deref()),
                usize::from(area.width.saturating_sub(49)),
            )),
            count(p.running, false),
            count(p.done, false),
            count(p.failed, true),
            count(p.cancelled, false),
            Cell::from(
                p.last_activity
                    .map(|t| age(now, t))
                    .unwrap_or_else(|| "·".into()),
            ),
        ])
        .style(Style::default().fg(DIM_WHITE).bg(if selected {
            SELECTED_BG
        } else {
            PANEL_BG
        }))
    });
    if compact {
        let running: usize = ps.iter().map(|p| p.running).sum();
        let failed: usize = ps.iter().map(|p| p.failed).sum();
        frame.render_widget(
            Paragraph::new(format!(
                "Projects {} · {} running · !{} failed",
                ps.len(),
                running,
                failed
            ))
            .style(Style::default().fg(TEAL)),
            parea,
        );
    } else {
        let pblock = cells::panel(&title, state.focus == Focus::Projects);
        let pbody = mouse::table_body(parea, &pblock);
        if dashboard_visible {
            targets.projects_panel = Some(parea);
            targets.projects = mouse::VisibleRows {
                body: pbody,
                items: ps[start..end]
                    .iter()
                    .take(usize::from(pbody.height))
                    .map(|p| p.path.clone())
                    .collect(),
            };
        }
        frame.render_widget(
            Table::new(
                rows,
                [
                    Constraint::Min(12),
                    Constraint::Length(8),
                    Constraint::Length(8),
                    Constraint::Length(8),
                    Constraint::Length(10),
                    Constraint::Length(8),
                ],
            )
            .header(
                Row::new([
                    "Project",
                    "Running",
                    "Done",
                    "Failed",
                    "Cancelled",
                    "Activity",
                ])
                .style(Style::default().fg(TEAL)),
            )
            .block(pblock)
            .column_spacing(1),
            parea,
        );
    }
    let drawer = !compact && state.drawer.unwrap_or(area.height >= 30) && area.height >= 30;
    let remaining = area.height.saturating_sub(band_height + pheight + 2);
    let dheight = if drawer && remaining >= 7 {
        state.drawer_height.clamp(3, remaining - 4)
    } else {
        0
    };
    let tarea = Rect::new(
        area.x,
        parea.bottom(),
        area.width,
        remaining.saturating_sub(dheight),
    );
    let ts = tasks(screen, state.filter.as_deref());
    let ti = ts
        .iter()
        .position(|t| Some(t.id) == state.selected)
        .unwrap_or(0);
    let capacity = usize::from(tarea.height.saturating_sub(3));
    let start = ti.saturating_sub(capacity.saturating_sub(1));
    let narrow = area.width < 75;
    let visible_widths = if narrow {
        vec![1u16, 11, 8, 10, 7]
    } else if compact {
        vec![1u16, 11, 14, 24, 8]
    } else {
        vec![1u16, 11, 14, 24, 15, 8]
    };
    let occupied = visible_widths.iter().sum::<u16>() + visible_widths.len() as u16 + 2;
    let rows = ts.iter().skip(start).take(capacity).map(|t| {
        let selected = Some(t.id) == state.selected;
        let fg = if selected { WHITE } else { DIM_WHITE };
        let status = match t.status.as_str() {
            "running" => ("● running", BLUE),
            "completed" => ("✓ done", GREEN),
            "cancelled" => ("× cancelled", DIM),
            _ => ("! failed", RED),
        };
        let project = t
            .project
            .file_name()
            .unwrap_or(t.project.as_os_str())
            .to_string_lossy();
        let model = t.model.as_deref().unwrap_or("…");
        let detail = t
            .outcome_message
            .clone()
            .or_else(|| t.last_event.as_ref().map(event_text))
            .unwrap_or_default();
        let mut columns = vec![
            Cell::from(Span::styled(
                if selected { "▸" } else { " " },
                Style::default().fg(TEAL),
            )),
            Cell::from(Span::styled(status.0, Style::default().fg(status.1))),
            Cell::from(fit(&project, 14)),
            Cell::from(Span::styled(
                fit(&label(t), 24),
                Style::default().fg(
                    if selected || t.title.as_deref().is_some_and(|s| !s.is_empty()) {
                        fg
                    } else {
                        DIM
                    },
                ),
            )),
            Cell::from(Span::styled(
                fit(model, 15),
                Style::default().fg(if selected {
                    WHITE
                } else if t.model.is_some() {
                    PURPLE
                } else {
                    DIM
                }),
            )),
            Cell::from(
                Line::from(age(t.ended.unwrap_or(now), t.started)).alignment(Alignment::Right),
            ),
            Cell::from(Span::styled(
                fit(&detail, usize::from(area.width.saturating_sub(occupied))),
                Style::default().fg(if status.0 == "! failed" { RED } else { fg }),
            )),
        ];
        if compact {
            columns.remove(4);
        }
        Row::new(columns).style(Style::default().fg(fg).bg(if selected {
            SELECTED_BG
        } else {
            PANEL_BG
        }))
    });
    let title = state
        .filter
        .as_ref()
        .map(|p| {
            format!(
                "Tasks · {}",
                fit_middle(&path_text(p, state.home.as_deref()), 40)
            )
        })
        .unwrap_or_else(|| "Tasks".into());
    let mut widths = vec![
        Constraint::Length(1),
        Constraint::Length(11),
        Constraint::Length(14),
        Constraint::Length(24),
        Constraint::Length(15),
        Constraint::Length(8),
        Constraint::Min(4),
    ];
    let mut headers = vec![
        "",
        "Status",
        "Project",
        "Session",
        "Model",
        "Elapsed",
        "Last event",
    ];
    if compact {
        widths.remove(4);
        headers.remove(4);
    }
    if narrow {
        widths[2] = Constraint::Length(8);
        widths[3] = Constraint::Length(10);
        widths[4] = Constraint::Length(7);
    }
    let tblock = cells::panel(&title, state.focus == Focus::Tasks);
    let tbody = mouse::table_body(tarea, &tblock);
    if dashboard_visible {
        targets.tasks_panel = Some(tarea);
        targets.tasks = mouse::VisibleRows {
            body: tbody,
            items: ts
                .iter()
                .skip(start)
                .take(usize::from(tbody.height))
                .map(|t| t.id)
                .collect(),
        };
    }
    frame.render_widget(
        Table::new(rows, widths)
            .header(Row::new(headers).style(Style::default().fg(TEAL)))
            .block(tblock)
            .column_spacing(1),
        tarea,
    );
    if ts.is_empty() && tarea.height > 3 {
        frame.render_widget(
            Paragraph::new(
                "No task has started. Claude Code sessions reach this bridge through duolane agy mcp.",
            )
            .wrap(ratatui::widgets::Wrap { trim: false })
            .style(Style::default().fg(DIM)),
            Rect::new(tarea.x + 2, tarea.y + 2, tarea.width.saturating_sub(4), tarea.height.saturating_sub(3)),
        );
    }
    if dheight > 0 {
        let da = Rect::new(area.x, tarea.bottom(), area.width, dheight);
        if dashboard_visible {
            targets.drawer = Some(mouse::DrawerTarget {
                area: da,
                available: remaining,
            });
            if let Some(id) = state
                .selected
                .filter(|id| screen.tasks.iter().any(|task| task.id == *id))
            {
                selection::register(
                    &mut targets.selection,
                    selection::RegionId::Live(id),
                    Rect::new(
                        da.x + 2,
                        da.y + 1,
                        da.width.saturating_sub(4),
                        da.height.saturating_sub(2),
                    ),
                    da,
                );
            }
        }
        frame.render_widget(cells::panel("Live", false), da);
        if let Some(events) = screen
            .selected_events
            .as_ref()
            .filter(|e| Some(e.task_id) == state.selected)
        {
            let n = usize::from(dheight.saturating_sub(2));
            let lines: Vec<_> = events.events.iter().rev().take(n).collect();
            for (i, e) in lines.into_iter().rev().enumerate() {
                frame.render_widget(
                    Paragraph::new(fit(&event_text(e), usize::from(da.width.saturating_sub(4))))
                        .style(Style::default().fg(event_color(e))),
                    Rect::new(da.x + 2, da.y + 1 + i as u16, da.width.saturating_sub(4), 1),
                );
            }
        }
    }
    if let Some(details) = &mut state.details {
        details::render_with_targets(
            frame,
            screen,
            details,
            state.home.as_deref(),
            &mut targets.selection,
        );
    }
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
    let enter_action = if state.focus == Focus::Tasks {
        "details"
    } else {
        "filter"
    };
    if state.prompt.is_none() && state.note.is_none() && state.details.is_some() {
        details::footer(
            frame,
            screen,
            state.details.as_ref(),
            footer_area,
            compact,
            &mut targets.footer,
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
            mouse::FooterHint::action_dimmed("c cancel", mouse::FooterAction::Cancel, !running),
        ];
        if state.filter.is_some() {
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
        mouse::render_footer_hints(frame, footer_area, &hints, &mut targets.footer);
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
        let mut hints = Vec::with_capacity(10);
        if state.filter.is_none() {
            hints.push(mouse::FooterHint::label("↑↓ move"));
        }
        hints.extend([
            mouse::FooterHint::action("Tab focus", mouse::FooterAction::Tab),
            mouse::FooterHint::label(enter_hint),
            mouse::FooterHint::action("p project", mouse::FooterAction::ProjectFilter),
            mouse::FooterHint::action("l live", mouse::FooterAction::ToggleDrawer),
            mouse::FooterHint::action("u usage", mouse::FooterAction::Usage),
            mouse::FooterHint::action_dimmed("c cancel", mouse::FooterAction::Cancel, !running),
        ]);
        if state.filter.is_some() {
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
        mouse::render_footer_hints(frame, footer_area, &hints, &mut targets.footer);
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
    if state.usage_open {
        let pane = Rect::new(
            area.x,
            area.y + 1,
            area.width,
            area.height.saturating_sub(2),
        );
        frame.render_widget(ratatui::widgets::Clear, pane);
        crate::tui::agy_usage::render(
            frame,
            pane,
            &state.usage.view(wall_now),
            wall_now,
            state.usage.zone.clone(),
            state.usage.display,
            false,
        );
        targets = mouse::MouseTargets::for_frame(layer, (area.width, area.height));
        selection::register(
            &mut targets.selection,
            selection::RegionId::Usage,
            Rect::new(
                pane.x + 1,
                pane.y + 1,
                pane.width.saturating_sub(2),
                pane.height.saturating_sub(2),
            ),
            pane,
        );
        if state.prompt.is_none() {
            mouse::render_footer_hints(
                frame,
                footer_area,
                &[
                    mouse::FooterHint::action("r refresh", mouse::FooterAction::Refresh),
                    mouse::FooterHint::action("Esc back", mouse::FooterAction::Escape),
                    mouse::FooterHint::action("? help", mouse::FooterAction::Help),
                    mouse::FooterHint::action("q quit", mouse::FooterAction::Quit),
                ],
                &mut targets.footer,
            );
        }
    }
    if state.help {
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
                "↑↓ move    Tab focus\nEnter {enter_action}    p toggle project\nl live drawer    u usage    r refresh plan\nc cancel task    Esc clear filter\nq / Ctrl+C quit    ? or Esc close help"
            )
        };
        frame.render_widget(
            Paragraph::new(help)
                .block(cells::panel("Keys", true))
                .style(Style::default().fg(WHITE)),
            h,
        );
    }
    if !layer.interactive() {
        return mouse::MouseTargets::empty(layer, (area.width, area.height));
    }
    targets
}
