use super::usage::AgyCardView;
use super::*;
use crate::agy::Screen;
use crate::agy::live_usage::LiveAgyWindow;
use crate::tui::accounts::cards::{CardContent, CardHeaderRight, CardWindow};
use crate::tui::cards::BandMode;
use crate::tui::cards::band::{
    BandOtherCard, BandPlanCard, FULL_MIN_HEIGHT, FULL_MIN_WIDTH, OTHER_CARD_WIDTH,
    render_full_band,
};
use crate::tui::cards::one_line::render_one_line_band;
use crate::tui::usage_limits::pace::{FIVE_HOUR_SECONDS, SEVEN_DAY_SECONDS};
use crate::tui::usage_limits::relative_span;
use ratatui::text::{Line, Span};
use std::time::{SystemTime, UNIX_EPOCH};

pub(super) const FULL_HEIGHT: u16 = 4;

pub(super) fn band_mode(area: Rect) -> BandMode {
    if area.width < 60 || area.height < 16 {
        BandMode::Hidden
    } else if area.width >= FULL_MIN_WIDTH && area.height >= FULL_MIN_HEIGHT {
        BandMode::Full
    } else {
        BandMode::OneLine
    }
}

pub(super) fn band_height(mode: BandMode) -> u16 {
    match mode {
        BandMode::Full => FULL_HEIGHT,
        BandMode::OneLine => 1,
        BandMode::Hidden => 0,
    }
}

struct OwnedPlanCard {
    id: selection::PlanCardId,
    title: String,
    header_right: CardHeaderRight,
    content: CardContent,
}

fn map_window(
    window: Option<LiveAgyWindow>,
    label: &'static str,
    short_label: &'static str,
    length_secs: u64,
) -> Option<CardWindow> {
    window.map(|value| CardWindow {
        label,
        short_label,
        used_percent: Some(value.used_percent),
        length_secs: Some(length_secs),
        reset_at: value
            .reset_at
            .filter(|time| *time != UNIX_EPOCH)
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map(|dur| dur.as_secs())
            .filter(|&secs| secs > 0),
    })
}

fn plan_cards(usage: &usage::Usage, now: SystemTime) -> Vec<OwnedPlanCard> {
    match usage.card_view(now) {
        AgyCardView::Fresh {
            usage,
            observed,
            refreshing,
        } => {
            let age = now.duration_since(observed).unwrap_or_default();
            usage
                .groups
                .into_iter()
                .enumerate()
                .map(|(index, group)| OwnedPlanCard {
                    id: selection::PlanCardId::Group(index, group.name.clone()),
                    title: group.name,
                    header_right: CardHeaderRight::Button {
                        refreshing,
                        age: Some((age, false)),
                    },
                    content: CardContent::Windows {
                        windows: [
                            map_window(group.five_hour, "5h", "5h", FIVE_HOUR_SECONDS),
                            map_window(group.weekly, "week", "wk", SEVEN_DAY_SECONDS),
                        ],
                        reported_stale: None,
                    },
                })
                .collect()
        }
        AgyCardView::Refreshing => vec![OwnedPlanCard {
            id: selection::PlanCardId::State,
            title: "Antigravity plan".into(),
            header_right: CardHeaderRight::Button {
                refreshing: true,
                age: None,
            },
            content: CardContent::State {
                text: "refreshing".into(),
                warning: false,
            },
        }],
        AgyCardView::Stale { age } => vec![OwnedPlanCard {
            id: selection::PlanCardId::State,
            title: "Antigravity plan".into(),
            header_right: CardHeaderRight::Button {
                refreshing: false,
                age: Some((age, true)),
            },
            content: CardContent::State {
                text: format!("stale {}", relative_span(age.as_secs())),
                warning: true,
            },
        }],
        AgyCardView::Failed(reason) => vec![OwnedPlanCard {
            id: selection::PlanCardId::State,
            title: "Antigravity plan".into(),
            header_right: CardHeaderRight::Button {
                refreshing: false,
                age: None,
            },
            content: CardContent::State {
                text: format!("unknown · {reason}"),
                warning: false,
            },
        }],
        AgyCardView::Unknown => vec![OwnedPlanCard {
            id: selection::PlanCardId::State,
            title: "Antigravity plan".into(),
            header_right: CardHeaderRight::Button {
                refreshing: false,
                age: None,
            },
            content: CardContent::State {
                text: "not checked".into(),
                warning: false,
            },
        }],
    }
}

fn task_counts(screen: &Screen) -> (usize, usize, usize) {
    let mut running = 0;
    let mut done = 0;
    let mut failed = 0;
    for task in &screen.tasks {
        match task.status.as_str() {
            "running" => running += 1,
            "completed" => done += 1,
            "cancelled" => {}
            _ => failed += 1,
        }
    }
    (running, done, failed)
}

