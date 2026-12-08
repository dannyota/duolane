use super::display::UsageDisplay;
use crate::tui::{DIM, WHITE, YELLOW};
use ratatui::style::{Color, Style};
use ratatui::text::Span;

pub(in crate::tui) const FIVE_HOUR_SECONDS: u64 = 18_000;
pub(in crate::tui) const SEVEN_DAY_SECONDS: u64 = 604_800;
const MIN_TICK_WIDTH: usize = 6;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::tui) struct PaceWindow {
    pub(in crate::tui) length_secs: u64,
    pub(in crate::tui) reset_at: u64,
    pub(in crate::tui) now: u64,
}

impl PaceWindow {
    pub(in crate::tui) fn from_remaining(length_secs: u64, remaining_secs: u64) -> Option<Self> {
        (length_secs > 0 && remaining_secs > 0).then_some(Self {
            length_secs,
            reset_at: remaining_secs,
            now: 0,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::tui) enum BarCell {
    Filled,
    Empty,
    Tick,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::tui) struct PaceBar {
    pub(in crate::tui) cells: Vec<BarCell>,
    pub(in crate::tui) high: bool,
    pub(in crate::tui) ahead: bool,
}

impl PaceBar {
    pub(in crate::tui) fn has_tick(&self) -> bool {
        self.cells.contains(&BarCell::Tick)
    }

    pub(in crate::tui) fn bar_spans(&self, base: Style, fill_color: Color) -> Vec<Span<'static>> {
        let mut spans = Vec::new();
        let mut index = 0;
        while index < self.cells.len() {
            let cell = self.cells[index];
            let mut end = index + 1;
            while end < self.cells.len() && self.cells[end] == cell {
                end += 1;
            }
            let count = end - index;
            let span = match cell {
                BarCell::Filled => Span::styled("█".repeat(count), base.fg(fill_color)),
                BarCell::Empty => Span::styled("░".repeat(count), base.fg(DIM)),
                BarCell::Tick => Span::styled("┃".repeat(count), base.fg(WHITE)),
            };
            spans.push(span);
            index = end;
        }
        spans
    }

    pub(in crate::tui) fn mark_spans(&self, base: Style, fill_color: Color) -> Vec<Span<'static>> {
        let mut spans = Vec::new();
        if self.high {
            spans.push(Span::styled(" !", base.fg(fill_color)));
        }
        if self.ahead {
            spans.push(Span::styled(" ▲", base.fg(YELLOW)));
        }
        spans
    }
}

pub(in crate::tui) fn round_displayed(value: f64, decimals: bool) -> f64 {
    let clamped = if value.is_finite() {
        value.clamp(0.0, 100.0)
    } else {
        0.0
    };
    if decimals {
        (clamped * 10.0).round() / 10.0
    } else {
        clamped.round()
    }
}

fn tenths(value: f64) -> Option<u128> {
    let scaled = value * 10.0;
    let rounded = scaled.round();
    ((scaled - rounded).abs() < 1e-11 && rounded >= 0.0).then_some(rounded as u128)
}

fn is_past_pace(used: f64, passed: u64, length: u64) -> bool {
    if let Some(used_tenths) = tenths(used) {
        used_tenths * u128::from(length) > 1_000 * u128::from(passed)
    } else {
        used * (length as f64) > 100.0 * (passed as f64)
    }
}

fn fill_cells(used: f64, display: UsageDisplay, width: usize) -> usize {
    let raw = if let Some(used_tenths) = tenths(used) {
        let shown_tenths = match display {
            UsageDisplay::Used => used_tenths.min(1_000),
            UsageDisplay::Left => 1_000u128.saturating_sub(used_tenths),
        };
        ((shown_tenths * width as u128 + 500) / 1_000) as usize
    } else {
        let shown = display.shown_f64(used).clamp(0.0, 100.0);
        ((shown / 100.0) * width as f64 + 0.5).floor() as usize
    };
    raw.min(width)
}

pub(in crate::tui) fn pace_bar(
    used: f64,
    display: UsageDisplay,
    width: usize,
    pace: Option<PaceWindow>,
) -> PaceBar {
    let used = if used.is_finite() {
        used.clamp(0.0, 100.0)
    } else {
        0.0
    };
    let active_pace = pace.filter(|window| window.length_secs > 0 && window.reset_at > window.now);
    let past_pace = active_pace.is_some_and(|window| {
        let remaining = window.reset_at - window.now;
        let passed = window.length_secs.saturating_sub(remaining);
        is_past_pace(used, passed, window.length_secs)
    });
    let high = used >= 80.0;
    let ahead =
        active_pace.is_some_and(|window| window.length_secs == SEVEN_DAY_SECONDS) && past_pace;
    let mut fill = fill_cells(used, display, width);

    let cells = if let Some(window) = active_pace.filter(|_| width >= MIN_TICK_WIDTH) {
        let remaining = window.reset_at - window.now;
        let passed = window.length_secs.saturating_sub(remaining);
        let q_num = match display {
            UsageDisplay::Used => passed,
            UsageDisplay::Left => window.length_secs - passed,
        };
        let k = ((u128::from(q_num) * width as u128) / u128::from(window.length_secs)) as usize;
        let k = k.min(width - 1);
        let crosses_tick = match display {
            UsageDisplay::Used => past_pace,
            UsageDisplay::Left => !past_pace,
        };
        if crosses_tick {
            fill = fill.max(k + 1);
        } else {
            fill = fill.min(k);
        }
        let before_filled = fill.min(k);
        let after_filled = fill.saturating_sub(k);
        let mut cells = Vec::with_capacity(width + 1);
        cells.resize(before_filled, BarCell::Filled);
        cells.resize(k, BarCell::Empty);
        cells.push(BarCell::Tick);
        cells.resize(k + 1 + after_filled, BarCell::Filled);
        cells.resize(width + 1, BarCell::Empty);
        cells
    } else {
        let mut cells = Vec::with_capacity(width);
        cells.resize(fill, BarCell::Filled);
        cells.resize(width, BarCell::Empty);
        cells
    };

    PaceBar { cells, high, ahead }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tick_pos(bar: &PaceBar) -> Option<usize> {
        bar.cells.iter().position(|cell| *cell == BarCell::Tick)
    }

    fn filled_after_tick(bar: &PaceBar) -> bool {
        let Some(pos) = tick_pos(bar) else {
            return false;
        };
        bar.cells[pos + 1..].contains(&BarCell::Filled)
    }

    fn filled_before_tick_all(bar: &PaceBar) -> bool {
        let Some(pos) = tick_pos(bar) else {
            return false;
        };
        bar.cells[..pos].iter().all(|cell| *cell == BarCell::Filled)
    }

    #[test]
    fn pace_bar_crosses_tick_only_per_rule_at_widths_6_8_16_and_both_displays() {
        let now = 1_000_000;
        let paces = [
            (
                PaceWindow {
                    length_secs: SEVEN_DAY_SECONDS,
                    reset_at: now + SEVEN_DAY_SECONDS / 2,
                    now,
                },
                50.0,
            ),
            (
                PaceWindow {
                    length_secs: SEVEN_DAY_SECONDS,
                    reset_at: now + (SEVEN_DAY_SECONDS * 71) / 100,
                    now,
                },
                29.0,
            ),
        ];
        for (pace, at_pace) in paces {
            let under = at_pace - 0.1;
            let over = at_pace + 0.1;
            for width in [6, 8, 16] {
                for (used, past) in [(under, false), (at_pace, false), (over, true)] {
                    let used_bar = pace_bar(used, UsageDisplay::Used, width, Some(pace));
                    assert_eq!(used_bar.cells.len(), width + 1);
                    assert_eq!(filled_after_tick(&used_bar), past);
                    if past {
                        assert!(filled_before_tick_all(&used_bar));
                    }
                    assert_eq!(used_bar.ahead, past);

                    let left_bar = pace_bar(used, UsageDisplay::Left, width, Some(pace));
                    assert_eq!(left_bar.cells.len(), width + 1);
                    assert_eq!(filled_after_tick(&left_bar), !past);
                    if !past {
                        assert!(filled_before_tick_all(&left_bar));
                    }
                    assert_eq!(left_bar.ahead, past);
                }
            }
        }
    }

    #[test]
    fn zero_elapsed_in_percent_left_keeps_tick_at_last_position() {
        let now = 1_000_000;
        let pace = PaceWindow {
            length_secs: SEVEN_DAY_SECONDS,
            reset_at: now + SEVEN_DAY_SECONDS,
            now,
        };
        for width in [6, 8, 16] {
            let at_zero = pace_bar(0.0, UsageDisplay::Left, width, Some(pace));
            assert_eq!(tick_pos(&at_zero), Some(width - 1));
            assert!(filled_after_tick(&at_zero));
            assert!(!at_zero.ahead);

            let over_zero = pace_bar(0.1, UsageDisplay::Left, width, Some(pace));
            assert_eq!(tick_pos(&over_zero), Some(width - 1));
            assert!(!filled_after_tick(&over_zero));
            assert!(over_zero.ahead);
        }
    }

    #[test]
    fn narrow_bar_and_missing_reset_handle_tick_and_marks() {
        let now = 1_000_000;
        let week_pace = PaceWindow {
            length_secs: SEVEN_DAY_SECONDS,
            reset_at: now + SEVEN_DAY_SECONDS / 2,
            now,
        };
        let narrow = pace_bar(85.0, UsageDisplay::Used, 5, Some(week_pace));
        assert_eq!(narrow.cells.len(), 5);
        assert!(!narrow.has_tick());
        assert!(narrow.high && narrow.ahead);
        assert_eq!(
            narrow
                .cells
                .iter()
                .filter(|c| **c == BarCell::Filled)
                .count(),
            4
        );

        let five_hour = PaceWindow {
            length_secs: FIVE_HOUR_SECONDS,
            reset_at: now + FIVE_HOUR_SECONDS / 2,
            now,
        };
        let short_win = pace_bar(85.0, UsageDisplay::Used, 6, Some(five_hour));
        assert!(short_win.has_tick());
        assert!(short_win.high && !short_win.ahead);

        let no_reset = pace_bar(85.0, UsageDisplay::Used, 6, None);
        assert_eq!(no_reset.cells.len(), 6);
        assert!(!no_reset.has_tick());
        assert!(no_reset.high && !no_reset.ahead);

        let passed_reset = pace_bar(
            85.0,
            UsageDisplay::Used,
            6,
            Some(PaceWindow {
                length_secs: SEVEN_DAY_SECONDS,
                reset_at: now,
                now,
            }),
        );
        assert!(!passed_reset.has_tick());
        assert!(passed_reset.high && !passed_reset.ahead);
    }
}
