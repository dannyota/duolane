#![allow(dead_code)]

use ratatui::buffer::CellWidth;
use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone, Copy)]
enum State {
    Text,
    Escape,
    EscapeIntermediate,
    Csi,
    String(bool),
}

pub(super) fn screen_text(input: &str) -> String {
    let mut result = String::new();
    let mut joiners = Vec::new();
    let mut graphemes = input.grapheme_indices(true).peekable();
    let mut grapheme_end = 0;
    let mut state = State::Text;
    for (offset, ch) in input.char_indices() {
        if offset >= grapheme_end
            && let Some((start, grapheme)) = graphemes.next()
        {
            grapheme_end = start + grapheme.len();
        }
        state = match ch {
            '\x18' | '\x1a' | '\u{9c}' => {
                state = State::Text;
                continue;
            }
            '\u{9b}' => {
                state = State::Csi;
                continue;
            }
            '\u{9d}' => {
                state = State::String(true);
                continue;
            }
            '\u{90}' | '\u{98}' | '\u{9e}' | '\u{9f}' => {
                state = State::String(false);
                continue;
            }
            '\x1b' => {
                state = State::Escape;
                continue;
            }
            _ => state,
        };
        state = match state {
            State::Text => match ch {
                '\x1b' => State::Escape,
                '\u{9b}' => State::Csi,
                '\u{9d}' => State::String(true),
                '\u{90}' | '\u{98}' | '\u{9e}' | '\u{9f}' => State::String(false),
                '\n' | '\t' => {
                    result.push(' ');
                    joiners.push(false);
                    State::Text
                }
                c if c.is_control() => State::Text,
                c => {
                    result.push(c);
                    joiners.push(
                        c == '\u{200d}'
                            && offset + c.len_utf8() < grapheme_end
                            && input[offset + c.len_utf8()..grapheme_end]
                                .chars()
                                .next()
                                .is_some_and(is_pictographic),
                    );
                    State::Text
                }
            },
            State::Escape => match ch {
                '[' => State::Csi,
                ']' => State::String(true),
                'P' | 'X' | '^' | '_' => State::String(false),
                '\x20'..='\x2f' => State::EscapeIntermediate,
                '\x00'..='\x1f' | '\x7f' => State::Escape,
                _ => State::Text,
            },
            State::EscapeIntermediate => match ch {
                '\x20'..='\x2f' | '\x00'..='\x1f' | '\x7f' => State::EscapeIntermediate,
                _ => State::Text,
            },
            State::Csi => match ch {
                '\x40'..='\x7e' => State::Text,
                '\x1b' => State::Escape,
                _ => State::Csi,
            },
            State::String(osc) => match ch {
                '\x07' if osc => State::Text,
                _ => State::String(osc),
            },
        };
    }
    let chars: Vec<char> = result.chars().collect();
    let mut clean = String::new();
    for (index, &ch) in chars.iter().enumerate() {
        if ch == '\u{200d}' {
            if joiners[index] {
                clean.push(ch);
            }
        } else if matches!(ch, '\u{180b}'..='\u{180d}' | '\u{180f}' | '\u{fe00}'..='\u{fe0f}' | '\u{e0100}'..='\u{e01ef}')
        {
            if matches!(ch, '\u{fe0e}' | '\u{fe0f}')
                && index > 0
                && is_pictographic(chars[index - 1])
            {
                clean.push(ch);
            }
        } else if !is_format(ch) {
            clean.push(ch);
        }
    }
    clean
}

fn is_pictographic(ch: char) -> bool {
    format!("{ch}\u{200d}😀").graphemes(true).count() == 1
}

