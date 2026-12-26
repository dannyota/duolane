#![cfg(unix)]

#[path = "support/hermetic.rs"]
mod hermetic;
#[path = "support/watchdog.rs"]
mod watchdog;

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
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};
use watchdog::TEST_WATCHDOG;

const SCREEN_ON: &[u8] = b"\x1b[?2004h";
const CURSOR_OFF: &[u8] = b"\x1b[?25l";

fn pty() -> (File, File) {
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

struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Running {
    fn exited(&mut self) -> Option<ExitStatus> {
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

fn command(root: &Path, args: &[&str]) -> Command {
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

fn in_terminal(mut command: Command, controlling: bool) -> (Running, File, File) {
    let (master, slave) = pty();
    let end = || Stdio::from(slave.try_clone().unwrap());
    command.stdin(end()).stdout(end()).stderr(end());
    unsafe {
        command.pre_exec(move || {
            if libc::setsid() < 0 || controlling && libc::ioctl(0, libc::TIOCSCTTY as _, 0) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    (Running(command.spawn().unwrap()), master, slave)
}

fn close_terminal_of(
    root: &Path,
    args: &[&str],
    controlling: bool,
    typed: &[u8],
) -> Option<ExitStatus> {
    let (mut running, master, slave) = in_terminal(command(root, args), controlling);
    close_when_shown(master, slave, args[0] == "accounts", typed);
    running.exited()
}

fn close_when_shown(mut master: File, slave: File, menu: bool, typed: &[u8]) {
    let mut output = master.try_clone().unwrap();
    let (stop, stopped) = channel::<()>();
    let (send, chunks) = channel();
    let reader = std::thread::spawn(move || {
        let mut buffer = [0; 8192];
        while stopped.try_recv().is_err() {
            let mut ready = [PollFd::new(&output, PollFlags::IN)];
            let wait = Timespec::try_from(Duration::from_millis(20)).unwrap();
            if poll(&mut ready, Some(&wait)) == Ok(1) {
                let Ok(count @ 1..) = output.read(&mut buffer) else {
                    break;
                };
                let _ = send.send(buffer[..count].to_vec());
            }
        }
    });
    let mut seen = Vec::new();
    let shown = if menu { CURSOR_OFF } else { SCREEN_ON };
    while !seen.windows(shown.len()).any(|bytes| bytes == shown) {
        seen.extend(chunks.recv_timeout(TEST_WATCHDOG).unwrap());
    }
    if !menu {
        chunks.recv_timeout(TEST_WATCHDOG).unwrap();
    }
    master.write_all(typed).unwrap();
    let written = Instant::now();
    while !typed.is_empty() && rustix::io::ioctl_fionread(&slave).unwrap() > 0 {
        assert!(written.elapsed() < TEST_WATCHDOG);
        std::thread::yield_now();
    }
    stop.send(()).unwrap();
    reader.join().unwrap();
    drop(master);
}

fn root() -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(root.path().join(".gemini/antigravity-cli")).unwrap();
    std::fs::create_dir(root.path().join("bin")).unwrap();
    root
}

fn free_port() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.local_addr().unwrap().port().to_string()
}

fn snapshots() -> String {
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

fn every_hangup(root: &Path, args: &[&str], after: impl Fn()) {
    for controlling in [true, false] {
        for typed in [&b""[..], b"\x1b["] {
            let status = close_terminal_of(root, args, controlling, typed);
            let ended = status.map(|status| status.code());
            assert!(
                ended == Some(Some(0)),
                "{} {controlling} {} {ended:?}",
                args[0],
                typed.len()
            );
            after();
        }
    }
}

#[test]
fn demo_and_monitor_end_when_their_terminal_closes() {
    let root = root();
    let url = snapshots();
    every_hangup(root.path(), &["demo"], || {});
    every_hangup(root.path(), &["monitor", "--url", &url], || {});
}

#[test]
fn serve_shuts_down_when_its_terminal_closes() {
    let root = root();
    let port = free_port();
    every_hangup(root.path(), &["serve", "--port", &port], || {
        assert!(TcpStream::connect(format!("127.0.0.1:{port}")).is_err());
    });
}

#[test]
fn dashboards_end_when_the_shell_that_owns_the_terminal_dies() {
    let root = root();
    let url = snapshots();
    let port = free_port();
    let status = root.path().join("status");
    let script = format!(
        "exec 3<&0; (trap '' HUP; \"$@\" <&3; echo $? > '{0}.tmp'; /bin/mv '{0}.tmp' '{0}') & wait",
        status.display()
    );
    for args in [
        &["demo"][..],
        &["monitor", "--url", &url],
        &["serve", "--port", &port],
    ] {
        let plain = command(root.path(), args);
        let mut shell = Command::new("/bin/sh");
        shell.args(["-c", &script, "sh"]).arg(plain.get_program());
        shell.args(plain.get_args()).current_dir(root.path());
        shell.env_clear();
        for (name, value) in plain.get_envs() {
            shell.env(name, value.unwrap());
        }
        let (mut running, master, slave) = in_terminal(shell, true);
        close_when_shown(master, slave, false, b"");
        assert!(running.exited().is_some());
        let code = until(|| std::fs::read_to_string(&status).ok());
        assert!(code == "0\n", "{} {code}", args[0]);
        std::fs::remove_file(&status).unwrap();
    }
}

#[test]
fn agy_bridge_ends_when_its_terminal_closes() {
    let root = root();
    let agy = root.path().join("bin/agy");
    std::fs::write(&agy, "#!/bin/sh\necho 1.0.0\n").unwrap();
    std::fs::set_permissions(&agy, std::fs::Permissions::from_mode(0o700)).unwrap();
    for typed in [&b""[..], b"\x1b["] {
        let ended = close_terminal_of(root.path(), &["agy", "serve"], true, typed);
        let code = ended.map(|status| status.code());
        assert!(matches!(code, Some(Some(0 | 1))), "{code:?}");
    }
}

#[test]
fn profile_menu_ends_when_its_terminal_closes_without_a_signal() {
    let root = root();
    let claude = root.path().join("bin/claude");
    std::fs::write(&claude, "#!/bin/sh\nexit 1\n").unwrap();
    std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o700)).unwrap();
    for typed in [&b""[..], b"j"] {
        let ended = close_terminal_of(root.path(), &["accounts", "use"], false, typed);
        let code = ended.map(|status| status.code());
        assert!(code == Some(Some(1)), "{code:?}");
    }
}

fn until<T>(mut check: impl FnMut() -> Option<T>) -> T {
    let started = Instant::now();
    loop {
        if let Some(found) = check() {
            return found;
        }
        assert!(started.elapsed() < TEST_WATCHDOG);
        std::thread::sleep(Duration::from_millis(5));
    }
}

struct Held {
    running: Running,
    terminal: File,
    client: TcpStream,
    upstream: TcpStream,
    address: String,
}

impl Held {
    fn serve(root: &Path, dashboard: bool) -> Self {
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
        let (running, mut master, terminal) = in_terminal(command, false);
        std::thread::spawn(move || {
            let mut buffer = [0; 8192];
            while matches!(master.read(&mut buffer), Ok(1..)) {}
        });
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
            client,
            upstream,
            address,
        }
    }

    fn signal(&mut self, signal: i32) {
        assert!(self.running.0.try_wait().unwrap().is_none());
        assert!(unsafe { libc::kill(self.running.0.id() as i32, signal) } == 0);
    }

    fn stops_accepting(&self) {
        until(|| TcpStream::connect(&self.address).err());
    }

    fn code(&mut self) -> Option<i32> {
        self.running.exited().and_then(|status| status.code())
    }
}

#[test]
fn serve_with_a_held_request_quits_at_once_on_a_second_signal() {
    let root = root();
    for dashboard in [true, false] {
        for (first, second) in [
            (libc::SIGTERM, libc::SIGTERM),
            (libc::SIGINT, libc::SIGHUP),
            (libc::SIGHUP, libc::SIGINT),
        ] {
            let mut held = Held::serve(root.path(), dashboard);
            held.signal(first);
            held.stops_accepting();
            held.signal(second);
            let code = held.code();
            assert!(code == Some(130), "{dashboard} {first} {code:?}");
            assert!(canonical(&held.terminal), "{dashboard} {first}");
        }
    }
}

#[test]
fn two_hangups_of_one_closed_terminal_let_a_held_request_finish() {
    let root = root();
    for dashboard in [true, false] {
        until(|| {
            let mut held = Held::serve(root.path(), dashboard);
            let first = Instant::now();
            held.signal(libc::SIGHUP);
            held.stops_accepting();
            held.signal(libc::SIGHUP);
            if first.elapsed() > Duration::from_millis(700) {
                return None;
            }
            std::thread::sleep(Duration::from_millis(400));
            assert!(held.running.0.try_wait().unwrap().is_none(), "{dashboard}");
            held.upstream.set_nonblocking(false).unwrap();
            held.upstream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}")
                .unwrap();
            let mut answer = String::new();
            held.client.read_to_string(&mut answer).unwrap();
            assert!(answer.starts_with("HTTP/1.1 200"), "{dashboard}");
            let code = held.code();
            assert!(code == Some(0), "{dashboard} {code:?}");
            Some(())
        });
    }
}

fn canonical(terminal: &File) -> bool {
    let modes = rustix::termios::tcgetattr(terminal).unwrap();
    modes
        .local_modes
        .contains(rustix::termios::LocalModes::ICANON)
}
