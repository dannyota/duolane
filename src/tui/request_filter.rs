use super::cells::display_width;
use super::{DIM_WHITE, PANEL_BG, SEPARATOR, TEAL, YELLOW};
use crate::monitor::RequestStatus;
use crate::monitor::snapshot::CompletedSnapshot;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum RequestFilter {
    #[default]
    All,
    Claude,
    Codex,
    Errors,
}

impl RequestFilter {
    pub(super) const ALL: [Self; 4] = [Self::All, Self::Claude, Self::Codex, Self::Errors];

    pub(super) fn next(self) -> Self {
        match self {
            Self::All => Self::Claude,
            Self::Claude => Self::Codex,
            Self::Codex => Self::Errors,
            Self::Errors => Self::All,
        }
    }

    pub(super) fn matches(self, request: &CompletedSnapshot) -> bool {
        match self {
            Self::All => true,
            Self::Claude => matches!(request.provider.as_deref(), Some("anthropic" | "claude")),
            Self::Codex => {
                request.provider.as_deref() == Some("codex")
                    || request
                        .codex_source
                        .as_deref()
                        .is_some_and(|source| !source.is_empty())
            }
            Self::Errors => is_error_request(request),
        }
    }

    fn label(self, errors: usize) -> String {
        match self {
            Self::All => "All".into(),
            Self::Claude => "Claude".into(),
            Self::Codex => "Codex".into(),
            Self::Errors if errors > 0 => format!("Errors {errors}"),
            Self::Errors => "Errors".into(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct FilterChipTarget {
    pub(super) filter: RequestFilter,
    pub(super) area: Rect,
}

pub(super) fn is_error_request(request: &CompletedSnapshot) -> bool {
    !request.retry_requested
        && (request.status == RequestStatus::Failed
            || request.http_status.is_some_and(|status| status >= 400)
            || request.error.is_some())
}

pub(super) fn error_count(recent: &[CompletedSnapshot]) -> usize {
    recent.iter().filter(|r| is_error_request(r)).count()
}

pub(super) fn retry_count(recent: &[CompletedSnapshot]) -> usize {
    recent.iter().filter(|r| r.retry_requested).count()
}

pub(super) fn filtered_indices(recent: &[CompletedSnapshot], filter: RequestFilter) -> Vec<usize> {
    recent
        .iter()
        .enumerate()
        .filter(|(_, request)| filter.matches(request))
        .map(|(index, _)| index)
        .collect()
}

pub(super) fn recent_block(
    area: Rect,
    focused: bool,
    current: RequestFilter,
    errors: usize,
    retries: usize,
    chips: &mut Vec<FilterChipTarget>,
) -> Block<'static> {
    let border_color = if focused { TEAL } else { SEPARATOR };
    let title_color = if focused { TEAL } else { DIM_WHITE };
    let inner_w = usize::from(area.width.saturating_sub(2));
    let chip_text = |chip: RequestFilter| -> String {
        let label = chip.label(errors);
        if chip == current {
            format!("[{label}]")
        } else {
            label
        }
    };

    let prefix = " Recent requests";
    let prefix_w = display_width(prefix);
    let mut shown: Vec<RequestFilter> = RequestFilter::ALL.to_vec();
    let total_left = |items: &[RequestFilter]| -> usize {
        let chips_w: usize = items
            .iter()
            .map(|&chip| 2 + display_width(&chip_text(chip)))
            .sum();
        prefix_w + chips_w + 1
    };

    let retry_text = (retries > 0).then(|| format!(" Retry requested: {retries} "));
    let retry_w = retry_text.as_deref().map_or(0, display_width);
    let draw_retry = retry_w > 0 && total_left(&[current]).saturating_add(retry_w) <= inner_w;
    let left_budget = if draw_retry {
        inner_w - retry_w
    } else {
        inner_w
    };
    while total_left(&shown) > left_budget {
        if let Some(pos) = shown.iter().rposition(|&chip| chip != current) {
            shown.remove(pos);
        } else {
            break;
        }
    }

    let mut spans = vec![Span::styled(
        prefix,
        Style::default()
            .fg(title_color)
            .add_modifier(Modifier::BOLD),
    )];
    let right_limit = area
        .x
        .saturating_add(1)
        .saturating_add(left_budget.min(inner_w) as u16);
    let mut x = area.x.saturating_add(1).saturating_add(prefix_w as u16);
    for chip in shown {
        let text = chip_text(chip);
        let w = display_width(&text) as u16;
        spans.push(Span::raw("  "));
        x = x.saturating_add(2);
        let style = if chip == current {
            Style::default().fg(TEAL).add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(DIM_WHITE)
        };
        spans.push(Span::styled(text, style));
        if area.height > 0 && w > 0 && x.saturating_add(w) <= right_limit {
            chips.push(FilterChipTarget {
                filter: chip,
                area: Rect::new(x, area.y, w, 1),
            });
        }
        x = x.saturating_add(w);
    }
    spans.push(Span::raw(" "));

    let mut block = Block::default()
        .title_top(Line::from(spans))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(border_color))
        .style(Style::default().bg(PANEL_BG));
    if draw_retry && let Some(text) = retry_text {
        block = block
            .title_top(Line::from(Span::styled(text, Style::default().fg(YELLOW))).right_aligned());
    }
    block
}