fn is_format(ch: char) -> bool {
    matches!(ch, '\u{ad}' | '\u{600}'..='\u{605}' | '\u{61c}' | '\u{6dd}' | '\u{70f}' | '\u{890}'..='\u{891}' | '\u{8e2}' | '\u{180e}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2064}' | '\u{2066}'..='\u{206f}' | '\u{feff}' | '\u{fff9}'..='\u{fffb}' | '\u{110bd}' | '\u{110cd}' | '\u{13430}'..='\u{1343f}' | '\u{1bca0}'..='\u{1bca3}' | '\u{1d173}'..='\u{1d17a}' | '\u{e0000}'..='\u{e007f}')
}

fn width(input: &str) -> usize {
    input
        .graphemes(true)
        .map(|g| usize::from(g.cell_width()))
        .sum()
}

fn prefix(input: &str, cells: usize) -> &str {
    let mut used = 0;
    let mut end = 0;
    for (index, grapheme) in input.grapheme_indices(true) {
        let width = usize::from(grapheme.cell_width());
        if width > cells - used {
            break;
        }
        used += width;
        end = index + grapheme.len();
    }
    &input[..end]
}

pub(super) fn fit(input: &str, cells: usize) -> String {
    let text = screen_text(input);
    if width(&text) <= cells {
        return text;
    }
    if cells == 0 {
        return String::new();
    }
    format!("{}…", prefix(&text, cells - 1))
}

pub(super) fn fit_middle(path: &str, cells: usize) -> String {
    let text = screen_text(path);
    if width(&text) <= cells {
        return text;
    }
    if cells == 0 {
        return String::new();
    }
    let Some(slash) = text.rfind('/') else {
        return fit(&text, cells);
    };
    let Some((start, separator)) = text
        .grapheme_indices(true)
        .rfind(|(start, _)| *start <= slash)
    else {
        return fit(&text, cells);
    };
    let suffix = &text[start..];
    let suffix_width = width(suffix);
    if suffix_width > cells {
        return fit(&text[start + separator.len()..], cells);
    }
    if suffix_width == cells {
        return suffix.to_owned();
    }
    let before = prefix(&text[..start], cells - suffix_width - 1);
    format!("{before}…{suffix}")
}

