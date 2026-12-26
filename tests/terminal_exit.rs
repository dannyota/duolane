#![cfg(unix)]

#[path = "support/hermetic.rs"]
mod hermetic;
#[path = "support/terminal.rs"]
mod terminal;
#[path = "support/watchdog.rs"]
mod watchdog;

use std::io::BufRead;
use std::net::TcpStream;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;
use terminal::*;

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
fn serve_with_a_held_request_quits_at_once_on_a_second_typed_interrupt() {
    let root = root();
    let mut held = Held::serve(root.path(), true);
    let screen = held.screen.as_mut().unwrap();
    screen.types(b"\x03");
    until(|| TcpStream::connect(&held.address).err());
    screen.types(b"\x03");
    let code = held.code();
    assert!(code == Some(130), "{code:?}");
    assert!(canonical(&held.terminal));
    held.screen.as_mut().unwrap().shows(SCREEN_OFF);
}

#[test]
fn quit_keys_and_signals_end_every_dashboard_normally() {
    let root = root();
    program(root.path(), "agy", "echo 1.0.0");
    let url = snapshots();
    let port = free_port();
    let serve = ["serve", "--port", &port];
    let monitor = ["monitor", "--url", &url];
    for (args, keys) in [
        (&["demo"][..], &[&b"q"[..], b"\x03"][..]),
        (&monitor, &[b"q", b"\x03"]),
        (&["agy", "serve"], &[b"q", b"\x03"]),
        (&serve, &[b"\x03"]),
    ] {
        let controlling = args[0] == "agy";
        let signals = [libc::SIGTERM, libc::SIGINT, libc::SIGHUP];
        let ways = keys.iter().map(|key| Ok(*key)).chain(signals.map(Err));
        for way in ways {
            let (mut running, master, slave) = in_terminal(command(root.path(), args), controlling);
            let mut screen = Screen::of(master);
            screen.shows(SCREEN_ON);
            screen.next_chunk();
            match way {
                Ok(key) => screen.types(key),
                Err(signal) => {
                    assert!(unsafe { libc::kill(running.0.id() as i32, signal) } == 0)
                }
            }
            let code = running.exited().map(|status| status.code());
            assert!(code == Some(Some(0)), "{} {way:?} {code:?}", args[0]);
            screen.shows(SCREEN_OFF);
            assert!(controlling || canonical(&slave), "{} {way:?}", args[0]);
        }
    }
}

#[test]
fn a_confirmed_quit_key_ends_serve_normally() {
    let root = root();
    let port = free_port();
    let serve = command(root.path(), &["serve", "--port", &port]);
    let (mut running, master, slave) = in_terminal(serve, false);
    let mut screen = Screen::of(master);
    screen.shows(SCREEN_ON);
    screen.types(b"q");
    let status = until(|| {
        screen.types(b"y");
        std::thread::sleep(Duration::from_millis(300));
        running.0.try_wait().unwrap()
    });
    assert!(status.code() == Some(0), "{status:?}");
    assert!(canonical(&slave));
}

#[test]
fn a_closed_pipe_on_an_open_terminal_is_an_error() {
    let root = root();
    for drawn in [false, true] {
        let (_master, slave) = pty();
        let (reader, writer) = std::io::pipe().unwrap();
        let mut command = command(root.path(), &["demo"]);
        command.stdin(slave.try_clone().unwrap()).stdout(writer);
        command.stderr(Stdio::null());
        leads_a_session(&mut command, true);
        let mut running = Running(command.spawn().unwrap());
        drop(command);
        let mut reader = std::io::BufReader::new(reader);
        let mut seen = Vec::new();
        while drawn && !seen.ends_with(SCREEN_ON) {
            assert!(reader.read_until(b'h', &mut seen).unwrap() > 0);
        }
        drop(reader);
        let code = running.exited().map(|status| status.code());
        assert!(code == Some(Some(1)), "{drawn} {code:?}");
    }
}

fn hands_off(root: &Path, screen: &mut Screen) -> i32 {
    let child = root.join("child");
    screen.shows(SCREEN_ON);
    screen.types(b"uatoy\r");
    until(|| {
        if let Ok(id) = std::fs::read_to_string(&child) {
            return id.trim().parse().ok();
        }
        screen.types(b"\r");
        std::thread::sleep(Duration::from_millis(300));
        None
    })
}

fn sign_in(root: &Path, script: &str) {
    let child = root.join("child");
    let script = format!(
        "case \"$*\" in *login*) {script}; echo $$ > '{0}.tmp'; /bin/mv '{0}.tmp' '{0}'; while :; do /bin/sleep 0.05; done;; esac; exit 1",
        child.display()
    );
    program(root, "claude", &script);
}

