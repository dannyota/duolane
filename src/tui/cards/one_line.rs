use super::band::{
    BandOtherCard, BandPlanCard, BandTargets, ONE_LINE_SLOT_WIDTH, button_spans, proxy_mark,
    spans_width,
};
use crate::tui::accounts::cards::{CardContent, CardHeaderRight};
use crate::tui::usage_limits::display::UsageDisplay;
use crate::tui::usage_limits::pace::{self, PaceWindow};
use crate::tui::usage_limits::relative_span;
use crate::tui::{BG, DIM, DIM_WHITE, RED, TEAL, WHITE, YELLOW, cells, usage_limits};
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use std::time::Duration;

fn plan_segment<K, R>(
    card: &BandPlanCard<'_, K, R>,
    display: UsageDisplay,
    now_secs: u64,
) -> Segment {
    let name = cells::ellipsize(card.title, 18);
    let mut spans = vec![Span::styled(
        name,
        Style::default().fg(TEAL).add_modifier(Modifier::BOLD),
    )];
    let mut cuts = vec![spans.len()];
    let mut mark = None;
    match card.content {
        CardContent::Windows {
            windows,
            reported_stale,
        } => {
            for window in windows.iter().flatten() {
                let Some(raw) = window.used_percent else {
                    continue;
                };
                let used = pace::round_displayed(raw, card.decimals);
                let color = usage_limits::bar_color(used, card.lane);
                let pace = window
                    .length_secs
                    .filter(|&len| len > 0)
                    .zip(
                        window
                            .reset_at
                            .filter(|v| (1..=253_402_300_799).contains(v) && *v > now_secs),
                    )
                    .map(|(length_secs, reset_at)| PaceWindow {
                        length_secs,
                        reset_at,
                        now: now_secs,
                    });
                let rendered = pace::pace_bar(used, display, 0, pace);
                let (shown, word) = if display.is_left() {
                    (display.shown_f64(used), " left")
                } else {
                    (used, "")
                };
                let pct = if card.decimals {
                    format!("{shown:.1}%{word}")
                } else {
                    format!("{shown:.0}%{word}")
                };
                spans.push(Span::styled(
                    format!(" {} ", window.short_label),
                    Style::default().fg(DIM_WHITE),
                ));
                spans.push(Span::styled(pct, Style::default().fg(WHITE)));
                spans.extend(rendered.mark_spans(Style::default(), color));
                cuts.push(spans.len());
            }
            if let CardHeaderRight::Proxy { age } = *card.header_right {
                mark = Some(proxy_mark(age));
            }
            if let Some(age) = reported_stale {
                spans.push(Span::styled(
                    format!(" stale {}", relative_span(age.as_secs())),
                    Style::default().fg(YELLOW),
                ));
            }
        }
        CardContent::Unusable(text) => {
            spans.push(Span::styled(format!(" {text}"), Style::default().fg(RED)));
        }
        CardContent::State { text, warning } => {
            spans.push(Span::styled(
                format!(" {text}"),
                Style::default().fg(if *warning { YELLOW } else { DIM }),
            ));
        }
    }
    Segment { spans, cuts, mark }
}

struct Segment {
    spans: Vec<Span<'static>>,
    cuts: Vec<usize>,
    mark: Option<Span<'static>>,
}

impl Segment {
    fn width(&self) -> usize {
        let mark = self.mark.as_ref().map_or(0, |mark| 1 + mark.width());
        spans_width(&self.spans) + mark
    }

    fn fit(self, max_width: usize) -> Vec<Span<'static>> {
        let Segment {
            mut spans,
            cuts,
            mark,
        } = self;
        let Some(mark) = mark else {
            return truncate_spans(spans, max_width);
        };
        let Some(room) = max_width.checked_sub(1 + mark.width()) else {
            let fits = mark.width() <= max_width;
            return fits.then_some(mark).into_iter().collect();
        };
        if spans_width(&spans) > room {
            let cut = cuts
                .into_iter()
                .rev()
                .find(|&cut| spans_width(&spans[..cut]) <= room);
            spans.truncate(cut.unwrap_or(1));
            spans = truncate_spans(spans, room);
        }
        spans.push(Span::raw(" "));
        spans.push(mark);
        spans
    }
}

