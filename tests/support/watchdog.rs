#![allow(dead_code)]

use std::future::Future;
use std::sync::mpsc::RecvTimeoutError;
use std::time::Duration;

pub const TEST_WATCHDOG: Duration = Duration::from_secs(60);

pub async fn within_wall_time<F: Future>(limit: Duration, future: F) -> Option<F::Output> {
    let (_finished, finished) = std::sync::mpsc::channel::<()>();
    let (expire, expired) = tokio::sync::oneshot::channel::<()>();
    std::thread::spawn(move || {
        if let Err(RecvTimeoutError::Timeout) = finished.recv_timeout(limit) {
            let _ = expire.send(());
        }
    });
    tokio::select! {
        biased;
        output = future => Some(output),
        Ok(()) = expired => None,
    }
}

pub async fn watchdog<F: Future>(future: F) -> F::Output {
    within_wall_time(TEST_WATCHDOG, future)
        .await
        .expect("test step did not finish before the watchdog")
}
