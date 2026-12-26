use super::test_support::*;
use super::usage_mock::*;
use crate::tui::MonitorApp;
use crate::tui::actions::Finished;
use crate::tui::input::script::Script;
use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use ratatui::buffer::Buffer;
use std::path::PathBuf;
use std::time::{Duration, SystemTime};

const ROWS: [&str; 6] = ["", "", "default", "backup", "team", "work"];

pub(super) struct Rig {
    pub(super) app: MonitorApp,
    pub(super) mock: Mock,
    pub(super) fixture: Fixture,
}

impl Rig {
    fn read_unread_details(&mut self) {
        let accounts = &mut self.app.accounts;
        let read = accounts.names.iter().any(|name| {
            let identity = accounts.identities.get(name);
            accounts.details.recorded_login(name, identity).is_some()
        });
        if !read {
            accounts.read_details();
        }
    }

    pub(super) fn step(&mut self, input: &mut Script) -> bool {
        let state = crate::monitor::mock_state().into();
        self.screen(80);
        self.read_unread_details();
        let event = self
            .app
            .next_input(input, Duration::from_millis(250))
            .unwrap();
        match event {
            Some(Event::Key(key)) => assert!(self.app.handle_key(key, &state).is_none()),
            Some(Event::Paste(text)) => self.app.paste(&text),
            _ => return input.left() > 0,
        }
        true
    }

    pub(super) fn play(&mut self, events: &[(u64, Event)]) {
        let mut input = Script::new(events.iter().cloned());
        while self.step(&mut input) {}
    }

    pub(super) fn burst(&mut self, keys: &[Event]) {
        let events: Vec<_> = keys.iter().map(|key| (0, key.clone())).collect();
        self.play(&events);
    }

    pub(super) fn new(fixture: Fixture) -> Self {
        let mock = Mock::serve();
        let mut accounts = mock.production(&fixture);
        accounts.open_live();
        quiet(&mut accounts);
        let mut app = crate::tui::mouse_tests::app_for_accounts_test(accounts);
        app.shutdown = Some(tokio::sync::oneshot::channel().0);
        Self { app, mock, fixture }
    }

    pub(super) fn standard() -> Self {
        let fixture = Fixture::new();
        fixture.standard();
        Self::new(fixture)
    }

    pub(super) fn press(&mut self, code: KeyCode) {
        self.read_unread_details();
        let state = crate::monitor::mock_state().into();
        let exit = self
            .app
            .handle_key(KeyEvent::new(code, KeyModifiers::NONE), &state);
        assert!(exit.is_none());
    }

    pub(super) fn key(&mut self, key: char) {
        self.press(KeyCode::Char(key));
    }

    pub(super) fn write(&mut self, text: &str) {
        for key in text.chars() {
            self.key(key);
        }
    }

    pub(super) fn screen(&mut self, width: u16) -> Buffer {
        self.sized_screen(width, 44)
    }

    pub(super) fn sized_screen(&mut self, width: u16, height: u16) -> Buffer {
        let state = crate::monitor::mock_state().into();
        crate::tui::tests::draw(width, height, |frame| {
            crate::tui::render_at(
                frame,
                &mut self.app,
                &state,
                SystemTime::now(),
                jiff::tz::TimeZone::UTC,
            );
        })
    }

    pub(super) fn confirm(&mut self) {
        self.screen(80);
        self.press(KeyCode::Enter);
    }

    pub(super) fn focus(&mut self, name: &str) {
        for _ in 0..12 {
            self.press(KeyCode::Up);
        }
        let shift = usize::from(std::env::var_os("CODEX_HOME").is_some());
        let row = match name {
            "(override)" => 2,
            _ => ROWS.iter().position(|row| *row == name).unwrap() + shift,
        };
        for _ in 0..row {
            self.press(KeyCode::Down);
        }
    }

    pub(super) fn poll(&mut self) {
        poll(&mut self.app.accounts);
    }

    pub(super) fn open(&self) -> bool {
        self.app.accounts.confirming()
    }

    pub(super) fn message(&mut self) -> String {
        let pane = chat(&self.screen(120));
        pane.iter()
            .nth_back(1)
            .map(|line| line.trim_matches(['│', ' ']).to_owned())
            .unwrap_or_default()
    }

    pub(super) fn popup(&mut self, width: u16, title: &str) -> Vec<String> {
        let buffer = self.screen(width);
        popup(&buffer, title)
    }

    pub(super) fn selected(&self) -> Vec<u8> {
        std::fs::read(self.home_path(".selected")).unwrap_or_default()
    }

    pub(super) fn home_path(&self, name: &str) -> PathBuf {
        self.fixture.root.join("config/codex-accounts").join(name)
    }

    pub(super) fn replace_home(&self, name: &str) {
        let home = self.home_path(name);
        let kept = std::fs::read(home.join("auth.json")).unwrap();
        std::fs::rename(&home, self.fixture.root.join(format!("old-{name}"))).unwrap();
        self.fixture
            .home(name, &serde_json::from_slice(&kept).unwrap());
    }

    pub(super) fn identity(&self, name: &str) -> String {
        let home = std::fs::File::open(self.home_path(name)).unwrap();
        crate::account_store::identity::identity(&home)
            .unwrap()
            .unwrap()
    }

    pub(super) fn handoff(&mut self, ok: bool) -> Option<(String, Vec<String>)> {
        let mut ran = None;
        self.app
            .accounts
            .run_handoff_with(|label, args| {
                ran = Some((label.to_owned(), args.to_vec()));
                Ok(Finished {
                    ok,
                    warned: false,
                    summary: "toy result".into(),
                })
            })
            .unwrap();
        ran
    }
}

pub(super) fn popup(buffer: &Buffer, title: &str) -> Vec<String> {
    let Some((x, y)) = crate::tui::tests::placeholder_position(buffer, title) else {
        return Vec::new();
    };
    let at = |x: u16, y: u16| buffer[(x, y)].symbol();
    let left = (0..x).rev().find(|&x| at(x, y) == "│").unwrap();
    let right = (x..buffer.area.width).find(|&x| at(x, y) == "│").unwrap();
    let top = (0..y).rev().find(|&y| at(left, y) == "╭").unwrap();
    let bottom = (y..buffer.area.height)
        .find(|&y| at(left, y) == "╰")
        .unwrap();
    (top..=bottom)
        .map(|y| (left..=right).map(|x| at(x, y)).collect())
        .collect()
}
