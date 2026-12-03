use std::sync::atomic::{AtomicU8, Ordering};

const FILE: &str = "monitor-usage-display";
const UNREAD: u8 = 0;
const USED: u8 = 1;
const LEFT: u8 = 2;

static MODE: AtomicU8 = AtomicU8::new(UNREAD);

#[cfg(unix)]
fn load() -> u8 {
    crate::claude_accounts::store::checked_dir(&crate::paths::state_dir(), false)
        .ok()
        .flatten()
        .and_then(|dir| crate::claude_accounts::store::private_read(&dir, FILE, 16).ok())
        .flatten()
        .filter(|bytes| bytes.trim_ascii() == b"left")
        .map_or(USED, |_| LEFT)
}

#[cfg(not(unix))]
fn load() -> u8 {
    USED
}

#[cfg(unix)]
fn save(left: bool) -> bool {
    crate::claude_accounts::store::checked_dir(&crate::paths::state_dir(), true)
        .ok()
        .flatten()
        .is_some_and(|dir| {
            crate::claude_accounts::store::private_replace(
                &dir,
                FILE,
                if left { b"left\n" } else { b"used\n" },
            )
            .is_ok()
        })
}

#[cfg(not(unix))]
fn save(_: bool) -> bool {
    false
}

pub(in crate::tui) fn left() -> bool {
    let mode = match MODE.load(Ordering::Relaxed) {
        UNREAD => {
            let mode = load();
            let _ = MODE.compare_exchange(UNREAD, mode, Ordering::Relaxed, Ordering::Relaxed);
            MODE.load(Ordering::Relaxed)
        }
        mode => mode,
    };
    mode == LEFT
}

pub(in crate::tui) fn toggle() -> bool {
    let left = !left();
    MODE.store(if left { LEFT } else { USED }, Ordering::Relaxed);
    save(left)
}

pub(in crate::tui) fn shown(used: u64) -> u64 {
    if left() {
        100u64.saturating_sub(used.min(100))
    } else {
        used.min(100)
    }
}

pub(in crate::tui) fn suffix() -> &'static str {
    if left() { " LEFT" } else { "" }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn the_choice_flips_the_shown_percent_and_survives_a_reload() {
        assert!(!left());
        assert_eq!((shown(30), suffix()), (30, ""));
        assert!(toggle());
        assert_eq!((shown(30), suffix()), (70, " LEFT"));
        MODE.store(UNREAD, Ordering::Relaxed);
        assert!(left());
        assert!(toggle());
        MODE.store(UNREAD, Ordering::Relaxed);
        assert!(!left());
    }
}
