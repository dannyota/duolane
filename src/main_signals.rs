use duolane::tui::{Stop, StopSignals};

pub(super) fn watch() -> std::io::Result<()> {
    let mut signals = ServiceShutdownSignals::new()?;
    tokio::spawn(async move {
        while let Ok(stop) = signals.recv().await {
            StopSignals::received().signal(stop);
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

    pub(super) async fn recv(&mut self) -> std::io::Result<Stop> {
        tokio::select! {
            _ = self.interrupt.recv() => Ok(Stop::Asked),
            _ = self.terminate.recv() => Ok(Stop::Asked),
            _ = self.hangup.recv() => Ok(Stop::Hangup),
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

    pub(super) async fn recv(&mut self) -> std::io::Result<Stop> {
        let received = self.ctrl_c.recv().await;
        let ended = || std::io::Error::other("signals ended");
        received.map(|()| Stop::Asked).ok_or_else(ended)
    }
}

#[cfg(not(any(unix, windows)))]
pub(super) struct ServiceShutdownSignals;

#[cfg(not(any(unix, windows)))]
impl ServiceShutdownSignals {
    pub(super) fn new() -> std::io::Result<Self> {
        Ok(Self)
    }

    pub(super) async fn recv(&mut self) -> std::io::Result<Stop> {
        tokio::signal::ctrl_c().await.map(|()| Stop::Asked)
    }
}
