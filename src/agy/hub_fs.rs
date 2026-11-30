use super::*;

impl Hub {
    pub(super) fn operation_deadline(&self) -> tokio::time::Instant {
        #[cfg(test)]
        let duration = Duration::from_millis(self.inner.deadline_ms.load(Ordering::Acquire) as u64);
        #[cfg(not(test))]
        let duration = Duration::from_secs(30);
        tokio::time::Instant::now() + duration
    }
    pub(super) async fn start_connection(
        &self,
        deadline: tokio::time::Instant,
        permit: Arc<super::super::children::ProcessPermit>,
    ) -> Result<Connection> {
        self.start_connection_review(deadline, permit, false).await
    }
    pub(super) async fn start_connection_review(
        &self,
        deadline: tokio::time::Instant,
        permit: Arc<super::super::children::ProcessPermit>,
        review_turn: bool,
    ) -> Result<Connection> {
        tracked(async {
            let inner = self.inner.clone();
            let mut stopping = inner.stopping.subscribe();
            let (sender, receiver) = tokio::sync::oneshot::channel();
            tokio::task::spawn_blocking(move || {
                #[cfg(test)]
                if let Some(hook) = inner.spawn_hook.lock().unwrap_or_else(|e| e.into_inner()).clone() { hook(); }
                let result = Connection::start_shared(&inner.program, &inner.cwd, &inner.workspace, inner.review || review_turn, inner.children.clone(), Some(permit));
                if let Err(Ok(connection)) = sender.send(result) { connection.client.abandon(); }
            });
            tokio::select! {
                result = tokio::time::timeout_at(deadline, receiver) => match result {
                    Ok(Ok(result)) => result,
                    _ => Err(anyhow!("project directory is not responding")),
                },
                _ = stopping.wait_for(|stopped| *stopped) => Err(anyhow!("project directory is not responding")),
            }
        }).await
    }
    pub(in crate::agy) async fn check_workspace(&self) -> Result<()> {
        tracked(self.check_workspace_inner()).await
    }
    async fn check_workspace_inner(&self) -> Result<()> {
        let cwd = self.inner.cwd.clone();
        let dev = self.inner.workspace_dev;
        let ino = self.inner.workspace_ino;
        let mut stopping = self.inner.stopping.subscribe();
        #[cfg(test)]
        let hook = self
            .inner
            .check_hook
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let check = tokio::task::spawn_blocking(move || {
            #[cfg(test)]
            if let Some(hook) = hook {
                hook();
            }
            let workspace = super::super::local::Workspace::resolve(&cwd)
                .map_err(|_| anyhow!("workspace changed; restart the service"))?;
            if workspace.path != cwd || (workspace.dev, workspace.ino) != (dev, ino) {
                bail!("workspace changed; restart the service");
            }
            Ok(())
        });
        tokio::select! {
            result = tokio::time::timeout(Duration::from_secs(30), check) => match result {
                Ok(Ok(value)) => value,
                Ok(Err(_)) => Err(anyhow!("workspace changed; restart the service")),
                Err(_) => Err(anyhow!("project directory is not responding")),
            },
            _ = stopping.wait_for(|stopped| *stopped) => Err(anyhow!("project directory is not responding")),
        }
    }
}
