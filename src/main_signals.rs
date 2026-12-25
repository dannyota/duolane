use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const ONE_HANGUP: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Received {
    #[cfg_attr(not(unix), allow(dead_code))]
    Hangup,
    Stop,
}

pub(super) fn same_hangup(first: Received, again: Received, since: Duration) -> bool {
    first == Received::Hangup && again == Received::Hangup && since < ONE_HANGUP
}

impl ServiceShutdownSignals {
    pub(super) async fn forced(&mut self, first: Received) -> std::io::Result<()> {
        let started = Instant::now();
        while same_hangup(first, self.recv().await?, started.elapsed()) {}
        Ok(())
    }
}

pub(super) struct ShutdownWatch {
    pub(super) requested: Arc<AtomicBool>,
    pub(super) forced: Arc<AtomicBool>,
    pub(super) task: tokio::task::JoinHandle<()>,
}

pub(super) fn watch(runtime: &tokio::runtime::Runtime) -> std::io::Result<ShutdownWatch> {
    let (requested, force) = (Arc::<AtomicBool>::default(), Arc::<AtomicBool>::default());
    let flags = (requested.clone(), force.clone());
    let mut signals = {
        let _guard = runtime.enter();
        ServiceShutdownSignals::new()?
    };
    let task = runtime.spawn(async move {
        let Ok(first) = signals.recv().await else {
            return;
        };
        flags.0.store(true, Ordering::Release);
        if signals.forced(first).await.is_ok() {
            flags.1.store(true, Ordering::Release);
        }
    });
    Ok(ShutdownWatch {
        requested,
        forced: force,
        task,
    })
}

#[cfg(unix)]
pub(super) fn shutdown_signal_kinds() -> [tokio::signal::unix::SignalKind; 3] {
    [
        tokio::signal::unix::SignalKind::interrupt(),
        tokio::signal::unix::SignalKind::terminate(),
        tokio::signal::unix::SignalKind::hangup(),
    ]
}

#[cfg(unix)]
pub(super) struct ServiceShutdownSignals {
    interrupt: tokio::signal::unix::Signal,
    terminate: tokio::signal::unix::Signal,
    hangup: tokio::signal::unix::Signal,
}

#[cfg(unix)]
impl ServiceShutdownSignals {
    pub(super) fn new() -> std::io::Result<Self> {
        let [interrupt, terminate, hangup] = shutdown_signal_kinds();
        Ok(Self {
            interrupt: tokio::signal::unix::signal(interrupt)?,
            terminate: tokio::signal::unix::signal(terminate)?,
            hangup: tokio::signal::unix::signal(hangup)?,
        })
    }

    pub(super) async fn recv(&mut self) -> std::io::Result<Received> {
        tokio::select! {
            _ = self.interrupt.recv() => Ok(Received::Stop),
            _ = self.terminate.recv() => Ok(Received::Stop),
            _ = self.hangup.recv() => Ok(Received::Hangup),
        }
    }
}

#[cfg(windows)]
pub(super) struct ServiceShutdownSignals {
    ctrl_c: tokio::signal::windows::CtrlC,
}

#[cfg(windows)]
impl ServiceShutdownSignals {
    pub(super) fn new() -> std::io::Result<Self> {
        Ok(Self {
            ctrl_c: tokio::signal::windows::ctrl_c()?,
        })
    }

    pub(super) async fn recv(&mut self) -> std::io::Result<Received> {
        let _ = self.ctrl_c.recv().await;
        Ok(Received::Stop)
    }
}

#[cfg(not(any(unix, windows)))]
pub(super) struct ServiceShutdownSignals;

#[cfg(not(any(unix, windows)))]
impl ServiceShutdownSignals {
    pub(super) fn new() -> std::io::Result<Self> {
        Ok(Self)
    }

    pub(super) async fn recv(&mut self) -> std::io::Result<Received> {
        tokio::signal::ctrl_c().await.map(|()| Received::Stop)
    }
}
