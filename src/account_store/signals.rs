use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard};

static CANCELLED: AtomicBool = AtomicBool::new(false);
static SIGNALLED: AtomicBool = AtomicBool::new(false);
static SIGNAL_LOCK: Mutex<()> = Mutex::new(());

extern "C" fn cancel_signal(_: libc::c_int) {
    SIGNALLED.store(true, Ordering::Relaxed);
    CANCELLED.store(true, Ordering::Relaxed);
}

pub(crate) struct Signals {
    _lock: MutexGuard<'static, ()>,
    interrupt: libc::sigaction,
    terminate: libc::sigaction,
    hangup: libc::sigaction,
    active: bool,
}

impl Signals {
    pub(crate) fn install() -> anyhow::Result<Self> {
        let lock = SIGNAL_LOCK
            .lock()
            .map_err(|_| anyhow::anyhow!("signal lock poisoned"))?;
        SIGNALLED.store(false, Ordering::Relaxed);
        CANCELLED.store(false, Ordering::Relaxed);
        unsafe {
            let mut action: libc::sigaction = std::mem::zeroed();
            action.sa_sigaction = cancel_signal as *const () as usize;
            libc::sigemptyset(&mut action.sa_mask);
            let mut interrupt = std::mem::zeroed();
            let mut terminate = std::mem::zeroed();
            let mut hangup = std::mem::zeroed();
            if libc::sigaction(libc::SIGINT, &action, &mut interrupt) != 0 {
                return Err(std::io::Error::last_os_error().into());
            }
            if libc::sigaction(libc::SIGTERM, &action, &mut terminate) != 0 {
                let error = std::io::Error::last_os_error();
                libc::sigaction(libc::SIGINT, &interrupt, std::ptr::null_mut());
                return Err(error.into());
            }
            if libc::sigaction(libc::SIGHUP, &action, &mut hangup) != 0 {
                let error = std::io::Error::last_os_error();
                libc::sigaction(libc::SIGTERM, &terminate, std::ptr::null_mut());
                libc::sigaction(libc::SIGINT, &interrupt, std::ptr::null_mut());
                return Err(error.into());
            }
            Ok(Self {
                _lock: lock,
                interrupt,
                terminate,
                hangup,
                active: true,
            })
        }
    }

    pub(crate) fn cancel_flag(&self) -> &'static AtomicBool {
        &CANCELLED
    }

    pub(crate) fn signalled(&self) -> bool {
        SIGNALLED.load(Ordering::Relaxed)
    }

    pub(crate) fn restore(&mut self) {
        if self.active {
            unsafe {
                libc::sigaction(libc::SIGINT, &self.interrupt, std::ptr::null_mut());
                libc::sigaction(libc::SIGTERM, &self.terminate, std::ptr::null_mut());
                libc::sigaction(libc::SIGHUP, &self.hangup, std::ptr::null_mut());
            }
            self.active = false;
        }
    }
}

impl Drop for Signals {
    fn drop(&mut self) {
        self.restore();
    }
}
