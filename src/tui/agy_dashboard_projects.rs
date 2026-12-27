use super::*;

pub(super) fn height(projects: usize, compact: bool, area_height: u16, band_height: u16) -> u16 {
    if compact {
        1
    } else {
        (projects.min(5) as u16 + 4).min(area_height.saturating_sub(band_height + 6))
    }
}

pub(super) fn render_summary(
    frame: &mut ratatui::Frame<'_>,
    area: Rect,
    ps: &[&ScreenProject],
    filtered: bool,
    visible: bool,
    targets: &mut mouse::MouseTargets,
) {
    let running: usize = ps.iter().map(|p| p.running).sum();
    let failed: usize = ps.iter().map(|p| p.failed).sum();
    let name = if filtered {
        "‹ All projects"
    } else {
        "Projects"
    };
    let text = format!("{name} {} · {running} running · !{failed} failed", ps.len());
    if filtered && visible {
        let width = cells::display_width(&text).min(usize::from(area.width)) as u16;
        targets.projects_summary = Some(Rect::new(area.x, area.y, width, area.height));
    }
    frame.render_widget(Paragraph::new(text).style(Style::default().fg(TEAL)), area);
}

pub(super) fn render(
    frame: &mut ratatui::Frame<'_>,
    area: Rect,
    ps: &[&ScreenProject],
    state: &Dashboard,
    now: Instant,
    visible: bool,
    targets: &mut mouse::MouseTargets,
) {
    let pi = ps
        .iter()
        .position(|p| Some(&p.path) == state.project.as_ref())
        .unwrap_or(0);
    let start = pi.saturating_sub(4);
    let end = (start + 5).min(ps.len());
    let title = if ps.len() > 5 {
        format!("Projects {}–{} of {}", start + 1, end, ps.len())
    } else {
        "Projects".into()
    };
    let total = ScreenProject {
        path: PathBuf::new(),
        running: ps.iter().map(|p| p.running).sum(),
        done: ps.iter().map(|p| p.done).sum(),
        failed: ps.iter().map(|p| p.failed).sum(),
        cancelled: ps.iter().map(|p| p.cancelled).sum(),
        last_activity: ps.iter().filter_map(|p| p.last_activity).max(),
    };
    let row = |p: &ScreenProject, path: Option<&PathBuf>| {
        let selected = state.project.as_ref() == path && state.focus == Focus::Projects;
        let marker = if state.filter.as_ref() == path {
            "▸"
        } else {
            " "
        };
        let name = path.map_or_else(
            || "All projects".to_owned(),
            |path| {
                fit_middle(
                    &path_text(path, state.home.as_deref()),
                    usize::from(area.width.saturating_sub(51)),
                )
            },
        );
        Row::new(vec![
            Cell::from(Span::styled(marker, Style::default().fg(TEAL))),
            Cell::from(name),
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
    };
    let rows = std::iter::once(row(&total, None))
        .chain(ps[start..end].iter().map(|p| row(p, Some(&p.path))));
    let block = cells::panel(&title, state.focus == Focus::Projects);
    let body = mouse::table_body(area, &block);
    if visible {
        targets.projects_panel = Some(area);
        targets.projects = mouse::VisibleRows {
            body,
            items: std::iter::once(None)
                .chain(ps[start..end].iter().map(|p| Some(p.path.clone())))
                .take(usize::from(body.height))
                .collect(),
        };
    }
    frame.render_widget(
        Table::new(
            rows,
            [
                Constraint::Length(1),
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
                "",
                "Project",
                "Running",
                "Done",
                "Failed",
                "Cancelled",
                "Activity",
            ])
            .style(Style::default().fg(TEAL)),
        )
        .block(block)
        .column_spacing(1),
        area,
    );
}

fn count(n: usize, failed: bool) -> Cell<'static> {
    let text = if n == 0 {
        "·".to_owned()
    } else if failed {
        format!("!{n}")
    } else {
        n.to_string()
    };
    let style = if n == 0 {
        Style::default().fg(DIM)
    } else if failed {
        Style::default().fg(RED).add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(DIM_WHITE)
    };
    Cell::from(Line::styled(text, style).alignment(Alignment::Right))
}
