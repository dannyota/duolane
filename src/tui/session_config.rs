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
            force_quit: config.force_quit,
        }
    }

    pub(super) fn attached(listen_url: String) -> Self {
        let setup_text = format!(
            "Attached to {listen_url}\nClosing this dashboard leaves the proxy running.\nConfigure providers and authentication in the proxy service."
        );
        Self {
            chat: None,
            local_accounts: false,
            listen_url,
            setup_text,
            shutdown: None,
            shutdown_complete: None,
            shutdown_signal: Default::default(),
            force_quit: Default::default(),
        }
    }

    pub(super) fn mock(port: u16, registry: &Registry) -> Self {
        Self {
            chat: None,
            local_accounts: false,
            listen_url: "mock://tui-demo".to_string(),
            setup_text: mock_setup_text(port, registry),
            shutdown: None,
            shutdown_complete: None,
            shutdown_signal: Default::default(),
            force_quit: Default::default(),
        }
    }
}
