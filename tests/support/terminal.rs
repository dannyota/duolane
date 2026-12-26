#![allow(dead_code)]

use super::watchdog::TEST_WATCHDOG;
use duolane::monitor::{MonitorHandle, snapshot::MonitorResponse};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use std::fs::File;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::fd::FromRawFd;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

pub const SCREEN_ON: &[u8] = b"\x1b[?2004h";
pub const SCREEN_ENTERED: &[u8] = b"\x1b[?1049h";
pub const SCREEN_OFF: &[u8] = b"\x1b[?1049l";
const CURSOR_QUERY: &[u8] = b"\x1b[6n";
pub const CURSOR_OFF: &[u8] = b"\x1b[?25l";

pub fn pty() -> (File, File) {
    let (mut master, mut slave) = (-1, -1);
    let (master, slave) = unsafe {
        let null = std::ptr::null_mut();
        assert!(
            libc::openpty(
                &mut master,
                &mut slave,
                null,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            ) == 0
        );
        (File::from_raw_fd(master), File::from_raw_fd(slave))
    };
    for end in [&master, &slave] {
        rustix::io::fcntl_setfd(end, rustix::io::FdFlags::CLOEXEC).unwrap();
    }
    let size = rustix::termios::Winsize {
        ws_row: 40,
        ws_col: 120,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    rustix::termios::tcsetwinsize(&slave, size).unwrap();
    (master, slave)
}

pub struct Running(pub Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Running {
    pub fn exited(&mut self) -> Option<ExitStatus> {
        let started = Instant::now();
        while started.elapsed() < TEST_WATCHDOG {
            if let Some(status) = self.0.try_wait().unwrap() {
                return Some(status);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        None
    }
}

pub fn command(root: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_duolane"));
    command
        .args(args)
        .current_dir(root)
        .env_clear()
        .env("HOME", root)
        .env("PATH", root.join("bin"))
        .env("DUOLANE_CONFIG_DIR", root.join("config"))
        .env("DUOLANE_STATE_DIR", root.join("s"))
        .env("TERM", "xterm-256color");
    command
}

pub fn leads_a_session(command: &mut Command, controlling: bool) {
    unsafe {
        command.pre_exec(move || {
            if libc::setsid() < 0 || controlling && libc::ioctl(0, libc::TIOCSCTTY as _, 0) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
}

pub fn in_terminal(mut command: Command, controlling: bool) -> (Running, File, File) {
    let (master, slave) = pty();
    let end = || Stdio::from(slave.try_clone().unwrap());
    command.stdin(end()).stdout(end()).stderr(end());
    leads_a_session(&mut command, controlling);
    (Running(command.spawn().unwrap()), master, slave)
}

pub fn close_terminal_of(
    root: &Path,
    args: &[&str],
    controlling: bool,
    typed: &[u8],
) -> Option<ExitStatus> {
    let (mut running, master, slave) = in_terminal(command(root, args), controlling);
    close_when_shown(master, slave, args[0] == "accounts", typed);
    running.exited()
}

pub struct Screen {
    keyboard: File,
    stop: Sender<()>,
    reader: JoinHandle<()>,
    chunks: Receiver<Vec<u8>>,
    seen: Vec<u8>,
}

impl Screen {
    pub fn of(master: File) -> Self {
        let mut output = master.try_clone().unwrap();
        let (stop, stopped) = channel::<()>();
        let (send, chunks) = channel();
        let reader = std::thread::spawn(move || {
            let mut buffer = [0; 8192];
            let mut tail = Vec::new();
            while stopped.try_recv().is_err() {
                let mut ready = [PollFd::new(&output, PollFlags::IN)];
                let wait = Timespec::try_from(Duration::from_millis(20)).unwrap();
                if poll(&mut ready, Some(&wait)) == Ok(1) {
                    let Ok(count @ 1..) = output.read(&mut buffer) else {
                        break;
                    };
                    tail.extend_from_slice(&buffer[..count]);
                    let query = CURSOR_QUERY.len();
                    for _ in tail.windows(query).filter(|bytes| *bytes == CURSOR_QUERY) {
                        output.write_all(b"\x1b[1;1R").unwrap();
                    }
                    tail.drain(..tail.len().saturating_sub(query - 1));
                    let _ = send.send(buffer[..count].to_vec());
                }
            }
        });
        Self {
            keyboard: master,
            stop,
            reader,
            chunks,
            seen: Vec::new(),
        }
    }

    pub fn shows(&mut self, text: &[u8]) {
        while !self.seen.windows(text.len()).any(|bytes| bytes == text) {
            self.next_chunk();
        }
    }

    pub fn next_chunk(&mut self) {
        self.seen
            .extend(self.chunks.recv_timeout(TEST_WATCHDOG).unwrap());
    }

    pub fn rest(mut self) -> Vec<u8> {
        let _ = self.stop.send(());
        self.reader.join().unwrap();
        self.seen.extend(self.chunks.iter().flatten());
        self.seen
    }

    pub fn types(&mut self, keys: &[u8]) {
        self.keyboard.write_all(keys).unwrap();
    }

    pub fn close(self) {
        let _ = self.stop.send(());
        self.reader.join().unwrap();
    }
}

pub fn count(shown: &[u8], text: &[u8]) -> usize {
    shown
        .windows(text.len())
        .filter(|bytes| *bytes == text)
        .count()
}

pub fn close_when_shown(master: File, slave: File, menu: bool, typed: &[u8]) {
    let mut screen = Screen::of(master);
    screen.shows(if menu { CURSOR_OFF } else { SCREEN_ON });
    if !menu {
        screen.next_chunk();
    }
    screen.types(typed);
    let written = Instant::now();
    while !typed.is_empty() && rustix::io::ioctl_fionread(&slave).unwrap() > 0 {
        assert!(written.elapsed() < TEST_WATCHDOG);
        std::thread::yield_now();
    }
    screen.close();
}

pub fn under_a_shell(plain: &Command, status: &Path) -> Command {
    let script = format!(
        "exec 3<&0; (trap '' HUP; \"$@\" <&3; echo $? > '{0}.tmp'; /bin/mv '{0}.tmp' '{0}') & wait",
        status.display()
    );
    let mut shell = Command::new("/bin/sh");
    shell.args(["-c", &script, "sh"]).arg(plain.get_program());
    shell.args(plain.get_args()).env_clear();
    shell.current_dir(plain.get_current_dir().unwrap());
    for (name, value) in plain.get_envs() {
        shell.env(name, value.unwrap());
    }
    shell
}

pub fn program(root: &Path, name: &str, script: &str) {
    let path = root.join("bin").join(name);
    std::fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
}

pub fn root() -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(root.path().join(".gemini/antigravity-cli")).unwrap();
    std::fs::create_dir(root.path().join("bin")).unwrap();
    root
}

pub fn free_port() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.local_addr().unwrap().port().to_string()
}

pub fn snapshots() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let response = MonitorResponse::from(MonitorHandle::default().snapshot());
    let body = serde_json::to_string(&response).unwrap();
    std::thread::spawn(move || {
        for mut socket in listener.incoming().map_while(Result::ok) {
            let _ = socket.read(&mut [0; 4096]);
            let head = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close";
            let _ = write!(
                socket,
                "{head}\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            );
        }
    });
    url
}

pub fn until<T>(mut check: impl FnMut() -> Option<T>) -> T {
    let started = Instant::now();
    loop {
        if let Some(found) = check() {
            return found;
        }
        assert!(started.elapsed() < TEST_WATCHDOG);
        std::thread::sleep(Duration::from_millis(5));
    }
}

pub struct Held {
    pub running: Running,
    pub terminal: File,
    pub screen: Option<Screen>,
    pub client: TcpStream,
    pub upstream: TcpStream,
    pub address: String,
}

impl Held {
    pub fn serve(root: &Path, dashboard: bool) -> Self {
        let upstream = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", upstream.local_addr().unwrap());
        let port = free_port();
        let address = format!("127.0.0.1:{port}");
        let mut args = vec!["serve", "--port", &port];
        if !dashboard {
            args.push("--no-monitor");
        }
        let mut command = command(root, &args);
        command.env("DUOLANE_ANTHROPIC_BASE_URL", base);
        let (running, master, terminal) = in_terminal(command, false);
        let screen = Screen::of(master);
        let mut client = until(|| TcpStream::connect(&address).ok());
        let body = r#"{"model":"claude-sonnet-5-6","max_tokens":1,"messages":[]}"#;
        write!(
            client,
            "POST /v1/messages HTTP/1.1\r\nHost: {address}\r\nContent-Type: application/json\r\nx-api-key: toy\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        upstream.set_nonblocking(true).unwrap();
        let (upstream, _) = until(|| upstream.accept().ok());
        if dashboard {
            until(|| (!canonical(&terminal)).then_some(()));
        }
        Self {
            running,
            terminal,
            screen: Some(screen),
            client,
            upstream,
            address,
        }
    }

    pub fn signal(&mut self, signal: i32) {
        assert!(self.running.0.try_wait().unwrap().is_none());
        assert!(unsafe { libc::kill(self.running.0.id() as i32, signal) } == 0);
    }

    pub fn close(&mut self) {
        self.screen.take().unwrap().close();
    }

    pub fn answer(&mut self) {
        self.upstream.set_nonblocking(false).unwrap();
        self.upstream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}")
            .unwrap();
        let mut answer = String::new();
        self.client.read_to_string(&mut answer).unwrap();
        assert!(answer.starts_with("HTTP/1.1 200"));
    }

    pub fn stops_accepting(&self) {
        until(|| TcpStream::connect(&self.address).err());
    }

    pub fn code(&mut self) -> Option<i32> {
        self.running.exited().and_then(|status| status.code())
    }
}

pub fn canonical(terminal: &File) -> bool {
    let modes = rustix::termios::tcgetattr(terminal).unwrap();
    modes
        .local_modes
        .contains(rustix::termios::LocalModes::ICANON)
}
