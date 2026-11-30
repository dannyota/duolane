use super::*;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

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
fn escape_clears_quit_prompt_before_rejecting_permission() {
    let escape = key(KeyCode::Esc);
    assert_eq!(
        key_action(escape, true, false, true, 2),
        KeyAction::ClearPrompt
    );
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
fn new_request_resets_allow_delay() {
    let start = std::time::Instant::now();
    let first = uuid::Uuid::new_v4();
    let second = uuid::Uuid::new_v4();
    let mut shown = None;
    assert!(track_request(&mut shown, Some(first), start));
    assert!(!allow_ready(
        shown.unwrap().1,
        start + Duration::from_millis(100)
    ));
    assert!(allow_ready(
        shown.unwrap().1,
        start + Duration::from_millis(800)
    ));
    let next = start + Duration::from_millis(800);
    assert!(track_request(&mut shown, Some(second), next));
    assert!(!allow_ready(
        shown.unwrap().1,
        next + Duration::from_millis(100)
    ));
}

#[test]
fn fresh_zero_running_quits_without_prompt() {
    assert_eq!(
        key_action(key(KeyCode::Char('q')), false, false, false, 0),
        KeyAction::Quit
    );
}

#[test]
fn approval_requires_fresh_two_key_sequence_for_same_request() {
    let first = uuid::Uuid::new_v4();
    let second = uuid::Uuid::new_v4();
    let a = key(KeyCode::Char('A'));
    let enter = key(KeyCode::Enter);
    let start = std::time::Instant::now();
    let now = start + Duration::from_millis(800);
    let mut state = ApprovalState::default();
    state.draw(Some(first), true, start);
    for _ in 0..4 {
        assert!(!state.key(first, a, now));
    }
    state.armed = None;
    for _ in 0..4 {
        assert!(!state.key(first, enter, now));
    }
    assert!(!state.key(first, a, start + Duration::from_millis(100)));
    assert!(!state.key(first, enter, now));
    assert!(!state.key(first, a, now));
    state.draw(Some(first), true, now);
    assert!(state.key(first, enter, now + Duration::from_millis(400)));
    assert!(!state.key(first, a, now));
    state.draw(Some(second), true, now);
    assert!(!state.key(second, enter, now + Duration::from_millis(400)));
    state.draw(Some(first), true, start);
    assert!(!state.key(first, a, now));
    assert!(!state.key(first, key(KeyCode::Char('x')), now));
    assert!(!state.key(first, enter, now + Duration::from_millis(400)));
}

#[test]
fn confirmation_requires_time_and_rendered_footer() {
    let start = std::time::Instant::now();
    let id = uuid::Uuid::new_v4();
    let mut state = ApprovalState::default();
    state.draw(Some(id), true, start);
    let a = key(KeyCode::Char('A'));
    let enter = key(KeyCode::Enter);
    assert!(!state.key(id, a, start + Duration::from_millis(800)));
    state.draw(Some(id), true, start + Duration::from_millis(801));
    assert!(!state.key(id, enter, start + Duration::from_millis(850)));
    assert!(!state.key(id, a, start + Duration::from_millis(900)));
    assert!(!state.key(id, enter, start + Duration::from_millis(1300)));
    assert!(!state.key(id, a, start + Duration::from_millis(1400)));
    state.draw(Some(id), true, start + Duration::from_millis(1401));
    assert!(state.key(id, enter, start + Duration::from_millis(1800)));
}

#[test]
fn resize_prompt_does_not_start_allow_clock() {
    let start = std::time::Instant::now();
    let id = uuid::Uuid::new_v4();
    let mut state = ApprovalState::default();
    state.draw(Some(id), false, start);
    state.draw(Some(id), true, start + Duration::from_secs(5));
    assert!(!state.key(
        id,
        key(KeyCode::Char('A')),
        start + Duration::from_millis(5100)
    ));
    assert!(state.armed.is_none());
}

#[test]
fn confirmation_delay_starts_when_footer_is_drawn() {
    let start = std::time::Instant::now();
    let id = uuid::Uuid::new_v4();
    let mut state = ApprovalState::default();
    state.draw(Some(id), true, start);
    let a = key(KeyCode::Char('A'));
    let enter = key(KeyCode::Enter);
    state.key(id, a, start + Duration::from_millis(800));
    state.draw(Some(id), true, start + Duration::from_millis(1100));
    assert!(!state.key(id, enter, start + Duration::from_millis(1200)));
    state.key(id, a, start + Duration::from_millis(1300));
    state.draw(Some(id), true, start + Duration::from_millis(1400));
    assert!(state.key(id, enter, start + Duration::from_millis(1800)));
}

#[test]
fn queued_keys_reject_or_disarm_without_approval() {
    assert_eq!(
        queued_action(&Event::Key(key(KeyCode::Esc))),
        QueueAction::Reject
    );
    assert_eq!(
        queued_action(&Event::Key(key(KeyCode::Char('x')))),
        QueueAction::Disarm
    );
    assert_eq!(
        queued_action(&Event::Key(key(KeyCode::Enter))),
        QueueAction::Disarm
    );
}
