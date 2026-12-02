use super::*;

impl UiSession {
    pub(super) fn local(config: MonitorUiConfig<'_>, monitor: MonitorHandle) -> Self {
        let chat = config
            .registry
            .codex_provider()
            .zip(config.registry.source_startup())
            .map(|(provider, startup)| accounts::ChatContext {
                runtime: config.runtime,
                provider: provider.clone(),
                sources: startup.sources().order().sources().to_vec(),
                monitor,
                #[cfg(test)]
                endpoint: None,
            });
        Self {
            chat,
            local_accounts: true,
            setup_text: setup_text(config.port, config.registry),
            listen_url: config.listen_url,
            shutdown: config.shutdown,
            shutdown_complete: config.shutdown_complete,
            shutdown_signal: config.shutdown_signal,
        }
    }
}
