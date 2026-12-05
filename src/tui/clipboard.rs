use std::io::{self, Write};

use base64::{Engine, engine::general_purpose::STANDARD};

pub(super) const MAX_COPY_BYTES: usize = 65_536;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum CopyResult {
    Sent,
    Empty,
    TooLarge,
}

pub(super) fn send(writer: &mut impl Write, text: &str) -> io::Result<CopyResult> {
    if text.len() > MAX_COPY_BYTES {
        return Ok(CopyResult::TooLarge);
    }
    if text.trim().is_empty() {
        return Ok(CopyResult::Empty);
    }
    let sequence = format!("\x1b]52;c;{}\x1b\\", STANDARD.encode(text));
    if let Err(error) = writer
        .write_all(sequence.as_bytes())
        .and_then(|()| writer.flush())
    {
        let _ = writer.write_all(b"\x1b\\");
        let _ = writer.flush();
        return Err(error);
    }
    Ok(CopyResult::Sent)
}
