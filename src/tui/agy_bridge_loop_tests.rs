use super::*;
use ratatui::{
    backend::{Backend, ClearType, TestBackend, WindowSize},
    buffer::Cell as BufferCell,
    layout::{Position, Size},
};
use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    rc::Rc,
    time::{Instant, SystemTime},
};

#[derive(Clone)]
struct Shared(Rc<State>);
struct State {
    start: Instant,
    now: Cell<Instant>,
    head: Cell<uuid::Uuid>,
    details: RefCell<String>,
    title: RefCell<Option<String>>,
    session_id: RefCell<String>,
    generation: Cell<u64>,
    size: Cell<(u16, u16)>,
    frame_size: Cell<Option<(u16, u16)>>,
    confirmation_error: Cell<bool>,
    running_ids: RefCell<Vec<uuid::Uuid>>,
    decisions: RefCell<Vec<(uuid::Uuid, bool, Option<u64>)>>,
    stop: AtomicBool,
    running: Cell<u64>,
    backend: Rc<RefCell<TestBackend>>,
    captures: RefCell<Vec<(String, String, bool)>>,
}
impl Shared {
    fn new() -> Self {
        let start = Instant::now();
        Self(Rc::new(State {
            start,
            now: Cell::new(start),
            head: Cell::new(uuid::Uuid::new_v4()),
            details: RefCell::new("{}".into()),
            title: RefCell::new(None),
            session_id: RefCell::new("session".into()),
            generation: Cell::new(1),
            size: Cell::new((100, 30)),
            frame_size: Cell::new(None),
            confirmation_error: Cell::new(false),
            running_ids: RefCell::new(Vec::new()),
            decisions: RefCell::new(Vec::new()),
            stop: AtomicBool::new(false),
            running: Cell::new(0),
            backend: Rc::new(RefCell::new(TestBackend::new(100, 30))),
            captures: RefCell::new(Vec::new()),
        }))
    }
    fn at(&self, ms: u64) -> Instant {
        self.0.start + Duration::from_millis(ms)
    }
    fn capture(&self) {
        let backend = self.0.backend.borrow();
        let buffer = backend.buffer();
        let area = buffer.area;
        let rows: Vec<String> = (0..area.height)
            .map(|y| (0..area.width).map(|x| buffer[(x, y)].symbol()).collect())
            .collect();
        let instruction = rows
            .iter()
            .find_map(|row| row.find("Type ").map(|at| &row[at + 5..]));
        let code = instruction
            .map(|s| s.chars().take(4).collect())
            .unwrap_or_default();
        let input = rows
            .iter()
            .find_map(|row| {
                row.find("Input: ")
                    .map(|at| row[at + 7..].trim_end_matches([' ', '│']).to_owned())
            })
            .unwrap_or_default();
        let prompt = rows
            .iter()
            .any(|row| row.contains("Stop the bridge? y/N") || row.contains("Stop? y/N"));
        self.0.captures.borrow_mut().push((code, input, prompt));
    }
}
struct SharedBackend(Rc<RefCell<TestBackend>>);
impl Backend for SharedBackend {
    type Error = std::io::Error;
    fn draw<'a, I: Iterator<Item = (u16, u16, &'a BufferCell)>>(
        &mut self,
        content: I,
    ) -> std::io::Result<()> {
        self.0.borrow_mut().draw(content).unwrap();
        Ok(())
    }
    fn hide_cursor(&mut self) -> std::io::Result<()> {
        self.0.borrow_mut().hide_cursor().unwrap();
        Ok(())
    }
    fn show_cursor(&mut self) -> std::io::Result<()> {
        self.0.borrow_mut().show_cursor().unwrap();
        Ok(())
    }
    fn get_cursor_position(&mut self) -> std::io::Result<Position> {
        Ok(self.0.borrow_mut().get_cursor_position().unwrap())
    }
    fn set_cursor_position<P: Into<Position>>(&mut self, p: P) -> std::io::Result<()> {
        self.0.borrow_mut().set_cursor_position(p).unwrap();
        Ok(())
    }
    fn clear(&mut self) -> std::io::Result<()> {
        self.0.borrow_mut().clear().unwrap();
        Ok(())
    }
    fn clear_region(&mut self, c: ClearType) -> std::io::Result<()> {
        self.0.borrow_mut().clear_region(c).unwrap();
        Ok(())
    }
    fn size(&self) -> std::io::Result<Size> {
        Ok(self.0.borrow().size().unwrap())
    }
    fn window_size(&mut self) -> std::io::Result<WindowSize> {
        Ok(self.0.borrow_mut().window_size().unwrap())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.0.borrow_mut().flush().unwrap();
        Ok(())
    }
}
impl Clock for Shared {
    fn now(&self) -> Instant {
        self.0.now.get()
    }
}
impl TerminalSize<SharedBackend> for Shared {
    fn size(&mut self, _: &mut Terminal<SharedBackend>) -> std::io::Result<(u16, u16)> {
        let (width, height) = self.0.size.get();
        let (frame_width, frame_height) = self.0.frame_size.take().unwrap_or((width, height));
        let mut backend = self.0.backend.borrow_mut();
        if backend.size().unwrap() != Size::new(frame_width, frame_height) {
            backend.resize(frame_width, frame_height);
        }
        Ok((width, height))
    }
    fn confirmation_size(
        &mut self,
        terminal: &mut Terminal<SharedBackend>,
    ) -> std::io::Result<(u16, u16)> {
        if self.0.confirmation_error.replace(false) {
            return Err(std::io::Error::other("size unavailable"));
        }
        self.size(terminal)
    }
}
impl ScreenBridge for Shared {
    fn activity(&self) -> crate::agy::Activity {
        crate::agy::Activity {
            running: self.0.running.get(),
            ..Default::default()
        }
    }
    fn screen(&self, _: Option<uuid::Uuid>) -> crate::agy::Screen {
        crate::agy::Screen {
            started: self.0.start,
            started_wall: SystemTime::now(),
            processes_in_use: 0,
            process_limit: 50,
            projects: vec![],
            tasks: self
                .0
                .running_ids
                .borrow()
                .iter()
                .map(|id| crate::agy::ScreenTask {
                    id: *id,
                    project: "/project".into(),
                    session_id: self.0.session_id.borrow().clone(),
                    title: self.0.title.borrow().clone(),
                    model: None,
                    status: "running".into(),
                    outcome_message: None,
                    started: self.0.start,
                    ended: None,
                    last_event: None,
                })
                .collect(),
            selected_events: None,
            pending_count: 1,
            pending_generation: self.0.generation.get(),
            pending: Some(crate::agy::PendingPermission {
                id: self.0.head.get(),
                details: self.0.details.borrow().clone(),
                workspace: "/project".into(),
                session_id: self.0.session_id.borrow().clone(),
                deadline: self.at(60_000),
            }),
        }
    }
    fn review(&self) -> bool {
        true
    }
    fn decide(&self, id: uuid::Uuid, allow: bool, generation: Option<u64>) -> bool {
        self.0.decisions.borrow_mut().push((id, allow, generation));
        true
    }
    fn cancel_task(&self, _: uuid::Uuid) -> crate::agy::CancelOutcome {
        crate::agy::CancelOutcome::NotFound
    }
}

