use super::*;
use crate::agy::{PendingPermission, ScreenEvent, ScreenEvents, ScreenProject, ScreenTask};
use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
use std::collections::HashMap;

pub(super) struct RigState {
    pub(super) start: Instant,
    pub(super) now: Cell<Instant>,
    pub(super) review: Cell<bool>,
    pub(super) size: Cell<(u16, u16)>,
    pub(super) size_error: Cell<bool>,
    pub(super) projects: RefCell<Vec<ScreenProject>>,
    pub(super) tasks: RefCell<Vec<ScreenTask>>,
    pub(super) events: RefCell<HashMap<uuid::Uuid, Vec<ScreenEvent>>>,
    pub(super) pending: RefCell<Option<PendingPermission>>,
    pub(super) generation: Cell<u64>,
    pub(super) decisions: RefCell<Vec<(uuid::Uuid, bool, Option<u64>)>>,
    pub(super) cancelled: RefCell<Vec<uuid::Uuid>>,
    pub(super) stop: AtomicBool,
    pub(super) backend: Rc<RefCell<TestBackend>>,
    pub(super) draws: Cell<usize>,
    pub(super) screen_calls: Cell<usize>,
    pub(super) activity_calls: Cell<usize>,
    pub(super) frames: RefCell<Vec<Vec<String>>>,
    pub(super) output: RefCell<Vec<u8>>,
    pub(super) entered: AtomicBool,
    pub(super) pending_at_screen: Cell<Option<usize>>,
    pub(super) leave_at_screen: Cell<Option<usize>>,
    pub(super) generation_at_screen: Cell<Option<usize>>,
    pub(super) fail_copy: Cell<bool>,
    pub(super) copy_writes: Cell<usize>,
    pub(super) clears: Cell<usize>,
    pub(super) processes_in_use: Cell<usize>,
    pub(super) time_offset: Cell<Duration>,
    pub(super) usage_bridge: RefCell<Option<crate::agy::Bridge>>,
}

#[derive(Clone)]
pub(super) struct Rig(pub(super) Rc<RigState>);

impl Rig {
    pub(super) fn new(width: u16, height: u16) -> Self {
        let start = Instant::now();
        Self(Rc::new(RigState {
            start,
            now: Cell::new(start),
            review: Cell::new(true),
            size: Cell::new((width, height)),
            size_error: Cell::new(false),
            projects: RefCell::new(Vec::new()),
            tasks: RefCell::new(Vec::new()),
            events: RefCell::new(HashMap::new()),
            pending: RefCell::new(None),
            generation: Cell::new(0),
            decisions: RefCell::new(Vec::new()),
            cancelled: RefCell::new(Vec::new()),
            stop: AtomicBool::new(false),
            backend: Rc::new(RefCell::new(TestBackend::new(width, height))),
            draws: Cell::new(0),
            screen_calls: Cell::new(0),
            activity_calls: Cell::new(0),
            frames: RefCell::new(Vec::new()),
            output: RefCell::new(Vec::new()),
            entered: AtomicBool::new(true),
            pending_at_screen: Cell::new(None),
            leave_at_screen: Cell::new(None),
            generation_at_screen: Cell::new(None),
            fail_copy: Cell::new(false),
            copy_writes: Cell::new(0),
            clears: Cell::new(0),
            processes_in_use: Cell::new(0),
            time_offset: Cell::new(Duration::ZERO),
            usage_bridge: RefCell::new(None),
        }))
    }

    pub(super) fn rows(&self) -> Vec<String> {
        let backend = self.0.backend.borrow();
        let buffer = backend.buffer();
        (0..buffer.area.height)
            .map(|y| {
                (0..buffer.area.width)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect()
            })
            .collect()
    }

    pub(super) fn find(&self, needle: &str) -> (u16, u16) {
        let rows = self.rows();
        for (y, row) in rows.iter().enumerate() {
            if let Some(byte) = row.find(needle) {
                let x = cells::display_width(&row[..byte]) as u16;
                return (x, y as u16);
            }
        }
        panic!("could not find {needle:?} in:\n{}", rows.join("\n"));
    }

    pub(super) fn find_row(&self, needle: &str) -> u16 {
        self.find(needle).1
    }

    pub(super) fn text(&self) -> String {
        self.rows().join("\n")
    }

    pub(super) fn add_project(&self, path: &str, running: usize, done: usize) {
        self.0.projects.borrow_mut().push(ScreenProject {
            path: path.into(),
            running,
            done,
            failed: 0,
            cancelled: 0,
            last_activity: Some(self.0.start),
        });
    }

    pub(super) fn add_task(
        &self,
        project: &str,
        title: &str,
        status: &str,
        offset_secs: u64,
    ) -> uuid::Uuid {
        let id = uuid::Uuid::new_v4();
        let started = self.0.start + Duration::from_secs(offset_secs);
        self.0.tasks.borrow_mut().push(ScreenTask {
            id,
            project: project.into(),
            session_id: format!("sess-{title}"),
            title: Some(title.into()),
            model: Some("model".into()),
            status: status.into(),
            outcome_message: None,
            started,
            ended: (status != "running").then_some(started),
            last_event: None,
        });
        id
    }