fn truncate_spans(spans: Vec<Span<'static>>, max_width: usize) -> Vec<Span<'static>> {
    if spans_width(&spans) <= max_width {
        return spans;
    }
    let flat: String = spans.iter().map(|s| s.content.as_ref()).collect();
    let style = spans.first().map_or_else(Style::default, |s| s.style);
    vec![Span::styled(cells::ellipsize(&flat, max_width), style)]
}

#[allow(clippy::too_many_arguments)]
pub(in crate::tui) fn render_one_line_band<K: Copy, R: Clone>(
    frame: &mut ratatui::Frame<'_>,
    area: Rect,
    plans: &[BandPlanCard<'_, K, R>],
    other: BandOtherCard<'_, K>,
    display: UsageDisplay,
    now_secs: u64,
    refresh_all: R,
) -> BandTargets<K, R> {
    let mut targets = BandTargets::default();
    frame.render_widget(Paragraph::new("").style(Style::default().bg(BG)), area);
    let slot_width = ONE_LINE_SLOT_WIDTH.min(area.width);
    let slot_rect = Rect::new(
        area.right().saturating_sub(slot_width),
        area.y,
        slot_width,
        1,
    );
    let line_area = Rect::new(area.x, area.y, slot_rect.x.saturating_sub(area.x), 1);
    targets.one_line_band = Some((line_area, slot_rect));

    let mut any_can_refresh = false;
    let mut any_refreshing = false;
    let mut oldest_age: Option<Duration> = None;
    let mut any_stale = false;
    for card in plans {
        any_can_refresh |= matches!(card.header_right, CardHeaderRight::Proxy { .. });
        if let CardHeaderRight::Button { refreshing, age } = *card.header_right {
            any_can_refresh = true;
            any_refreshing |= refreshing;
            if let Some((dur, stale)) = age {
                any_stale |= stale;
                oldest_age = Some(oldest_age.map_or(dur, |prev| prev.max(dur)));
            }
        }
    }
    if any_can_refresh {
        let btn = button_spans(any_refreshing, oldest_age.map(|dur| (dur, any_stale)));
        let btn_w = spans_width(&btn) as u16;
        if btn_w > 0 && btn_w <= slot_rect.width {
            let right_edge = slot_rect
                .right()
                .saturating_sub(u16::from(slot_rect.width > btn_w));
            let btn_rect = Rect::new(right_edge.saturating_sub(btn_w), slot_rect.y, btn_w, 1);
            frame.render_widget(
                Paragraph::new(Line::from(btn)).style(Style::default().bg(BG)),
                btn_rect,
            );
            targets.buttons.push((refresh_all, btn_rect));
        }
    }

    let start_x = area.x.saturating_add(1).min(slot_rect.x);
    let content_max = usize::from(slot_rect.x.saturating_sub(start_x).saturating_sub(1));
    if content_max == 0 {
        return targets;
    }

    let plan_segments: Vec<(K, Segment)> = plans
        .iter()
        .map(|card| (card.id, plan_segment(card, display, now_secs)))
        .collect();
    let other_spans = other.short_spans;
    let other_w = spans_width(&other_spans);

    let mut shown_plans = plan_segments.len();
    let mut show_other = true;
    let total_width = |plans_shown: usize, include_other: bool| -> usize {
        let mut count = 0usize;
        let mut width = 0usize;
        for (_, segment) in plan_segments.iter().take(plans_shown) {
            if count > 0 {
                width += 3;
            }
            width += segment.width();
            count += 1;
        }
        if include_other {
            if count > 0 {
                width += 3;
            }
            width += other_w;
            count += 1;
        }
        let omitted = plan_segments.len().saturating_sub(plans_shown);
        if omitted > 0 {
            let more = format!("+{omitted} more");
            if count > 0 {
                width += 3;
            }
            width += cells::display_width(&more);
        }
        width
    };

    while total_width(shown_plans, show_other) > content_max {
        if show_other {
            show_other = false;
        } else if shown_plans > 1 {
            shown_plans -= 1;
        } else {
            break;
        }
    }

    let omitted = plan_segments.len().saturating_sub(shown_plans);
    let more_text = (omitted > 0).then(|| format!("+{omitted} more"));
    let more_reserve = more_text
        .as_deref()
        .map_or(0, |text| 3 + cells::display_width(text));

    let mut x = start_x;
    let content_right = start_x.saturating_add(content_max as u16);
    let mut drew_any = false;
    for (index, (kind, segment)) in plan_segments.into_iter().take(shown_plans).enumerate() {
        if drew_any {
            let sep_rect = Rect::new(x, area.y, 3.min(content_right.saturating_sub(x)), 1);
            frame.render_widget(
                Paragraph::new(Span::styled(" │ ", Style::default().fg(DIM)))
                    .style(Style::default().bg(BG)),
                sep_rect,
            );
            x = x.saturating_add(sep_rect.width);
        }
        let reserve = if index + 1 == shown_plans {
            more_reserve
        } else {
            0
        };
        let avail = usize::from(content_right.saturating_sub(x)).saturating_sub(reserve);
        let spans = segment.fit(avail);
        let w = (spans_width(&spans) as u16).min(content_right.saturating_sub(x));
        if w > 0 {
            let seg_rect = Rect::new(x, area.y, w, 1);
            frame.render_widget(
                Paragraph::new(Line::from(spans)).style(Style::default().bg(BG)),
                seg_rect,
            );
            targets.plan_bodies.push((kind, seg_rect, slot_rect));
            x = x.saturating_add(w);
            drew_any = true;
        }
    }
    if show_other {
        if drew_any {
            let sep_rect = Rect::new(x, area.y, 3.min(content_right.saturating_sub(x)), 1);
            frame.render_widget(
                Paragraph::new(Span::styled(" │ ", Style::default().fg(DIM)))
                    .style(Style::default().bg(BG)),
                sep_rect,
            );
            x = x.saturating_add(sep_rect.width);
        }
        let avail = usize::from(content_right.saturating_sub(x));
        let spans = truncate_spans(other_spans, avail);
        let w = (spans_width(&spans) as u16).min(content_right.saturating_sub(x));
        if w > 0 {
            let seg_rect = Rect::new(x, area.y, w, 1);
            frame.render_widget(
                Paragraph::new(Line::from(spans)).style(Style::default().bg(BG)),
                seg_rect,
            );
            targets.other_body = Some((other.id, seg_rect, slot_rect));
        }
    } else if let Some(more) = more_text {
        let prefix = if drew_any {
            format!(" │ {more}")
        } else {
            more
        };
        let w = (cells::display_width(&prefix) as u16).min(content_right.saturating_sub(x));
        if w > 0 {
            frame.render_widget(
                Paragraph::new(Span::styled(prefix, Style::default().fg(DIM)))
                    .style(Style::default().bg(BG)),
                Rect::new(x, area.y, w, 1),
            );
        }
    }
    targets
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_narrow_segment_drops_numbers_before_the_proxy_mark() {
        let segment = || Segment {
            spans: ["work", " 5h ", "42%", " wk ", "11%"]
                .map(Span::raw)
                .to_vec(),
            cuts: vec![1, 3, 5],
            mark: Some(Span::raw("proxy 5m")),
        };
        for width in 0..=segment().width() {
            let text: String = segment()
                .fit(width)
                .iter()
                .map(|span| span.content.as_ref())
                .collect();
            assert!(cells::display_width(&text) <= width, "{width}: {text}");
            assert_eq!(text.contains("proxy 5m"), width >= 8, "{width}: {text}");
        }
        assert_eq!(segment().fit(segment().width()).len(), 7);
    }
}
