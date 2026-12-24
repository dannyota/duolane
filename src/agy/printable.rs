use std::io::Write;
use std::path::Path;

use anyhow::Result;
use serde_json::Value;

pub(super) fn safe_text(text: &str) -> String {
    text.chars().filter(|c| {
        (*c == '\n' || !c.is_control()) && !matches!(*c as u32, 0x00ad | 0x0600..=0x0605 | 0x061c | 0x06dd | 0x070f | 0x0890..=0x0891 | 0x08e2 | 0x180e | 0x200b..=0x200f | 0x202a..=0x202e | 0x2060..=0x206f | 0xfeff | 0xfff9..=0xfffb | 0x110bd | 0x110cd | 0x13430..=0x1343f | 0x1bca0..=0x1bca3 | 0x1d173..=0x1d17a | 0xe0001 | 0xe0020..=0xe007f)
    }).collect()
}

pub(super) fn shell_single_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

pub(super) fn single_line(text: &str) -> String {
    safe_text(text)
        .chars()
        .filter(|c| !matches!(*c, '\n' | '\u{2028}' | '\u{2029}'))
        .collect()
}

pub(super) fn quoted_path(path: &Path) -> String {
    shell_single_quote(&single_line(&path.to_string_lossy()))
}

pub(super) fn write_json(mut writer: impl Write, value: &Value) -> Result<()> {
    let json = serde_json::to_string(value)?;
    let mut output = String::with_capacity(json.len());
    for ch in json.chars() {
        if ch.is_control() {
            use std::fmt::Write as _;
            write!(output, "\\u{:04x}", ch as u32)?;
        } else {
            output.push(ch);
        }
    }
    writeln!(writer, "{output}")?;
    writer.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{quoted_path, safe_text};

    #[test]
    fn terminal_text_preserves_newlines_and_removes_controls() {
        assert_eq!(
            safe_text("first\nsecond\u{1b}[31m\u{202e}"),
            "first\nsecond[31m"
        );
    }

    #[test]
    fn quoted_path_filters_then_quotes() {
        assert_eq!(quoted_path(Path::new("/work/plain")), "'/work/plain'");
        assert_eq!(
            quoted_path(Path::new("/o'wn\ner\u{202e}/p\u{1b}x")),
            "'/o'\\''wner/px'"
        );
        assert_eq!(
            quoted_path(Path::new("/work/a\u{2028}b\u{2029}c")),
            "'/work/abc'"
        );
    }
}