fn stubborn_sign_in(root: &Path) {
    sign_in(root, "trap '' HUP TERM INT");
}

fn alive(child: i32) -> bool {
    unsafe { libc::kill(child, 0) == 0 }
}

fn assert_stopped(child: i32) {
    until(|| (!alive(child)).then_some(()));
}

#[test]
fn a_signal_during_a_handoff_closes_the_listeners_and_asks_the_command() {
    for signal in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
        let root = root();
        let (refused, asked) = (root.path().join("refused"), root.path().join("asked"));
        sign_in(
            root.path(),
            &format!(
                "trap 'while [ ! -f {} ]; do /bin/sleep 0.05; done; echo > {}; exit 0' TERM",
                refused.display(),
                asked.display()
            ),
        );
        let port = free_port();
        let serve = command(root.path(), &["serve", "--port", &port]);
        let (mut running, master, _slave) = in_terminal(serve, true);
        let mut screen = Screen::of(master);
        let child = hands_off(root.path(), &mut screen);
        assert!(unsafe { libc::kill(running.0.id() as i32, signal) } == 0);
        until(|| TcpStream::connect(format!("127.0.0.1:{port}")).err());
        std::fs::write(&refused, "").unwrap();
        let code = running.exited().map(|status| status.code());
        assert!(code == Some(Some(0)), "{signal} {code:?}");
        assert!(asked.exists(), "{signal}");
        assert!(!alive(child));
        let shown = screen.rest();
        assert!(count(&shown, SCREEN_ENTERED) == 1, "{signal}");
        assert!(count(&shown, b"Press Enter") == 0, "{signal}");
    }
}

#[test]
fn a_second_signal_during_a_handoff_forces_the_quit() {
    let root = root();
    stubborn_sign_in(root.path());
    let port = free_port();
    let serve = command(root.path(), &["serve", "--port", &port]);
    let (mut running, master, _slave) = in_terminal(serve, true);
    let child = hands_off(root.path(), &mut Screen::of(master));
    let signal = || assert!(unsafe { libc::kill(running.0.id() as i32, libc::SIGTERM) } == 0);
    signal();
    until(|| TcpStream::connect(format!("127.0.0.1:{port}")).err());
    signal();
    let code = running.exited().map(|status| status.code());
    assert!(code == Some(Some(130)), "{code:?}");
    assert_stopped(child);
}

#[test]
fn an_interrupt_typed_during_a_handoff_reaches_only_the_command() {
    let root = root();
    sign_in(root.path(), "trap 'exit 7' INT");
    let port = free_port();
    let serve = command(root.path(), &["serve", "--port", &port]);
    let (mut running, master, _slave) = in_terminal(serve, true);
    let mut screen = Screen::of(master);
    hands_off(root.path(), &mut screen);
    screen.types(b"q\x03");
    screen.shows(b"Press Enter");
    TcpStream::connect(format!("127.0.0.1:{port}")).unwrap();
    screen.types(b"\x03");
    let code = running.exited().map(|status| status.code());
    assert!(code == Some(Some(0)), "{code:?}");
}

#[test]
fn a_shutdown_ignores_quit_keys_and_a_terminal_that_closes_without_a_signal() {
    let root = root();
    for closes in [true, false] {
        let mut held = Held::serve(root.path(), true);
        let screen = held.screen.as_mut().unwrap();
        screen.types(b"\x03");
        screen.shows(b"Shutting down");
        screen.types(b"qy");
        held.stops_accepting();
        if closes {
            held.close();
        }
        held.answer();
        let code = held.code();
        assert!(code == Some(0), "{closes} {code:?}");
    }
}

#[test]
fn a_terminal_that_closes_during_a_handoff_stops_the_command_and_serve() {
    for signalled in [true, false] {
        let root = root();
        stubborn_sign_in(root.path());
        let port = free_port();
        let status = root.path().join("status");
        let mut serve = command(root.path(), &["serve", "--port", &port]);
        if !signalled {
            serve = under_a_shell(&serve, &status);
        }
        let (mut running, master, slave) = in_terminal(serve, true);
        let mut screen = Screen::of(master);
        let child = hands_off(root.path(), &mut screen);
        drop(slave);
        screen.close();
        let code = running.exited().and_then(|status| status.code());
        assert_stopped(child);
        if signalled {
            assert!(code == Some(0), "{code:?}");
        } else {
            let code = until(|| std::fs::read_to_string(&status).ok());
            assert!(code == "0\n", "{code}");
        }
    }
}
