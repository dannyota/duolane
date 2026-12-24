use super::cells::{display_width, ellipsize, panel};
use super::detail::{request_fields, session_fields};
use super::monitor_selection::{MarkLocation, RegionId, Target};
use super::selection::Region;
use super::{DIM, FocusPane, MonitorApp, MouseTargets, PANEL_BG};
use crate::monitor::snapshot::MonitorSnapshot;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

pub(super) const HEIGHT: u16 = 5;

fn pair_spans(
    label: &'static str,
    value: String,
    color: Color,
    max_width: usize,
) -> (Vec<Span<'static>>, usize) {
    let label_prefix = format!("{label} ");
    let prefix_w = display_width(&label_prefix);
    let value_w = display_width(&value);
    let total_w = prefix_w.saturating_add(value_w);
    if total_w <= max_width {
        return (
            vec![
                Span::styled(label_prefix, Style::default().fg(DIM)),
                Span::styled(value, Style::default().fg(color)),
            ],
            total_w,
        );
    }
    if prefix_w < max_width {
        let cut = ellipsize(&value, max_width - prefix_w);
        let width = prefix_w + display_width(&cut);
        return (
            vec![
                Span::styled(label_prefix, Style::default().fg(DIM)),
                Span::styled(cut, Style::default().fg(color)),
            ],
            width,
        );
    }
    let cut = ellipsize(&format!("{label} {value}"), max_width);
    let width = display_width(&cut);
    (vec![Span::styled(cut, Style::default().fg(DIM))], width)
}

fn wrap_fields(
    fields: Vec<(&'static str, String, Color)>,
    width: usize,
    max_lines: usize,
) -> Vec<Line<'static>> {
    if width == 0 || max_lines == 0 {
        return Vec::new();
    }
    let mut lines = Vec::new();
    let mut cur_spans: Vec<Span<'static>> = Vec::new();
    let mut cur_w = 0usize;

    for (label, value, color) in fields {
        let raw_w = display_width(label)
            .saturating_add(1)
            .saturating_add(display_width(&value));
        if !cur_spans.is_empty() && cur_w.saturating_add(2).saturating_add(raw_w) <= width {
            cur_spans.push(Span::raw("  "));
            let (spans, w) = pair_spans(label, value, color, width);
            cur_spans.extend(spans);
            cur_w += 2 + w;
            continue;
        }
        if !cur_spans.is_empty() {
            lines.push(Line::from(std::mem::take(&mut cur_spans)));
            if lines.len() >= max_lines {
                break;
            }
        }
        let (spans, w) = pair_spans(label, value, color, width);
        cur_spans.extend(spans);
        cur_w = w;
    }

    if !cur_spans.is_empty() && lines.len() < max_lines {
        lines.push(Line::from(cur_spans));
    }
    lines
}

pub(super) fn render(
    frame: &mut ratatui::Frame<'_>,
    area: Rect,
    app: &MonitorApp,
    raw_state: &MonitorSnapshot,
    display_state: &MonitorSnapshot,
    targets: &mut MouseTargets,
) {
    if area.height < 3 || area.width < 3 {
        return;
    }
    let block = panel("Detail", false);
    let inner = block.inner(area);
    let lines = match app.focus {
        FocusPane::Sessions => match display_state.sessions.get(app.selected) {
            Some(session) => wrap_fields(
                session_fields(session),
                usize::from(inner.width),
                usize::from(inner.height),
            ),
            None => vec![Line::from(Span::styled(
                "No session selected",
                Style::default().fg(DIM),
            ))],
        },
        FocusPane::Recent => match app
            .selected_recent_raw_index(raw_state)
            .and_then(|idx| display_state.recent.get(idx))
        {
            Some(request) => wrap_fields(
                request_fields(request),
                usize::from(inner.width),
                usize::from(inner.height),
            ),
            None => vec![Line::from(Span::styled(
                "No request selected",
                Style::default().fg(DIM),
            ))],
        },
    };
    frame.render_widget(
        Paragraph::new(lines)
            .style(Style::default().bg(PANEL_BG))
            .block(block),
        area,
    );
    if !inner.is_empty() {
        targets.selection.push(Target {
            region: Region {
                id: RegionId::Drawer,
                area: inner,
            },
            border: area,
            mark: MarkLocation::TopBorder,
        });
    }
}