enum Step {
    Capture,
    Key(KeyEvent),
    SavedCode { stale: bool },
    PartialCode,
    FinishCode,
    Mouse(crossterm::event::MouseEvent),
    Wrong,
    ResizeEvent,
    Size(u16, u16),
    FrameSize(u16, u16),
    Paste,
    Generation,
    Head(uuid::Uuid),
    ResizeOnEnter,
    ErrorOnEnter,
    ChangeRunningCtrl,
    StaleY,
    BufferedCtrlC,
    BufferedEscape,
    StaleEscape,
    Tick,
}
struct Source {
    state: Shared,
    steps: VecDeque<Step>,
    queued: VecDeque<(Event, Instant)>,
    ms: u64,
    resize_on_enter: bool,
    error_on_enter: bool,
}
impl Source {
    fn push_code(&mut self, stale: bool) {
        let code = self.state.0.captures.borrow().last().unwrap().0.clone();
        assert_eq!(code.len(), 4);
        let stamp = if stale {
            self.state.0.start - Duration::from_millis(1)
        } else {
            self.state.at(self.ms)
        };
        for ch in code.chars() {
            self.queued.push_back((key(KeyCode::Char(ch)), stamp));
        }
        self.queued.push_back((key(KeyCode::Enter), stamp));
    }
}
impl Events for Source {
    fn try_recv(&mut self) -> std::io::Result<Option<(Event, Instant)>> {
        if matches!(self.steps.front(), Some(Step::BufferedCtrlC)) {
            self.steps.pop_front();
            return Ok(Some((
                Event::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)),
                self.state.at(self.ms),
            )));
        }
        if matches!(
            self.steps.front(),
            Some(Step::BufferedEscape | Step::StaleEscape)
        ) {
            let stale = matches!(self.steps.pop_front(), Some(Step::StaleEscape));
            let stamp = if stale {
                self.state.0.start
            } else {
                self.state.at(self.ms)
            };
            return Ok(Some((key(KeyCode::Esc), stamp)));
        }
        Ok(None)
    }
    fn recv_timeout(&mut self, _: Duration) -> std::io::Result<Option<(Event, Instant)>> {
        self.ms += 10;
        self.state.0.now.set(self.state.at(self.ms));
        if let Some(event) = self.queued.pop_front() {
            if self.error_on_enter
                && matches!(event.0, Event::Key(key) if key.code == KeyCode::Enter)
            {
                self.state.0.confirmation_error.set(true);
            }
            if self.resize_on_enter
                && matches!(event.0, Event::Key(key) if key.code == KeyCode::Enter)
            {
                self.state.0.size.set((101, 30));
            }
            return Ok(Some(event));
        }
        let Some(step) = self.steps.pop_front() else {
            self.state.0.stop.store(true, Ordering::Release);
            return Ok(None);
        };
        let event = match step {
            Step::Capture => {
                self.state.capture();
                None
            }
            Step::Key(key) => Some(Event::Key(key)),
            Step::SavedCode { stale } => {
                self.push_code(stale);
                return Ok(self.queued.pop_front());
            }
            Step::PartialCode | Step::FinishCode => {
                let code = self.state.0.captures.borrow().first().unwrap().0.clone();
                let partial = matches!(step, Step::PartialCode);
                for ch in code
                    .chars()
                    .skip(if partial { 0 } else { 2 })
                    .take(if partial { 2 } else { 4 })
                {
                    self.queued
                        .push_back((key(KeyCode::Char(ch)), self.state.at(self.ms)));
                }
                if !partial {
                    self.queued
                        .push_back((key(KeyCode::Enter), self.state.at(self.ms)));
                }
                return Ok(self.queued.pop_front());
            }
            Step::Mouse(mouse) => Some(Event::Mouse(mouse)),
            Step::ErrorOnEnter => {
                self.error_on_enter = true;
                self.push_code(false);
                return Ok(self.queued.pop_front());
            }
            Step::ChangeRunningCtrl => {
                self.state
                    .0
                    .running_ids
                    .borrow_mut()
                    .push(uuid::Uuid::new_v4());
                Some(Event::Key(KeyEvent::new(
                    KeyCode::Char('c'),
                    KeyModifiers::CONTROL,
                )))
            }
            Step::ResizeOnEnter => {
                self.resize_on_enter = true;
                self.push_code(false);
                return Ok(self.queued.pop_front());
            }
            Step::StaleY => return Ok(Some((key(KeyCode::Char('y')), self.state.0.start))),
            Step::Wrong => Some(key(KeyCode::Enter)),
            Step::ResizeEvent => Some(Event::Resize(100, 30)),
            Step::Size(w, h) => {
                self.state.0.size.set((w, h));
                None
            }
            Step::FrameSize(w, h) => {
                self.state.0.frame_size.set(Some((w, h)));
                None
            }
            Step::Paste => Some(Event::Paste("text".into())),
            Step::Generation => {
                self.state
                    .0
                    .generation
                    .set(self.state.0.generation.get() + 1);
                None
            }
            Step::Head(id) => {
                self.state.0.head.set(id);
                self.state
                    .0
                    .generation
                    .set(self.state.0.generation.get() + 1);
                None
            }
            Step::Tick => None,
            Step::BufferedCtrlC => Some(Event::Key(KeyEvent::new(
                KeyCode::Char('c'),
                KeyModifiers::CONTROL,
            ))),
            Step::BufferedEscape | Step::StaleEscape => Some(key(KeyCode::Esc)),
        };
        Ok(event.map(|event| (event, self.state.at(self.ms))))
    }
}
fn key(code: KeyCode) -> Event {
    Event::Key(KeyEvent::new(code, KeyModifiers::NONE))
}
fn press(code: KeyCode) -> Step {
    Step::Key(KeyEvent::new(code, KeyModifiers::NONE))
}
fn run(state: &Shared, steps: Vec<Step>) -> Vec<(uuid::Uuid, bool, Option<u64>)> {
    let mut source = Source {
        state: state.clone(),
        steps: steps.into(),
        queued: VecDeque::new(),
        ms: 0,
        resize_on_enter: false,
        error_on_enter: false,
    };
    let mut terminal = Terminal::new(SharedBackend(state.0.backend.clone())).unwrap();
    run_loop(
        state,
        &state.0.stop,
        &mut terminal,
        &mut source,
        state,
        &mut state.clone(),
    )
    .unwrap();
    state.0.decisions.borrow().clone()
}

