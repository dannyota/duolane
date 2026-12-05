use super::*;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

#[test]
fn drain_rejects_visible_escape_but_discards_stale_escape() {
    let start = std::time::Instant::now();
    let previous = uuid::Uuid::new_v4();
    let current = uuid::Uuid::new_v4();
    let escape = Event::Key(key(KeyCode::Esc));
    let shown = Some((current, start));
    assert_eq!(
        input::disposition(
            &escape,
            start - Duration::from_millis(1),
            shown,
            Some(current),
            true
        ),
        input::Disposition::Ignore
    );
    assert_eq!(
        input::disposition(&escape, start, shown, Some(current), true),
        input::Disposition::Reject(current)
    );
    assert_eq!(
        input::disposition(&escape, start, Some((previous, start)), Some(current), true),
        input::Disposition::Ignore
    );
}

#[test]
fn stale_events_are_discarded_and_paste_always_resets() {
    let start = std::time::Instant::now();
    let id = uuid::Uuid::new_v4();
    let shown = Some((id, start));
    let a = Event::Key(key(KeyCode::Char('A')));
    assert_eq!(
        input::disposition(&a, start - Duration::from_millis(1), shown, Some(id), false),
        input::Disposition::Ignore
    );
    assert_eq!(
        input::disposition(&a, start, shown, Some(id), false),
        input::Disposition::Process
    );
    let paste = Event::Paste("text".into());
    assert_eq!(
        input::disposition(
            &paste,
            start - Duration::from_millis(1),
            shown,
            Some(id),
            true
        ),
        input::Disposition::Process
    );
}

#[test]
fn event_source_preserves_read_time_and_joins_on_drop() {
    let exited = std::sync::Arc::new(AtomicBool::new(false));
    let marker = exited.clone();
    let (tx, rx) = std::sync::mpsc::channel();
    let mut source = input::EventSource::spawn(
        move |_| {
            if let Ok(event) = rx.try_recv() {
                Ok(Some(event))
            } else {
                std::thread::sleep(Duration::from_millis(1));
                Ok(None)
            }
        },
        move || {
            marker.store(true, Ordering::Release);
        },
    );
    let before = std::time::Instant::now();
    tx.send(Event::Key(key(KeyCode::Enter))).unwrap();
    let (_, stamp) = source
        .recv_timeout(Duration::from_secs(1))
        .unwrap()
        .unwrap();
    assert!(stamp >= before && stamp <= std::time::Instant::now());
    drop(source);
    assert!(exited.load(Ordering::Acquire));
}

#[test]
fn terminal_guard_blocks_sigttou_and_restores_thread_mask() {
    std::thread::spawn(|| unsafe {
        let mut before: libc::sigset_t = std::mem::zeroed();
        assert_eq!(
            libc::pthread_sigmask(libc::SIG_SETMASK, std::ptr::null(), &mut before),
            0
        );
        {
            let _guard = SigttouGuard::new().unwrap();
            let mut during: libc::sigset_t = std::mem::zeroed();
            assert_eq!(
                libc::pthread_sigmask(libc::SIG_SETMASK, std::ptr::null(), &mut during),
                0
            );
            assert_eq!(libc::sigismember(&during, libc::SIGTTOU), 1);
        }
        let mut after: libc::sigset_t = std::mem::zeroed();
        assert_eq!(
            libc::pthread_sigmask(libc::SIG_SETMASK, std::ptr::null(), &mut after),
            0
        );
        for signal in 1..=128 {
            assert_eq!(
                libc::sigismember(&before, signal),
                libc::sigismember(&after, signal)
            );
        }
    })
    .join()
    .unwrap();
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

#[test]
fn quit_without_running_tasks_is_immediate() {
    assert_eq!(
        key_action(key(KeyCode::Char('q')), false, false, false, 0),
        KeyAction::Quit
    );
}

#[test]
fn running_tasks_require_confirmation_and_escape_cancels() {
    let quit = key(KeyCode::Char('q'));
    assert_eq!(
        key_action(quit, false, false, false, 2),
        KeyAction::ShowPrompt
    );
    assert_eq!(
        key_action(key(KeyCode::Esc), false, false, true, 2),
        KeyAction::ClearPrompt
    );
    for _ in 0..4 {
        assert_eq!(
            key_action(quit, false, false, true, 2),
            KeyAction::ClearPrompt
        );
    }
    assert_eq!(
        key_action(key(KeyCode::Char('y')), false, false, true, 2),
        KeyAction::Quit
    );
}

#[test]
fn release_is_ignored_and_repeat_rejects() {
    let repeat = KeyEvent::new_with_kind(KeyCode::Esc, KeyModifiers::NONE, KeyEventKind::Repeat);
    let release = KeyEvent::new_with_kind(KeyCode::Esc, KeyModifiers::NONE, KeyEventKind::Release);
    assert_eq!(key_action(repeat, true, true, true, 1), KeyAction::Reject);
    assert_eq!(key_action(release, true, true, true, 1), KeyAction::None);
}

#[test]
fn escape_rejects_permission_before_quit_prompt() {
    let escape = key(KeyCode::Esc);
    assert_eq!(key_action(escape, true, false, true, 2), KeyAction::Reject);
    assert_eq!(key_action(escape, true, false, false, 2), KeyAction::Reject);
}

#[test]
fn quit_prompt_is_invalid_when_permission_head_changes() {
    let a = uuid::Uuid::new_v4();
    let b = uuid::Uuid::new_v4();
    let mut prompt = QuitPrompt::default();
    prompt.open(Some(a));
    assert!(prompt.valid(Some(a)));
    assert!(!prompt.valid(Some(b)));
    prompt.reconcile(Some(b));
    assert!(!prompt.is_open());
    assert_eq!(
        key_action(key(KeyCode::Char('y')), true, true, prompt.is_open(), 1),
        KeyAction::Review
    );
}

#[test]
fn review_quit_prompt_dismisses_when_running_set_changes() {
    let request = uuid::Uuid::new_v4();
    let task = uuid::Uuid::new_v4();
    let other = uuid::Uuid::new_v4();
    let mut prompt = QuitPrompt::default();
    prompt.open(Some(request));
    prompt.bind_running(vec![task]);
    prompt.reconcile_running(&[task, other]);
    assert!(!prompt.is_open());
}

#[test]
fn fresh_zero_running_quits_without_prompt() {
    assert_eq!(
        key_action(key(KeyCode::Char('q')), false, false, false, 0),
        KeyAction::Quit
    );
}

#[test]
fn blocked_input_reader_does_not_block_drop() {
    let (started_tx, started_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let source = input::EventSource::spawn(
        move |_| {
            let _ = started_tx.send(());
            let _ = release_rx.recv();
            Ok(None)
        },
        || {},
    );
    started_rx.recv().unwrap();
    let releaser = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(500));
        release_tx.send(()).unwrap();
    });
    let start = std::time::Instant::now();
    drop(source);
    assert!(start.elapsed() < Duration::from_millis(400));
    releaser.join().unwrap();
}

