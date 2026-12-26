use duolane::tui::StopSignals;
use std::time::Duration;
use tokio::time::Instant;

const ONE_HANGUP: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Received {
    #[cfg_attr(not(unix), allow(dead_code))]
    Hangup,
    Stop,
}

pub(super) struct FirstSignal {
    kind: Received,
    at: Instant,
}

impl FirstSignal {
    pub(super) fn now(kind: Received) -> Self {
        let at = Instant::now();
        Self { kind, at }
    }

    pub(super) fn is_forced_by(&self, again: Received) -> bool {
        let one_terminal = self.kind == Received::Hangup && again == Received::Hangup;
        !one_terminal || self.at.elapsed() >= ONE_HANGUP
    }
}

impl ServiceShutdownSignals {
    pub(super) async fn forced(&mut self, first: Received) -> std::io::Result<()> {
        let first = FirstSignal::now(first);
        while !first.is_forced_by(self.recv().await?) {}
        Ok(())
    }
}

pub(super) fn watch(runtime: &tokio::runtime::Runtime) -> std::io::Result<()> {
    let mut signals = {
        let _guard = runtime.enter();
        ServiceShutdownSignals::new()?
    };
    runtime.spawn(async move {
        let Ok(first) = signals.recv().await else {
            return;
        };
        StopSignals::received().request();
        if signals.forced(first).await.is_ok() {
            StopSignals::received().force();
        }
    });
    Ok(())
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
