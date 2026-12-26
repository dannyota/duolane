#![cfg(unix)]

#[path = "support/hermetic.rs"]
mod hermetic;
#[path = "support/terminal.rs"]
mod terminal;
#[path = "support/watchdog.rs"]
mod watchdog;

use std::io::Write;
use std::net::TcpStream;
use std::path::Path;
use terminal::*;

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
    program(root.path(), "agy", "echo 1.0.0");
    let url = snapshots();
    let port = free_port();
    let status = root.path().join("status");
    for args in [
        &["demo"][..],
        &["monitor", "--url", &url],
        &["serve", "--port", &port],
        &["agy", "serve"],
    ] {
        let shell = under_a_shell(&command(root.path(), args), &status);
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
    program(root.path(), "agy", "echo 1.0.0");
    for typed in [&b""[..], b"\x1b["] {
        let ended = close_terminal_of(root.path(), &["agy", "serve"], true, typed);
        let code = ended.map(|status| status.code());
        assert!(code == Some(Some(0)), "{code:?}");
    }
}

#[test]
fn profile_menu_ends_when_its_terminal_closes_without_a_signal() {
    let root = root();
    program(root.path(), "claude", "exit 1");
    for typed in [&b""[..], b"j"] {
        let ended = close_terminal_of(root.path(), &["accounts", "use"], false, typed);
        let code = ended.map(|status| status.code());
        assert!(code == Some(Some(1)), "{code:?}");
    }
}

#[test]
fn dashboards_end_when_their_terminal_closes_before_they_draw() {
    let url = snapshots();
    let port = free_port();
    for args in [
        &["demo"][..],
        &["monitor", "--url", &url],
        &["serve", "--port", &port],
    ] {
        let root = root();
        std::fs::create_dir(root.path().join("config")).unwrap();
        let config = root.path().join("config/config.json");
        let made = std::process::Command::new("/usr/bin/mkfifo")
            .arg(&config)
            .status();
        assert!(made.unwrap().success());
        let status = root.path().join("status");
        let shell = under_a_shell(&command(root.path(), args), &status);
        let (shell, master, _) = in_terminal(shell, true);
        std::thread::spawn(move || {
            let fifo = std::fs::OpenOptions::new().write(true).open(&config);
            drop((shell, master));
            let ready = config.with_extension("ready");
            std::fs::write(&ready, "{}").unwrap();
            std::fs::rename(&ready, &config).unwrap();
            fifo.unwrap().write_all(b"{}").unwrap();
        });
        let code = until(|| std::fs::read_to_string(&status).ok());
        assert!(code == "0\n", "{} {code}", args[0]);
    }
}

#[test]
fn a_held_request_finishes_after_a_hangup() {
    let root = root();
    for (dashboard, closes) in [(true, false), (false, false), (true, true)] {
        let mut held = Held::serve(root.path(), dashboard);
        if closes {
            held.close();
        } else {
            held.signal(libc::SIGHUP);
        }
        held.stops_accepting();
        held.answer();
        let code = held.code();
        assert!(code == Some(0), "{dashboard} {closes} {code:?}");
    }
}
