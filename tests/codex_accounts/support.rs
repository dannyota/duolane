use super::{Fixture, Run, SECRET, WATCHDOG, chmod, private_dir};
use std::ffi::CString;
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

const FAKE: &str = r#"#!/bin/sh
dir=${0%/*}
printf '%s\n' "$*" >> "$dir/log"
env > "$dir/env"
pwd -P > "$dir/pwd"
umask > "$dir/umask"
cp config.toml "$dir/config.$1"
echo 'rewritten = true' > config.toml
case "$1" in
  login) cp "$dir/auth.next" auth.json ;;
  logout) rm -f auth.json ;;
esac
if [ -f "$dir/on.$1" ]; then . "$dir/on.$1"; fi
exit 0
"#;

pub struct Tty {
    child: Child,
    pub input: File,
    chunks: Receiver<Vec<u8>>,
    seen: Vec<u8>,
}

pub fn pty() -> (File, File) {
    let (mut master, mut slave) = (-1, -1);
    unsafe {
        assert!(
            libc::openpty(
                &mut master,
                &mut slave,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            ) == 0
        );
        let files = (File::from_raw_fd(master), File::from_raw_fd(slave));
        for file in [&files.0, &files.1] {
            assert!(libc::fcntl(file.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) == 0);
        }
        files
    }
}

impl Tty {
    pub fn wait_for(&mut self, text: &str) {
        while !String::from_utf8_lossy(&self.seen).contains(text) {
            let chunk = self.chunks.recv_timeout(WATCHDOG);
            self.seen
                .extend(chunk.expect("terminal text never appeared"));
        }
    }

    pub fn answer(&mut self, line: &str) {
        self.input.write_all(line.as_bytes()).unwrap();
    }

    pub fn pid(&self) -> i32 {
        self.child.id() as i32
    }

    pub fn signal(&self, signal: i32) {
        assert!(unsafe { libc::kill(self.pid(), signal) } == 0);
    }

    pub fn kill_group(mut self) {
        let kill = || unsafe { libc::kill(-self.pid(), libc::SIGKILL) } == 0;
        assert!(kill());
        let until = Instant::now() + Duration::from_millis(100);
        while Instant::now() < until && (kill() || kill()) {
            std::thread::sleep(Duration::from_millis(2));
        }
        self.child.wait().unwrap();
    }

    pub fn kill(mut self) {
        self.child.kill().unwrap();
        self.child.wait().unwrap();
    }

    pub fn finish(mut self) -> Run {
        let (send, done) = channel();
        let mut stdout = self.child.stdout.take().unwrap();
        std::thread::spawn(move || {
            let mut out = String::new();
            stdout.read_to_string(&mut out).unwrap();
            send.send(out)
        });
        let out = done.recv_timeout(WATCHDOG).expect("duolane did not finish");
        let status = self.child.wait().unwrap();
        while let Ok(chunk) = self.chunks.recv_timeout(WATCHDOG) {
            self.seen.extend(chunk);
        }
        let err = String::from_utf8_lossy(&self.seen).replace('\r', "");
        for text in [&out, &err] {
            assert!(!text.contains(SECRET) && !text.contains("e30."));
        }
        Run {
            code: status.code(),
            out,
            err,
        }
    }
}

impl Drop for Tty {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub struct Gate(PathBuf);

impl Gate {
    pub fn new(path: PathBuf) -> Self {
        let name = CString::new(path.as_os_str().as_bytes()).unwrap();
        assert!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) } == 0);
        Self(path)
    }

    pub fn wait(&self) {
        assert!(self.arrived(), "fake codex never ran");
    }

    pub fn arrived(&self) -> bool {
        let path = self.0.clone();
        let (send, done) = channel();
        std::thread::spawn(move || {
            let mut line = String::new();
            let read = File::open(path).and_then(|file| BufReader::new(file).read_line(&mut line));
            send.send(read.is_ok() && line.ends_with('\n'))
        });
        done.recv_timeout(WATCHDOG) == Ok(true)
    }

    pub fn open(&self) {
        let path = self.0.clone();
        let (send, done) = channel();
        std::thread::spawn(move || send.send(std::fs::write(path, b"go\n").is_ok()));
        assert!(done.recv_timeout(WATCHDOG).expect("fake codex is gone"));
    }
}

pub fn busy(path: &Path) -> bool {
    File::open(path).unwrap().try_lock().is_err()
}

pub fn wait_free(path: &Path) {
    let file = File::open(path).unwrap();
    let (send, done) = channel();
    std::thread::spawn(move || send.send(file.lock().is_ok()));
    assert!(done.recv_timeout(WATCHDOG).expect("lock stayed busy"));
}

pub fn gone(pid: &Path) -> bool {
    let pid: i32 = std::fs::read_to_string(pid)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    unsafe { libc::kill(pid, 0) != 0 }
}

impl Fixture {
    pub fn fake(&self) -> PathBuf {
        let bin = self.root.join("bin");
        if !bin.exists() {
            private_dir(&bin);
            std::fs::write(bin.join("codex"), FAKE).unwrap();
            chmod(&bin.join("codex"), 0o700);
            Gate::new(bin.join("hold"));
        }
        bin
    }

    pub fn next_login(&self, auth: &[u8]) {
        super::private_file(&self.fake().join("auth.next"), auth);
    }

    pub fn on(&self, command: &str, script: &str) {
        std::fs::write(self.fake().join(format!("on.{command}")), script).unwrap();
    }

    pub fn calls(&self) -> Vec<String> {
        let log = std::fs::read_to_string(self.fake().join("log")).unwrap_or_default();
        log.lines().map(str::to_owned).collect()
    }

    pub fn handed_off(&self, args: &[&str]) -> Tty {
        let monitor = std::process::id().to_string();
        self.start(args, &[("DUOLANE_HANDOFF", &monitor)], true)
    }

    pub fn tty(&self, args: &[&str], env: &[(&str, &str)]) -> Tty {
        self.start(args, env, false)
    }

    fn start(&self, args: &[&str], env: &[(&str, &str)], group: bool) -> Tty {
        let path = format!("{}:/usr/bin:/bin", self.fake().display());
        let (master, slave) = pty();
        let child = {
            let mut command = self.command(&[&["codex", "accounts"], args].concat(), &[]);
            command
                .env("PATH", path)
                .envs(env.iter().copied())
                .stdin(Stdio::from(slave.try_clone().unwrap()))
                .stderr(Stdio::from(slave))
                .stdout(Stdio::piped());
            if group {
                command.process_group(0);
            }
            command.spawn().unwrap()
        };
        let mut reader = master.try_clone().unwrap();
        let (send, chunks) = channel();
        std::thread::spawn(move || {
            let mut buffer = [0; 4096];
            while let Ok(count @ 1..) = reader.read(&mut buffer) {
                if send.send(buffer[..count].to_vec()).is_err() {
                    break;
                }
            }
        });
        Tty {
            child,
            input: master,
            chunks,
            seen: Vec::new(),
        }
    }

    pub fn run_tty(&self, args: &[&str]) -> Run {
        self.tty(args, &[]).finish()
    }
}

pub fn identity(dir: &Path) -> String {
    let stat = std::fs::metadata(dir).unwrap();
    let birth = stat
        .created()
        .unwrap()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap();
    format!(
        "{}:{}:{}:{}",
        stat.dev(),
        stat.ino(),
        birth.as_secs(),
        birth.subsec_nanos()
    )
}