    pub(super) fn set_pending(&self) -> uuid::Uuid {
        let id = uuid::Uuid::new_v4();
        self.0.generation.set(self.0.generation.get() + 1);
        *self.0.pending.borrow_mut() = Some(PendingPermission {
            id,
            details: "run tool".into(),
            workspace: "/proj-a".into(),
            session_id: "sess".into(),
            deadline: self.0.now.get() + Duration::from_secs(60),
        });
        id
    }

    pub(super) fn drawer_height(&self) -> Option<u16> {
        let rows = self.rows();
        let live_y = rows.iter().position(|r| r.contains(" Live "))? as u16;
        let footer_y = rows.len() as u16 - 1;
        Some(footer_y - live_y)
    }

    pub(super) fn run(&self, ops: Vec<Op>) {
        let mut source = RigSource {
            rig: self.clone(),
            ops: ops.into(),
            ms: 0,
        };
        let mut terminal = Terminal::new(RigBackend(self.clone())).unwrap();
        run_loop_output(
            self,
            &self.0.stop,
            &mut terminal,
            &mut source,
            self,
            &mut self.clone(),
            &mut mouse::MouseState::default(),
            Some((&self.0.entered, &mut |_, text| {
                crate::tui::clipboard::send(&mut RigWriter(self), text)
            })),
        )
        .unwrap();
    }

    pub(super) fn run_with_state(&self, ops: Vec<Op>) -> mouse::MouseState {
        let mut source = RigSource {
            rig: self.clone(),
            ops: ops.into(),
            ms: 0,
        };
        let mut terminal = Terminal::new(RigBackend(self.clone())).unwrap();
        let mut state = mouse::MouseState::default();
        run_loop_with_state(
            self,
            &self.0.stop,
            &mut terminal,
            &mut source,
            self,
            &mut self.clone(),
            &mut state,
        )
        .unwrap();
        state
    }
}

struct RigBackend(Rig);
struct RigWriter<'a>(&'a Rig);
impl std::io::Write for RigWriter<'_> {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        let calls = self.0.0.copy_writes.get();
        self.0.0.copy_writes.set(calls + 1);
        if self.0.0.fail_copy.get() && calls == 1 {
            return Err(std::io::Error::other("synthetic failure"));
        }
        let count = if self.0.0.fail_copy.get() && calls == 0 {
            data.len().min(5)
        } else {
            data.len()
        };
        self.0
            .0
            .output
            .borrow_mut()
            .extend_from_slice(&data[..count]);
        Ok(count)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
impl Backend for RigBackend {
    type Error = std::io::Error;
    fn draw<'a, I: Iterator<Item = (u16, u16, &'a BufferCell)>>(
        &mut self,
        content: I,
    ) -> std::io::Result<()> {
        self.0.0.draws.set(self.0.0.draws.get() + 1);
        self.0.0.backend.borrow_mut().draw(content).unwrap();
        Ok(())
    }
    fn hide_cursor(&mut self) -> std::io::Result<()> {
        self.0.0.backend.borrow_mut().hide_cursor().unwrap();
        Ok(())
    }
    fn show_cursor(&mut self) -> std::io::Result<()> {
        self.0.0.backend.borrow_mut().show_cursor().unwrap();
        Ok(())
    }
    fn get_cursor_position(&mut self) -> std::io::Result<Position> {
        Ok(self.0.0.backend.borrow_mut().get_cursor_position().unwrap())
    }
    fn set_cursor_position<P: Into<Position>>(&mut self, p: P) -> std::io::Result<()> {
        self.0
            .0
            .backend
            .borrow_mut()
            .set_cursor_position(p)
            .unwrap();
        Ok(())
    }
    fn clear(&mut self) -> std::io::Result<()> {
        self.0.0.clears.set(self.0.0.clears.get() + 1);
        self.0.0.backend.borrow_mut().clear().unwrap();
        Ok(())
    }
    fn clear_region(&mut self, c: ClearType) -> std::io::Result<()> {
        self.0.0.clears.set(self.0.0.clears.get() + 1);
        self.0.0.backend.borrow_mut().clear_region(c).unwrap();
        Ok(())
    }
    fn size(&self) -> std::io::Result<Size> {
        Ok(self.0.0.backend.borrow().size().unwrap())
    }
    fn window_size(&mut self) -> std::io::Result<WindowSize> {
        Ok(self.0.0.backend.borrow_mut().window_size().unwrap())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.0.0.backend.borrow_mut().flush().unwrap();
        Ok(())
    }
}

impl Clock for Rig {
    fn now(&self) -> Instant {
        self.0.now.get()
    }
}

impl TerminalSize<RigBackend> for Rig {
    fn size(&mut self, _: &mut Terminal<RigBackend>) -> std::io::Result<(u16, u16)> {
        if self.0.size_error.replace(false) {
            return Err(std::io::Error::other("size unavailable"));
        }
        let (width, height) = self.0.size.get();
        let mut backend = self.0.backend.borrow_mut();
        if backend.size().unwrap() != Size::new(width, height) {
            backend.resize(width, height);
        }
        Ok((width, height))
    }
}

