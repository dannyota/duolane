use super::*;

#[test]
fn drain_stops_when_shutdown_is_requested() {
    struct Flood<'a>(&'a AtomicBool);
    impl Events for Flood<'_> {
        fn try_recv(&mut self) -> std::io::Result<Option<(Event, Instant)>> {
            self.0.store(true, Ordering::Release);
            Ok(Some((key(KeyCode::Char('A')), Instant::now())))
        }
        fn recv_timeout(&mut self, _: Duration) -> std::io::Result<Option<(Event, Instant)>> {
            Ok(None)
        }
    }
    let state = Shared::new();
    let mut terminal = Terminal::new(SharedBackend(state.0.backend.clone())).unwrap();
    run_loop(
        &state,
        &state.0.stop,
        &mut terminal,
        &mut Flood(&state.0.stop),
        &state,
        &mut state.clone(),
    )
    .unwrap();
    assert!(state.0.stop.load(Ordering::Acquire));
}

#[test]
fn review_dialog_shows_literal_separator_and_escapes_session_id() {
    let state = Shared::new();
    *state.0.session_id.borrow_mut() = "ab\n\u{202e}c".into();
    run(&state, vec![]);
    let backend = state.0.backend.borrow();
    let buffer = backend.buffer();
    let text: String = (0..30)
        .flat_map(|y| (0..100).map(move |x| buffer[(x, y)].symbol()))
        .collect();
    assert!(text.contains(r"Session: (untitled · ab\n\u{202e}c)"));
}

#[test]
fn review_dialog_escapes_upstream_title() {
    let state = Shared::new();
    state.0.running_ids.borrow_mut().push(uuid::Uuid::new_v4());
    *state.0.title.borrow_mut() = Some("title ·\n\u{202e}".into());
    run(&state, vec![]);
    let backend = state.0.backend.borrow();
    let buffer = backend.buffer();
    let text: String = (0..30)
        .flat_map(|y| (0..100).map(move |x| buffer[(x, y)].symbol()))
        .collect();
    assert!(text.contains(r"Session: title \u{b7}\n\u{202e}"));
}
