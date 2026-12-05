use super::clipboard::{CopyResult, send};
use std::io::{self, Write};

#[test]
fn osc_encodes_utf8_and_rejects_empty_and_oversize() {
    let mut out = Vec::new();
    assert_eq!(send(&mut out, "é").unwrap(), CopyResult::Sent);
    assert_eq!(out, b"\x1b]52;c;w6k=\x1b\\");
    out.clear();
    assert_eq!(send(&mut out, " ").unwrap(), CopyResult::Empty);
    assert_eq!(
        send(&mut out, &"x".repeat(65_537)).unwrap(),
        CopyResult::TooLarge
    );
    assert!(out.is_empty());
    assert_eq!(
        send(&mut out, &"x".repeat(65_536)).unwrap(),
        CopyResult::Sent
    );
}

struct Partial {
    bytes: Vec<u8>,
    failed: bool,
}
impl Write for Partial {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if !self.failed && self.bytes.len() >= 3 {
            self.failed = true;
            return Err(io::Error::other("failure"));
        }
        let n = if self.failed {
            data.len()
        } else {
            data.len().min(3)
        };
        self.bytes.extend_from_slice(&data[..n]);
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn partial_write_closes_sequence_without_retry() {
    let mut out = Partial {
        bytes: Vec::new(),
        failed: false,
    };
    assert!(send(&mut out, "hello").is_err());
    assert_eq!(out.bytes, b"\x1b]5\x1b\\");
}