impl ScreenBridge for Rig {
    fn activity(&self) -> crate::agy::Activity {
        self.0.activity_calls.set(self.0.activity_calls.get() + 1);
        let running = self
            .0
            .tasks
            .borrow()
            .iter()
            .filter(|t| t.status == "running")
            .count() as u64;
        crate::agy::Activity {
            running,
            ..Default::default()
        }
    }

    fn usage_bridge(&self) -> Option<crate::agy::Bridge> {
        self.0.usage_bridge.borrow().clone()
    }

    fn screen(&self, selected: Option<uuid::Uuid>) -> crate::agy::Screen {
        self.0.screen_calls.set(self.0.screen_calls.get() + 1);
        if self.0.generation_at_screen.get() == Some(self.0.screen_calls.get()) {
            self.0.generation.set(self.0.generation.get() + 2);
        }
        if self.0.pending_at_screen.get() == Some(self.0.screen_calls.get()) {
            self.set_pending();
        }
        if self.0.leave_at_screen.get() == Some(self.0.screen_calls.get()) {
            self.0.entered.store(false, Ordering::Release);
        }
        let pending = self.0.pending.borrow().clone();
        let selected_events = selected.and_then(|task_id| {
            self.0
                .events
                .borrow()
                .get(&task_id)
                .map(|events| ScreenEvents {
                    task_id,
                    events: events.clone(),
                    dropped_older: false,
                })
        });
        crate::agy::Screen {
            started: self.0.start,
            started_wall: SystemTime::UNIX_EPOCH,
            processes_in_use: self.0.processes_in_use.get(),
            process_limit: 50,
            projects: self.0.projects.borrow().clone(),
            tasks: self.0.tasks.borrow().clone(),
            selected_events,
            pending_count: usize::from(pending.is_some()),
            pending_generation: self.0.generation.get(),
            pending,
        }
    }

    fn review(&self) -> bool {
        self.0.review.get()
    }

    fn decide(&self, id: uuid::Uuid, allow: bool, generation: Option<u64>) -> bool {
        self.0.decisions.borrow_mut().push((id, allow, generation));
        true
    }

    fn cancel_task(&self, id: uuid::Uuid) -> crate::agy::CancelOutcome {
        self.0.cancelled.borrow_mut().push(id);
        crate::agy::CancelOutcome::Requested
    }
}

pub(super) type Op = Box<dyn FnOnce(&Rig, Instant) -> Option<(Event, Instant)>>;

struct RigSource {
    rig: Rig,
    ops: VecDeque<Op>,
    ms: u64,
}

impl Events for RigSource {
    fn try_recv(&mut self) -> std::io::Result<Option<(Event, Instant)>> {
        Ok(None)
    }
    fn recv_timeout(&mut self, _: Duration) -> std::io::Result<Option<(Event, Instant)>> {
        self.ms += 10;
        let now = self.rig.0.start + self.rig.0.time_offset.get() + Duration::from_millis(self.ms);
        self.rig.0.now.set(now);
        let Some(op) = self.ops.pop_front() else {
            self.rig.0.stop.store(true, Ordering::Release);
            return Ok(None);
        };
        Ok(op(&self.rig, now))
    }
}

pub(super) fn mouse_event(kind: MouseEventKind, column: u16, row: u16) -> Event {
    Event::Mouse(MouseEvent {
        kind,
        column,
        row,
        modifiers: KeyModifiers::NONE,
    })
}

pub(super) fn mouse_op(kind: MouseEventKind, column: u16, row: u16) -> Op {
    Box::new(move |_, now| Some((mouse_event(kind, column, row), now)))
}

pub(super) fn click_at(column: u16, row: u16) -> Op {
    mouse_op(MouseEventKind::Down(MouseButton::Left), column, row)
}

pub(super) fn drag_to(column: u16, row: u16) -> Op {
    mouse_op(MouseEventKind::Drag(MouseButton::Left), column, row)
}

pub(super) fn release_at(column: u16, row: u16) -> Op {
    mouse_op(MouseEventKind::Up(MouseButton::Left), column, row)
}

pub(super) fn click_text(needle: &'static str) -> Op {
    Box::new(move |rig, now| {
        let (x, y) = rig.find(needle);
        Some((
            mouse_event(MouseEventKind::Down(MouseButton::Left), x, y),
            now,
        ))
    })
}

pub(super) fn grab_live_border() -> Op {
    Box::new(|rig, now| {
        let y = rig.find_row(" Live ");
        Some((
            mouse_event(MouseEventKind::Down(MouseButton::Left), 10, y),
            now,
        ))
    })
}

pub(super) fn resize_to(width: u16, height: u16) -> Op {
    Box::new(move |rig, _| {
        rig.0.size.set((width, height));
        None
    })
}

pub(super) fn send_key(code: KeyCode) -> Op {
    Box::new(move |_, now| Some((key(code), now)))
}

pub(super) fn snap() -> Op {
    Box::new(|rig, _| {
        rig.0.frames.borrow_mut().push(rig.rows());
        None
    })
}