#[test]
fn terminal_restore_is_owned_once_and_skips_headless() {
    let entered = AtomicBool::new(false);
    let count = std::cell::Cell::new(0);
    restore_once(&entered, || count.set(count.get() + 1));
    entered.store(true, Ordering::Release);
    restore_once(&entered, || count.set(count.get() + 1));
    restore_once(&entered, || count.set(count.get() + 1));
    assert_eq!(count.get(), 1);
}

#[test]
fn terminal_restore_disables_mouse_only_when_entered() {
    let entered = AtomicBool::new(false);
    let mut output = Vec::new();
    restore_terminal_output_with(&entered, &mut output, || {});
    assert!(output.is_empty());
    entered.store(true, Ordering::Release);
    restore_terminal_output_with(&entered, &mut output, || {});
    assert!(output.windows(8).any(|bytes| bytes == b"\x1b[?1000l"));
    assert!(output.windows(8).any(|bytes| bytes == b"\x1b[?1004l"));
    assert!(!output.windows(5).any(|bytes| bytes == b"\x1b]22;"));
    let length = output.len();
    restore_terminal_output_with(&entered, &mut output, || {});
    assert_eq!(output.len(), length);
}

#[test]
fn invalid_and_overlong_input_invalidate_code() {
    let mut state = ApprovalState::default();
    state.prepare_code();
    let now = std::time::Instant::now();
    state.drawn = Some(now);
    for ch in "ACDE".chars() {
        state.key(key(KeyCode::Char(ch)), now);
    }
    state.key(key(KeyCode::Char('A')), now);
    assert!(state.typed.is_empty() && state.drawn.is_none());
    state.prepare_code();
    state.drawn = Some(now);
    state.key(key(KeyCode::Char('A')), now);
    state.key(key(KeyCode::Char('B')), now);
    assert!(state.typed.is_empty() && state.drawn.is_none());
}

#[test]
fn alt_key_rejects_visible_request() {
    let now = std::time::Instant::now();
    let id = uuid::Uuid::new_v4();
    let alt = Event::Key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::ALT));
    assert_eq!(
        input::disposition(&alt, now, Some((id, now)), Some(id), false),
        input::Disposition::Reject(id)
    );
}

#[test]
fn input_worker_stops_before_terminal_restore() {
    let stopped = std::sync::Arc::new(AtomicBool::new(false));
    let marker = stopped.clone();
    let source = input::EventSource::spawn(
        |_| {
            std::thread::sleep(Duration::from_millis(1));
            Ok(None)
        },
        move || marker.store(true, Ordering::Release),
    );
    stop_input_and_restore(Some(source), || assert!(stopped.load(Ordering::Acquire)));
}