#[path = "agy_bridge_session_tests.rs"]
mod session_tests;

#[path = "agy_bridge_mouse_tests.rs"]
mod mouse_tests;

#[test]
fn shown_code_allows_once_and_stale_code_does_not() {
    let state = Shared::new();
    let id = state.0.head.get();
    assert_eq!(
        run(
            &state,
            vec![
                Step::Capture,
                Step::SavedCode { stale: false },
                press(KeyCode::Enter)
            ]
        ),
        vec![(id, true, Some(1))]
    );
    let state = Shared::new();
    assert!(run(&state, vec![Step::Capture, Step::SavedCode { stale: true }]).is_empty());
}
#[test]
fn wrong_code_changes_the_displayed_code() {
    let state = Shared::new();
    assert!(run(&state, vec![Step::Capture, Step::Wrong, Step::Capture]).is_empty());
    let captures = state.0.captures.borrow();
    assert_ne!(captures[0].0, captures[1].0);
    assert!(captures[1].1.is_empty());
}
#[test]
fn disruptions_replace_code_and_clear_input() {
    for change in [
        Step::ResizeEvent,
        Step::Size(101, 30),
        Step::FrameSize(101, 30),
        Step::Paste,
        Step::Generation,
    ] {
        let state = Shared::new();
        assert!(
            run(
                &state,
                vec![
                    Step::Capture,
                    press(KeyCode::Char('A')),
                    Step::Capture,
                    change,
                    Step::Capture
                ]
            )
            .is_empty()
        );
        let captures = state.0.captures.borrow();
        assert_eq!(captures[1].1, "A");
        assert_ne!(captures[0].0, captures[2].0);
        assert!(captures[2].1.is_empty());
    }
}
#[test]
fn frame_that_cannot_fit_the_request_discards_the_code_and_input() {
    let state = Shared::new();
    *state.0.details.borrow_mut() = "x".repeat(500);
    assert!(
        run(
            &state,
            vec![
                Step::Capture,
                press(KeyCode::Char('A')),
                Step::Size(60, 16),
                Step::Capture,
                Step::Size(100, 30),
                Step::Capture
            ]
        )
        .is_empty()
    );
    let captures = state.0.captures.borrow();
    assert!(captures[1].0.is_empty());
    assert_ne!(captures[0].0, captures[2].0);
    assert!(captures[2].1.is_empty());
}
#[test]
fn escape_rejects_visible_request_and_stale_escape_is_ignored() {
    let state = Shared::new();
    let first = state.0.head.get();
    assert_eq!(
        run(&state, vec![Step::BufferedEscape]),
        vec![(first, false, None)]
    );
    let state = Shared::new();
    let next = uuid::Uuid::new_v4();
    assert!(
        run(
            &state,
            vec![Step::Head(next), Step::StaleEscape, Step::Tick]
        )
        .is_empty()
    );
    let state = Shared::new();
    let id = state.0.head.get();
    assert_eq!(
        run(&state, vec![press(KeyCode::Esc)]),
        vec![(id, false, None)]
    );
}
#[test]
fn repeated_single_key_never_allows() {
    let state = Shared::new();
    let repeat =
        KeyEvent::new_with_kind(KeyCode::Char('A'), KeyModifiers::NONE, KeyEventKind::Repeat);
    assert!(run(&state, (0..20).map(|_| Step::Key(repeat)).collect()).is_empty());
    let state = Shared::new();
    let repeat_enter =
        KeyEvent::new_with_kind(KeyCode::Enter, KeyModifiers::NONE, KeyEventKind::Repeat);
    assert!(run(&state, (0..20).map(|_| Step::Key(repeat_enter)).collect()).is_empty());
}
#[test]
fn backspace_edits_the_input() {
    let state = Shared::new();
    assert!(
        run(
            &state,
            vec![
                press(KeyCode::Char('a')),
                press(KeyCode::Char('c')),
                press(KeyCode::Backspace),
                Step::Capture
            ]
        )
        .is_empty()
    );
    assert_eq!(state.0.captures.borrow()[0].1, "A");
}
#[test]
fn ctrl_c_clears_input_and_shows_stop_prompt() {
    let state = Shared::new();
    state.0.running.set(1);
    assert!(
        run(
            &state,
            vec![
                press(KeyCode::Char('a')),
                Step::Capture,
                Step::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)),
                Step::Capture
            ]
        )
        .is_empty()
    );
    let captures = state.0.captures.borrow();
    assert_eq!(captures[0].1, "A");
    assert!(captures[1].1.is_empty());
    assert!(captures[1].2);
}

