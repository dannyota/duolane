use super::*;
use std::io::Write;
use std::sync::{Arc, Mutex, atomic::AtomicBool, mpsc};

struct Partial {
    bytes: Vec<u8>,
    calls: usize,
}

impl Write for Partial {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.calls += 1;
        match self.calls {
            1 => {
                self.bytes.extend_from_slice(&data[..5]);
                Ok(5)
            }
            2 => Err(io::Error::other("synthetic failure")),
            _ => {
                self.bytes.extend_from_slice(data);
                Ok(data.len())
            }
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn partial_copy_closes_sequence_and_notice_expires() {
    let mut notices = Notices::default();
    let mut writer = Partial {
        bytes: Vec::new(),
        calls: 0,
    };
    let now = Instant::now();
    assert!(notices.send(
        Effect::Copy("toy".into()),
        &mut |text| clipboard::send(&mut writer, text),
        || now
    ));
    assert_eq!(writer.bytes, b"\x1b]52;\x1b\\");
    assert_eq!(
        notices.text(now + Duration::from_millis(1999)),
        Some("Copy request failed")
    );
    assert_eq!(notices.text(now + Duration::from_secs(2)), None);
    assert_eq!(writer.calls, 3);
}

#[derive(Clone)]
struct SharedWriter(Arc<Mutex<Vec<u8>>>);
impl Write for SharedWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn watchdog_restore_waits_for_output_and_revokes_ownership() {
    let bytes = Arc::new(Mutex::new(Vec::new()));
    let entered = Arc::new(AtomicBool::new(true));
    let (locked_tx, locked_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let writer = SharedWriter(bytes.clone());
    let writing = std::thread::spawn(move || {
        let _guard = lock();
        locked_tx.send(()).unwrap();
        release_rx
            .recv_timeout(crate::test_watchdog::TEST_WATCHDOG)
            .unwrap();
        clipboard::send(&mut writer.clone(), "toy").unwrap();
    });
    locked_rx
        .recv_timeout(crate::test_watchdog::TEST_WATCHDOG)
        .unwrap();
    let (started_tx, started_rx) = mpsc::channel();
    let restore_entered = entered.clone();
    let mut restore_writer = SharedWriter(bytes.clone());
    let restoring = std::thread::spawn(move || {
        started_tx.send(()).unwrap();
        super::super::restore_terminal_output_with(&restore_entered, &mut restore_writer, || {});
    });
    started_rx
        .recv_timeout(crate::test_watchdog::TEST_WATCHDOG)
        .unwrap();
    release_tx.send(()).unwrap();
    writing.join().unwrap();
    restoring.join().unwrap();
    let output = bytes.lock().unwrap();
    assert!(output.starts_with(b"\x1b]52;c;dG95\x1b\\"));
    assert!(output.windows(8).any(|part| part == b"\x1b[?1004l"));
    assert!(!entered.load(Ordering::Acquire));
}

#[test]
fn empty_and_oversized_intents_do_not_write() {
    let mut notices = Notices::default();
    let mut output = Vec::new();
    let now = Instant::now();
    assert!(!notices.send(
        Effect::Copy(" ".into()),
        &mut |text| clipboard::send(&mut output, text),
        || now
    ));
    assert_eq!(notices.text(now), None);
    assert!(!notices.send(
        Effect::TooLarge,
        &mut |text| clipboard::send(&mut output, text),
        || now
    ));
    assert_eq!(
        notices.text(now),
        Some("Copy not sent: selection exceeds 64 KiB")
    );
    assert!(output.is_empty());
}

#[test]
fn raw_cleanup_and_revocation_precede_blocked_output_restore() {
    let entered = Arc::new(AtomicBool::new(true));
    let (locked_tx, locked_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let blocker = std::thread::spawn(move || {
        let _guard = lock();
        locked_tx.send(()).unwrap();
        release_rx
            .recv_timeout(crate::test_watchdog::TEST_WATCHDOG)
            .unwrap();
    });
    locked_rx
        .recv_timeout(crate::test_watchdog::TEST_WATCHDOG)
        .unwrap();
    let (clean_tx, clean_rx) = mpsc::channel();
    let restore_entered = entered.clone();
    let restore = std::thread::spawn(move || {
        super::super::restore_terminal_output_with(&restore_entered, &mut Vec::new(), || {
            clean_tx.send(()).unwrap();
        });
    });
    let cleaned_while_blocked = clean_rx.recv_timeout(Duration::from_millis(250)).is_ok();
    let revoked_while_blocked = !entered.load(Ordering::Acquire);
    release_tx.send(()).unwrap();
    blocker.join().unwrap();
    restore.join().unwrap();
    assert!(cleaned_while_blocked);
    assert!(revoked_while_blocked);
}
