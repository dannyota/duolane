use ratatui::buffer::CellWidth;
use unicode_segmentation::UnicodeSegmentation;

pub fn truncate_at_char_boundary(text: &str, max_bytes: usize) -> &str {
    &text[..text.floor_char_boundary(max_bytes)]
}

#[derive(Clone, Copy)]
enum EscapeState {
    Text,
    Escape,
    EscapeIntermediate,
    Csi,
    String(bool),
}

fn is_invisible_format(ch: char) -> bool {
    matches!(
        ch,
        '\u{ad}'
            | '\u{600}'..='\u{605}'
            | '\u{61c}'
            | '\u{6dd}'
            | '\u{70f}'
            | '\u{890}'..='\u{891}'
            | '\u{8e2}'
            | '\u{180b}'..='\u{180f}'
            | '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{2064}'
            | '\u{2066}'..='\u{206f}'
            | '\u{fe00}'..='\u{fe0f}'
            | '\u{feff}'
            | '\u{fff9}'..='\u{fffb}'
            | '\u{110bd}'
            | '\u{110cd}'
            | '\u{13430}'..='\u{1343f}'
            | '\u{1bca0}'..='\u{1bca3}'
            | '\u{1d173}'..='\u{1d17a}'
            | '\u{e0000}'..='\u{e007f}'
            | '\u{e0100}'..='\u{e01ef}'
    )
}

pub fn terminal_text(text: &str) -> String {
    text.chars().filter(|ch| !ch.is_control()).collect()
}

pub fn filter_terminal_text(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    let mut state = EscapeState::Text;
    for ch in text.chars() {
        state = match ch {
            '\x18' | '\x1a' | '\u{9c}' => {
                state = EscapeState::Text;
                continue;
            }
            '\u{9b}' => {
                state = EscapeState::Csi;
                continue;
            }
            '\u{9d}' => {
                state = EscapeState::String(true);
                continue;
            }
            '\u{90}' | '\u{98}' | '\u{9e}' | '\u{9f}' => {
                state = EscapeState::String(false);
                continue;
            }
            '\x1b' => {
                state = EscapeState::Escape;
                continue;
            }
            _ => state,
        };
        state = match state {
            EscapeState::Text => match ch {
                c if c.is_control() || is_invisible_format(c) => EscapeState::Text,
                c => {
                    result.push(c);
                    EscapeState::Text
                }
            },
            EscapeState::Escape => match ch {
                '[' => EscapeState::Csi,
                ']' => EscapeState::String(true),
                'P' | 'X' | '^' | '_' => EscapeState::String(false),
                '\x20'..='\x2f' => EscapeState::EscapeIntermediate,
                '\x00'..='\x1f' | '\x7f' => EscapeState::Escape,
                _ => EscapeState::Text,
            },
            EscapeState::EscapeIntermediate => match ch {
                '\x20'..='\x2f' | '\x00'..='\x1f' | '\x7f' => EscapeState::EscapeIntermediate,
                _ => EscapeState::Text,
            },
            EscapeState::Csi => match ch {
                '\x40'..='\x7e' => EscapeState::Text,
                '\x1b' => EscapeState::Escape,
                _ => EscapeState::Csi,
            },
            EscapeState::String(osc) => match ch {
                '\x07' if osc => EscapeState::Text,
                _ => EscapeState::String(osc),
            },
        };
    }
    result
}

pub fn ellipsize_cells(text: &str, max_cells: usize) -> String {
    let total: usize = text
        .graphemes(true)
        .map(|grapheme| usize::from(grapheme.cell_width()))
        .sum();
    if total <= max_cells {
        return text.to_owned();
    }
    if max_cells == 0 {
        return String::new();
    }
    let mut used = 0;
    let mut end = 0;
    for (index, grapheme) in text.grapheme_indices(true) {
        let width = usize::from(grapheme.cell_width());
        if used + width > max_cells - 1 {
            break;
        }
        used += width;
        end = index + grapheme.len();
    }
    format!("{}…", &text[..end])
}