#[test]
fn tiny_screen_does_not_accept_invisible_quit_confirmation() {
    let state = Shared::new();
    state.0.running.set(1);
    let ctrl_c = Step::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL));
    assert!(
        run(
            &state,
            vec![
                Step::Size(8, 10),
                ctrl_c,
                press(KeyCode::Char('y')),
                Step::Capture
            ]
        )
        .is_empty()
    );
    assert_eq!(state.0.captures.borrow().len(), 1);
}

#[test]
fn ctrl_c_in_drain_displays_prompt_before_confirmation() {
    let state = Shared::new();
    state.0.running.set(1);
    assert!(
        run(
            &state,
            vec![
                Step::BufferedCtrlC,
                Step::Capture,
                press(KeyCode::Char('y')),
                Step::Capture
            ]
        )
        .is_empty()
    );
    let captures = state.0.captures.borrow();
    assert_eq!(captures.len(), 1);
    assert!(captures[0].2);
}

#[test]
fn ctrl_c_on_tiny_screen_can_stop_after_visible_confirmation() {
    let state = Shared::new();
    state.0.running.set(1);
    run(
        &state,
        vec![
            Step::Size(10, 10),
            Step::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)),
            Step::Capture,
            Step::StaleY,
            Step::Capture,
            press(KeyCode::Char('y')),
            Step::Capture,
        ],
    );
    let captures = state.0.captures.borrow();
    assert_eq!(captures.len(), 2);
    assert!(captures[0].2 && captures[1].2);
}

