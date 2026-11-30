use super::super::registry::{read_records, write_records_controlled};
use super::*;

struct Abandon(Arc<std::sync::atomic::AtomicBool>);
impl Drop for Abandon {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

impl Hub {
    pub(super) async fn start_connection(
        &self,
        deadline: tokio::time::Instant,
        permit: Arc<super::super::children::ProcessPermit>,
    ) -> Result<Connection> {
        tracked(async {
            let inner = self.inner.clone();
            let mut stopping = inner.stopping.subscribe();
            let (sender, receiver) = tokio::sync::oneshot::channel();
            tokio::task::spawn_blocking(move || {
                #[cfg(test)]
                if let Some(hook) = inner.spawn_hook.lock().unwrap_or_else(|e| e.into_inner()).clone() { hook(); }
                let result = Connection::start_shared(&inner.program, &inner.cwd, &inner.workspace, inner.review, inner.children.clone(), Some(permit));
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
    pub(super) async fn check_workspace(&self) -> Result<()> {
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
    pub(super) async fn load_records(&self) -> Result<()> {
        tracked(self.load_records_inner()).await
    }
    async fn load_records_inner(&self) -> Result<()> {
        self.inner
            .loaded
            .get_or_try_init(|| async {
                let dir = self.inner.state_dir.clone();
                let cwd = self.inner.cwd.clone();
                let mut stopping = self.inner.stopping.subscribe();
                let worker = tokio::task::spawn_blocking(move || read_records(&dir, &cwd));
                let records = tokio::select! {
                    result = tokio::time::timeout(Duration::from_secs(30), worker) => match result {
                        Ok(Ok(result)) => result?,
                        Ok(Err(_)) => bail!("cannot read sessions"),
                        Err(_) => bail!("project directory is not responding"),
                    },
                    _ = stopping.wait_for(|stopped| *stopped) => bail!("project directory is not responding"),
                };
                self.inner
                    .state
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .records = records;
                Ok::<(), anyhow::Error>(())
            })
            .await?;
        Ok(())
    }
    pub(super) async fn remember(&self, id: &str) -> Result<()> {
        tracked(self.remember_inner(id)).await
    }
    async fn remember_inner(&self, id: &str) -> Result<()> {
        let mut stopping = self.inner.stopping.subscribe();
        let guard = tokio::select! {
            result = tokio::time::timeout(Duration::from_secs(30), self.inner.registry_lock.clone().lock_owned()) => result.map_err(|_| anyhow!("project directory is not responding"))?,
            _ = stopping.wait_for(|stopped| *stopped) => bail!("project directory is not responding"),
        };
        let mut records = self
            .inner
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .records
            .clone();
        records.retain(|r| r != id);
        records.push_back(id.to_owned());
        while records.len() > RECORD_LIMIT {
            records.pop_front();
        }
        let dir = self.inner.state_dir.clone();
        let cwd = self.inner.cwd.clone();
        let output = records.clone();
        let mut stopping = self.inner.stopping.subscribe();
        let abandoned = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let _abandon = Abandon(abandoned.clone());
        let worker = tokio::task::spawn_blocking(move || {
            let result = write_records_controlled(&dir, &cwd, &output, &abandoned);
            (guard, result)
        });
        let _guard = tokio::select! {
            result = tokio::time::timeout(Duration::from_secs(30), worker) => match result {
                Ok(Ok((guard, result))) => { result?; guard },
                Ok(Err(_)) => bail!("cannot persist sessions"),
                Err(_) => bail!("project directory is not responding"),
            },
            _ = stopping.wait_for(|stopped| *stopped) => bail!("project directory is not responding"),
        };
        self.inner
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .records = records;
        Ok(())
    }
}