fn bridge_card(screen: &Screen, inner_w: usize) -> BandOtherCard<'static, usize> {
    let (running, done, failed) = task_counts(screen);
    let slot_color = if screen.processes_in_use >= screen.process_limit {
        RED
    } else if screen.processes_in_use >= 40 {
        YELLOW
    } else {
        DIM_WHITE
    };
    let border_color = if screen.processes_in_use >= screen.process_limit {
        RED
    } else if screen.processes_in_use >= 40 {
        YELLOW
    } else {
        SEPARATOR
    };
    let line0_plain = format!("running {running}  done {done}  failed !{failed}");
    let line0 = if cells::display_width(&line0_plain) <= inner_w {
        let fail_style = if failed > 0 {
            Style::default().fg(RED).add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(DIM_WHITE)
        };
        Line::from(vec![
            Span::styled(
                format!("running {running}  done {done}  failed "),
                Style::default().fg(DIM_WHITE),
            ),
            Span::styled(format!("!{failed}"), fail_style),
        ])
    } else {
        Line::from(Span::styled(
            cells::ellipsize(&line0_plain, inner_w),
            Style::default().fg(DIM_WHITE),
        ))
    };
    let slots_text = format!("slots {}/{}", screen.processes_in_use, screen.process_limit);
    let projects_text = format!("  projects {}", screen.projects.len());
    let line1_plain = format!("{slots_text}{projects_text}");
    let line1 = if cells::display_width(&line1_plain) <= inner_w {
        Line::from(vec![
            Span::styled(slots_text, Style::default().fg(slot_color)),
            Span::styled(projects_text, Style::default().fg(DIM_WHITE)),
        ])
    } else {
        Line::from(Span::styled(
            cells::ellipsize(&line1_plain, inner_w),
            Style::default().fg(DIM_WHITE),
        ))
    };
    let mut short_spans = vec![Span::styled(
        format!("running {running}"),
        Style::default().fg(DIM_WHITE),
    )];
    if failed > 0 {
        short_spans.push(Span::styled(" failed ", Style::default().fg(DIM_WHITE)));
        short_spans.push(Span::styled(
            format!("!{failed}"),
            Style::default().fg(RED).add_modifier(Modifier::BOLD),
        ));
    }
    BandOtherCard {
        id: usize::MAX,
        title: "Bridge",
        border_color,
        lines: vec![line0, line1],
        short_spans,
    }
}

pub(super) fn render(
    frame: &mut ratatui::Frame<'_>,
    area: Rect,
    mode: BandMode,
    screen: &Screen,
    usage: &usage::Usage,
    now: SystemTime,
    targets: &mut mouse::MouseTargets,
) {
    if area.height == 0 || area.width == 0 || mode == BandMode::Hidden {
        return;
    }
    let owned = plan_cards(usage, now);
    let plans: Vec<BandPlanCard<'_, usize, ()>> = owned
        .iter()
        .enumerate()
        .map(|(index, card)| BandPlanCard {
            id: index,
            title: &card.title,
            lane: TEAL,
            decimals: true,
            window_fallbacks: ["5h", "week"],
            header_right: &card.header_right,
            refresh_source: Some(()),
            content: &card.content,
            extra_lines: Vec::new(),
        })
        .collect();
    let other_width = OTHER_CARD_WIDTH.min(area.width);
    let other = bridge_card(screen, usize::from(other_width.saturating_sub(2)));
    let now_secs = now.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
    let band_targets = match mode {
        BandMode::Full => render_full_band(frame, area, &plans, other, usage.display, now_secs),
        BandMode::OneLine => {
            render_one_line_band(frame, area, &plans, other, usage.display, now_secs, ())
        }
        BandMode::Hidden => return,
    };
    targets.one_line_band = band_targets.one_line_band;
    for (_, rect) in band_targets.buttons {
        targets.card_buttons.push(rect);
    }
    for (index, body, border) in band_targets.plan_bodies {
        let Some(card) = owned.get(index) else {
            continue;
        };
        targets.plan_click_areas.push((card.id.clone(), body));
        if mode == BandMode::Full {
            selection::register_marked(
                &mut targets.selection,
                selection::RegionId::PlanCard(card.id.clone()),
                body,
                border,
                selection::MarkLocation::BottomBorder,
            );
        }
    }
    if mode == BandMode::Full {
        if let Some((_, body, border)) = band_targets.other_body {
            selection::register_marked(
                &mut targets.selection,
                selection::RegionId::BridgeCard,
                body,
                border,
                selection::MarkLocation::BottomBorder,
            );
        }
    } else if let Some((line, slot)) = band_targets.one_line_band {
        selection::register_marked(
            &mut targets.selection,
            selection::RegionId::OneLineBand,
            line,
            slot,
            selection::MarkLocation::Slot,
        );
    }
}