#[test]
fn resize_before_enter_rejects_code_without_resize_event() {
    let state = Shared::new();
    assert!(
        run(
            &state,
            vec![Step::Capture, Step::ResizeOnEnter, Step::Capture]
        )
        .is_empty()
    );
    let captures = state.0.captures.borrow();
    assert_ne!(captures[0].0, captures[1].0);
    assert!(captures[1].1.is_empty());
}

#[test]
fn failed_terminal_size_read_cancels_approval() {
    let state = Shared::new();
    assert!(
        run(
            &state,
            vec![Step::Capture, Step::ErrorOnEnter, Step::Capture]
        )
        .is_empty()
    );
    let captures = state.0.captures.borrow();
    assert_ne!(captures[0].0, captures[1].0);
    assert!(captures[1].1.is_empty());
}

#[test]
fn tiny_ctrl_c_reconfirms_when_running_tasks_change() {
    let state = Shared::new();
    state.0.running.set(1);
    state.0.running_ids.borrow_mut().push(uuid::Uuid::new_v4());
    let ctrl = || Step::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL));
    run(
        &state,
        vec![
            Step::Size(8, 10),
            ctrl(),
            Step::Capture,
            Step::ChangeRunningCtrl,
            Step::Capture,
            ctrl(),
            Step::Capture,
        ],
    );
    assert_eq!(state.0.captures.borrow().len(), 2);
}

#[test]
fn second_ctrl_c_confirms_when_prompt_cannot_fit() {
    let state = Shared::new();
    state.0.running.set(1);
    let ctrl = || Step::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL));
    run(
        &state,
        vec![
            Step::Size(8, 10),
            ctrl(),
            Step::Capture,
            ctrl(),
            Step::Capture,
        ],
    );
    assert_eq!(state.0.captures.borrow().len(), 1);
}