pub(super) fn wrap(input: &str, cells: usize, indent: usize) -> Vec<String> {
    let text = screen_text(input);
    if cells == 0 {
        return vec![String::new()];
    }
    let mut lines = Vec::new();
    let mut line = String::new();
    let mut width = 0;
    let padding = indent.min(cells.saturating_sub(1));
    for grapheme in text.graphemes(true) {
        let size = usize::from(grapheme.cell_width());
        if size > cells {
            continue;
        }
        if width + size > cells {
            lines.push(line);
            let pad = padding.min(cells - size);
            line = " ".repeat(pad);
            width = pad;
        }
        line.push_str(grapheme);
        width += size;
    }
    lines.push(line);
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removes_terminal_sequences_and_preserves_text() {
        for sequence in [
            "\x1b[31m",
            "\u{9b}31m",
            "\x1b]title\x07",
            "\x1b]title\x1b\\",
            "\x1bPdata\x1b\\",
            "\x1bXdata\x1b\\",
            "\x1b^data\x1b\\",
            "\x1b_data\x1b\\",
            "\x1b(0",
            "\x1b7",
            "\u{90}data\u{9c}",
        ] {
            assert_eq!(screen_text(&format!("a{sequence}b")), "ab");
        }
        for sequence in [
            "\x1b[31",
            "\x1b]title",
            "\x1bPdata",
            "\x1bXdata",
            "\x1b^data",
            "\x1b_data",
            "\x1b(",
            "\u{9b}31",
        ] {
            assert_eq!(screen_text(&format!("a{sequence}")), "a");
        }
        assert_eq!(
            screen_text("a\n\tb\u{202e}\u{200b}\u{200d}\u{feff}c\u{85}"),
            "a  bc"
        );
    }

    #[test]
    fn fits_graphemes_by_cell_width() {
        assert_eq!(fit("a界bc", 4), "a界…");
        assert_eq!(fit("e\u{301}xyz", 2), "e\u{301}…");
        assert_eq!(screen_text("👩\u{200d}💻"), "👩\u{200d}💻");
        assert_eq!(screen_text("a\u{200d}b\u{200d}"), "ab");
        assert_eq!(screen_text("👩\u{200d}\u{200d}💻"), "👩💻");
        assert_eq!(fit("👩\u{200d}💻abc", 3), "👩\u{200d}💻…");
        assert_eq!(fit("👩\u{200d}💻abc", 2), "…");
        assert_eq!(wrap("👩\u{200d}💻a", 2, 0), vec!["👩\u{200d}💻", "a"]);
        assert_eq!(fit("界", 1), "…");
        assert_eq!(fit("abc", 0), "");
    }

    #[test]
    fn keeps_path_component_when_it_fits() {
        assert_eq!(fit_middle("/home/long/project", 10), "/…/project");
        assert_eq!(fit_middle("/a/b", 10), "/a/b");
    }

    #[test]
    fn cancels_and_restarts_sequences() {
        assert_eq!(screen_text("a\x1b[12\u{9d}hidden\x07b"), "ab");
        assert_eq!(screen_text("a\x1b[12\x18b\x1b]hidden\x1ab"), "abb");
        assert_eq!(screen_text("a\x1bPbad\x1b]hidden\x07b"), "ab");
        assert_eq!(screen_text("a\x1b\0]hidden\x07b"), "ab");
        assert_eq!(screen_text("a\x1b(\x7f0b"), "ab");
    }

    #[test]
    fn removes_format_characters_and_checks_emoji_context() {
        assert_eq!(
            screen_text("a\u{ad}\u{206a}\u{206f}\u{e0001}\u{fff9}b"),
            "ab"
        );
        assert_eq!(screen_text("a\u{200d}\u{301}"), "a\u{301}");
        assert_eq!(screen_text("👩\u{903}\u{200d}💻"), "👩\u{903}💻");
        assert_eq!(screen_text("x\u{180b}\u{180c}\u{180d}\u{180f}"), "x");
        assert_eq!(
            screen_text("\u{600}\u{13430}\u{1d173}\u{e0000}a\u{e0100}"),
            "a"
        );
        assert!(is_pictographic('☀'));
        assert!(is_pictographic('👩'));
        assert!(!is_pictographic('a'));
        assert!(!is_pictographic('1'));
        assert_eq!(
            screen_text("a\u{fe0f} ☀\u{fe0f} 👩\u{200d}💻"),
            "a ☀\u{fe0f} 👩\u{200d}💻"
        );
    }

    #[test]
    fn measures_the_same_graphemes_as_ratatui() {
        assert_eq!(fit("ｶﾞ", 1), "…");
        assert_eq!(fit("لا", 1), "…");
        assert_eq!(wrap("ｶﾞa", 2, 0), vec!["ｶﾞ", "a"]);
    }

    #[test]
    fn preserves_the_final_component_on_grapheme_boundaries() {
        assert_eq!(fit_middle("/long/project", 7), "project");
        assert_eq!(fit_middle("/long/project", 9), "…/project");
        assert_eq!(fit_middle("/long/\u{301}name", 4), "name");
        assert_eq!(fit_middle("~/src/build/project", 11), "~/…/project");
        assert_eq!(fit_middle("/long/\u{301}name", 6), "…/\u{301}name");
        let path = fit_middle("/some/verylong\u{0d4e}/project", 9);
        assert!(path.ends_with("project"));
        assert!(width(&path) <= 9);
    }

    #[test]
    fn wraps_with_hanging_indent_and_cell_bounds() {
        assert_eq!(wrap("ab界cd", 4, 1), vec!["ab界", " cd"]);
        assert_eq!(wrap("e\u{301}界x", 2, 1), vec!["e\u{301}", "界", " x"]);
        assert_eq!(wrap("界x", 1, 5), vec!["x"]);
    }
}
