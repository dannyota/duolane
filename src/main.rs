#[cfg(test)]
#[path = "../tests/support/hermetic.rs"]
mod hermetic;

use anyhow::Result;
use clap::{ArgAction, Parser, Subcommand};
use duolane::{
    config,
    inbound_auth::{InboundPolicy, PLAIN_HTTP_WARNING, PROXY_KEY_HEADER},
    intercept::InterceptListener,
    logging,
    monitor::MonitorHandle,
    paths,
    registry::{ANTHROPIC_STYLE_ALIASES, Registry},
    server::{self, ServerConfig},
    text::terminal_text,
    traffic::{TRAFFIC_CAPTURE_WARNING, traffic_capture_enabled},
    tui::{self, MonitorExit, MonitorUiConfig},
};
use std::io::IsTerminal;

const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, Parser)]
#[command(
    name = "duolane",
    version = VERSION,
    about = "Anthropic-compatible proxy for Claude Code provider backends",
    disable_version_flag = true
)]
struct Cli {
    #[arg(long = "version", short = 'v', action = ArgAction::SetTrue)]
    version_flag: bool,

    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Debug, Subcommand)]
enum Commands {
    #[command(about = "Print version information")]
    Version,
    #[command(about = "Start the proxy server and monitor")]
    Serve {
        #[arg(long)]
        port: Option<u16>,
        #[arg(long = "no-monitor", action = ArgAction::SetTrue)]
        no_monitor: bool,
        #[arg(
            long,
            action = ArgAction::SetTrue,
            help = "Also open the intercept proxy listener"
        )]
        intercept: bool,
    },
    #[command(about = "Attach a read-only dashboard to a running proxy")]
    Monitor {
        #[arg(long)]
        url: Option<reqwest::Url>,
    },
    #[command(about = "Open the monitor TUI with mock data and no proxy server")]
    #[command(hide = true)]
    Demo,
    #[command(about = "List supported provider models")]
    Models,
    #[command(about = "Manage Codex authentication")]
    Codex {
        #[command(subcommand)]
        command: ProviderGroup,
    },
    #[command(
        about = "Start Claude Code through the intercept proxy",
        disable_help_flag = true
    )]
    Claude {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<std::ffi::OsString>,
    },
    #[command(about = "Manage Claude Code accounts")]
    Accounts {
        #[command(subcommand)]
        command: AccountsCommand,
    },
    #[command(about = "Manage Claude Code agents for Codex families")]
    Agents {
        #[command(subcommand)]
        command: AgentsCommand,
    },
    #[command(about = "Set up, renew, or remove intercept mode for Claude Code")]
    Intercept {
        #[command(subcommand)]
        command: InterceptCommand,
    },
}

#[derive(Debug, Subcommand)]
enum AccountsCommand {
    #[command(about = "Sign in to a named Claude profile")]
    Login {
        #[arg(value_name = "NAME")]
        name: Option<String>,
        #[arg(long, hide = true, conflicts_with = "expect_absent")]
        expect: Option<String>,
        #[arg(long, hide = true)]
        expect_absent: bool,
    },
    #[command(about = "Choose the profile for the next duolane claude launch")]
    Use {
        #[arg(value_name = "NAME")]
        name: Option<String>,
    },
    #[command(about = "Select another profile and resume the latest session under it")]
    Switch {
        #[arg(value_name = "NAME", conflicts_with = "next")]
        name: Option<String>,
        #[arg(long, help = "Pick the next profile with a different account")]
        next: bool,
        #[arg(long, hide = true)]
        expect: Option<String>,
        #[arg(last = true, value_name = "CLAUDE_ARGS")]
        args: Vec<std::ffi::OsString>,
    },
    #[command(about = "Show each profile's account, plan, and login")]
    List,
    #[command(about = "Sign out of a named Claude profile and delete it")]
    Remove {
        #[arg(value_name = "NAME")]
        name: String,
        #[arg(long, help = "Skip the confirmation prompt")]
        yes: bool,
        #[arg(long, hide = true)]
        expect: Option<String>,
    },
}

#[derive(Debug, Subcommand)]
enum AgentsCommand {
    Setup {
        #[arg(long)]
        force: bool,
    },
    Remove,
}

#[derive(Debug, Subcommand)]
enum InterceptCommand {
    #[command(about = "Write the intercept proxy settings to the Claude Code user settings")]
    Setup {
        #[arg(long, help = "Write them to the settings file Claude Desktop reads")]
        desktop: bool,
    },
    #[command(about = "Check the intercept files, listener, settings, and Claude Desktop")]
    Status,
    #[command(about = "Remove the intercept proxy settings and files")]
    Cleanup,
    #[command(about = "Replace the intercept certificate while the intercept proxy is stopped")]
    Renew,
}

#[derive(Debug, Subcommand)]
enum ProviderGroup {
    Auth {
        #[command(subcommand)]
        command: CodexAuthCommand,
    },
}

#[derive(Debug, Subcommand)]
enum CodexAuthCommand {
    Login,
    Device,
    Status,
    Logout,
    #[command(subcommand)]
    Key(duolane::providers::codex::cli_api_key::KeyCommand),
    Order {
        #[arg(value_enum, conflicts_with = "reset")]
        sources: Vec<duolane::providers::codex::cli_api_key::AuthSource>,
        #[arg(long)]
        reset: bool,
    },
}

fn main() -> Result<()> {
    let mut raw = std::env::args_os().skip(1);
    if raw.next().is_some_and(|command| command == "claude") {
        return duolane::intercept::run_claude(raw.collect(), None);
    }
    let args: Vec<_> = std::env::args_os().collect();
    let sensitive = args
        .windows(3)
        .any(|args| args[0] == "codex" && args[1] == "auth" && args[2] == "key");
    let cli = if sensitive {
        match Cli::try_parse_from(args) {
            Ok(cli) => cli,
            Err(error)
                if matches!(
                    error.kind(),
                    clap::error::ErrorKind::DisplayHelp | clap::error::ErrorKind::DisplayVersion
                ) =>
            {
                error.exit()
            }
            Err(_) => {
                eprintln!("Invalid key command. Use `duolane codex auth key --help` for syntax.");
                std::process::exit(2);
            }
        }
    } else {
        Cli::parse_from(args)
    };

    if cli.version_flag {
        println!("duolane {}", VERSION);
        return Ok(());
    }

    let commands = cli.command.unwrap_or(Commands::Serve {
        port: None,
        no_monitor: false,
        intercept: false,
    });

    match commands {
        Commands::Version => {
            println!("duolane {}", VERSION);
            Ok(())
        }
        Commands::Serve {
            port,
            no_monitor,
            intercept,
        } => {
            let bind_address = config::bind_address();
            let effective_port = port.unwrap_or_else(config::port);
            let intercept_port =
                (intercept || duolane::intercept::enabled()).then(duolane::intercept::port);
            if let Some(port) = intercept_port {
                duolane::intercept::check_proxy_environment(port)?;
                duolane::intercept::raise_open_file_limit();
            }
            let ip = bind_address.parse::<std::net::IpAddr>().map_err(|err| {
                anyhow::anyhow!("invalid proxy bind address {bind_address:?}: {err}")
            })?;
            let exposed = !InboundPolicy::from_config(ip)?.is_loopback();
            if exposed {
                eprintln!("{PLAIN_HTTP_WARNING}");
            }
            if traffic_capture_enabled() {
                eprintln!("{TRAFFIC_CAPTURE_WARNING}");
            }
            duolane::upstream_url::check_upstream_urls()?;
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()?;
            let registry = std::sync::Arc::new(
                runtime.block_on(Registry::for_serve(config::alias_provider()))?,
            );
            if let Some(startup) = registry.source_startup() {
                if startup
                    .sources()
                    .order()
                    .sources()
                    .contains(&duolane::config::codex_auth::AuthSource::ChatGpt)
                    && registry
                        .provider("codex")
                        .is_some_and(|provider| provider.missing_login_hint().is_some())
                {
                    eprintln!("ChatGPT login is unavailable. Run `codex login`.");
                }
                for warning in startup.warnings() {
                    use duolane::providers::codex::source_startup::StartupWarning;
                    eprintln!(
                        "{}",
                        match warning {
                            StartupWarning::ApiKeyInactive =>
                                "OpenAI API key is not selected by the Codex auth order.",
                            StartupWarning::ApiKeyUnavailable =>
                                "OpenAI API key is unavailable for the Codex auth order.",
                        }
                    );
                }
            }
            match select_serve_mode(std::io::stdout().is_terminal(), no_monitor) {
                ServeMode::Plain => {
                    print_server_banner(&bind_address, effective_port, intercept_port, &registry);
                    runtime
                        .block_on(run_service(
                            ServerConfig {
                                bind_address,
                                port: effective_port,
                                monitor: Some(MonitorHandle::default()),
                                intercept_port,
                            },
                            registry.clone(),
                        ))
                        .map_err(|err| anyhow::anyhow!(err))
                }
                ServeMode::Monitor => {
                    let _stderr_guard = logging::suppress_stderr();
                    let monitor = MonitorHandle::default();
                    let (shutdown_tx, shutdown_rx) = tokio::sync::oneshot::channel();
                    let (shutdown_complete_tx, shutdown_complete_rx) = std::sync::mpsc::channel();
                    let listener = runtime
                        .block_on(server::bind_proxy_listener(&bind_address, effective_port))?;
                    let intercept = intercept_port
                        .map(|port| runtime.block_on(InterceptListener::bind(port)))
                        .transpose()?;
                    let local_addr = listener.local_addr()?;
                    let mut monitor_listen_url = String::new();
                    for notice in intercept.iter().flat_map(InterceptListener::notices) {
                        monitor_listen_url.push_str(&format!("{notice}  "));
                    }
                    monitor_listen_url
                        .push_str(&listen_url(&local_addr.ip().to_string(), local_addr.port()));
                    if let Some(intercept) = &intercept {
                        let address = intercept.local_addr()?;
                        monitor_listen_url.push_str(&format!("  intercept proxy {address}"));
                    }
                    if exposed {
                        monitor_listen_url.push_str("  plain HTTP: use an encrypted path");
                    }
                    if traffic_capture_enabled() {
                        monitor_listen_url
                            .push_str("  traffic capture on: stores conversation content");
                    }
                    let shutdown_signal =
                        std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
                    let signal_flag = shutdown_signal.clone();
                    let mut signals = {
                        let _guard = runtime.enter();
                        ServiceShutdownSignals::new()?
                    };
                    let signal_task = runtime.spawn(async move {
                        if signals.recv().await.is_ok() {
                            signal_flag.store(true, std::sync::atomic::Ordering::Release);
                        }
                    });
                    let server_monitor = monitor.clone();
                    let server_registry = registry.clone();
                    let server_task = runtime.spawn(async move {
                        let result = server::serve_listeners_with_registry(
                            listener,
                            intercept,
                            Some(server_monitor),
                            server_registry,
                            async move {
                                let _ = shutdown_rx.await;
                            },
                        )
                        .await;
                        let _ = shutdown_complete_tx.send(());
                        result
                    });
                    let ui_result = tui::run_monitor(
                        monitor,
                        MonitorUiConfig {
                            listen_url: monitor_listen_url,
                            port: effective_port,
                            registry: &registry,
                            shutdown: Some(shutdown_tx),
                            shutdown_complete: Some(shutdown_complete_rx),
                            shutdown_signal,
                        },
                    );
                    signal_task.abort();
                    if matches!(&ui_result, Ok(MonitorExit::ForceQuit)) {
                        server_task.abort();
                        let _ = runtime.block_on(server_task);
                        std::process::exit(130);
                    }
                    let server_result = runtime.block_on(server_task)?;
                    ui_result?;
                    server_result.map_err(|err| anyhow::anyhow!(err))
                }
            }
        }
        Commands::Demo => {
            let registry = Registry::with_default_alias();
            tui::run_mock_monitor(config::port(), &registry)
        }
        Commands::Monitor { url } => {
            let url = url.unwrap_or_else(|| {
                format!("http://127.0.0.1:{}", config::port())
                    .parse()
                    .expect("local proxy URL")
            });
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()?;
            let mut headers = reqwest::header::HeaderMap::new();
            if let Some(token) = config::auth_token().filter(|_| token_may_travel(&url)) {
                let mut value = reqwest::header::HeaderValue::from_str(&token)?;
                value.set_sensitive(true);
                headers.insert(PROXY_KEY_HEADER, value);
            }
            let client = duolane::tls::client_builder()
                .default_headers(headers)
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(std::time::Duration::from_secs(2))
                .build()?;
            let monitor = runtime
                .block_on(duolane::monitor::remote::RemoteMonitor::connect(
                    client,
                    url.clone(),
                ))
                .map_err(|err| anyhow::anyhow!(terminal_text(&format!("{err:#}"))))?;
            tui::run_attached_monitor(|| monitor.snapshot(), url.to_string())?;
            Ok(())
        }
        Commands::Models => {
            print_models(&Registry::with_default_alias());
            Ok(())
        }
        Commands::Codex { command } => run_provider_cli("codex", command),
        Commands::Accounts { command } => match command {
            AccountsCommand::Login {
                name,
                expect,
                expect_absent,
            } => {
                let name = duolane::claude_accounts::login(name, expect, expect_absent)?;
                duolane::claude_accounts::announce(&name)
            }
            AccountsCommand::Use { name } => duolane::claude_accounts::select(name),
            AccountsCommand::Switch {
                name,
                next,
                args,
                expect,
            } => duolane::claude_accounts::switch(name, next, args, expect),
            AccountsCommand::List => duolane::claude_accounts::list(),
            AccountsCommand::Remove { name, yes, expect } => {
                duolane::claude_accounts::remove(name, yes, expect)
            }
        },
        Commands::Claude { args } => duolane::intercept::run_claude(args, None),
        Commands::Agents { command } => match command {
            AgentsCommand::Setup { force } => duolane::agents::setup(force),
            AgentsCommand::Remove => duolane::agents::remove(),
        },
        Commands::Intercept { command } => match command {
            InterceptCommand::Setup { desktop } => duolane::intercept::setup(desktop),
            InterceptCommand::Status => duolane::intercept::status(),
            InterceptCommand::Cleanup => duolane::intercept::cleanup(),
            InterceptCommand::Renew => duolane::intercept::renew(),
        },
    }
}

async fn run_service(config: ServerConfig, registry: std::sync::Arc<Registry>) -> Result<()> {
    let mut signals = ServiceShutdownSignals::new()?;
    let (shutdown, stopped) = tokio::sync::oneshot::channel();
    let server = server::serve_with_registry(config, registry, async {
        let _ = stopped.await;
    });
    tokio::pin!(server);
    tokio::select! {
        result = &mut server => result,
        signal = signals.recv() => {
            signal?;
            let _ = shutdown.send(());
            tokio::select! {
                result = &mut server => result,
                signal = signals.recv() => {
                    signal?;
                    std::process::exit(130);
                }
            }
        }
    }
}

#[cfg(unix)]
fn shutdown_signal_kinds() -> [tokio::signal::unix::SignalKind; 3] {
    [
        tokio::signal::unix::SignalKind::interrupt(),
        tokio::signal::unix::SignalKind::terminate(),
        tokio::signal::unix::SignalKind::hangup(),
    ]
}

#[cfg(unix)]
struct ServiceShutdownSignals {
    interrupt: tokio::signal::unix::Signal,
    terminate: tokio::signal::unix::Signal,
    hangup: tokio::signal::unix::Signal,
}

#[cfg(unix)]
impl ServiceShutdownSignals {
    fn new() -> std::io::Result<Self> {
        let [interrupt, terminate, hangup] = shutdown_signal_kinds();
        Ok(Self {
            interrupt: tokio::signal::unix::signal(interrupt)?,
            terminate: tokio::signal::unix::signal(terminate)?,
            hangup: tokio::signal::unix::signal(hangup)?,
        })
    }

    async fn recv(&mut self) -> std::io::Result<()> {
        tokio::select! {
            _ = self.interrupt.recv() => Ok(()),
            _ = self.terminate.recv() => Ok(()),
            _ = self.hangup.recv() => Ok(()),
        }
    }
}

#[cfg(windows)]
struct ServiceShutdownSignals {
    ctrl_c: tokio::signal::windows::CtrlC,
}

#[cfg(windows)]
impl ServiceShutdownSignals {
    fn new() -> std::io::Result<Self> {
        Ok(Self {
            ctrl_c: tokio::signal::windows::ctrl_c()?,
        })
    }

    async fn recv(&mut self) -> std::io::Result<()> {
        let _ = self.ctrl_c.recv().await;
        Ok(())
    }
}

#[cfg(not(any(unix, windows)))]
struct ServiceShutdownSignals;

#[cfg(not(any(unix, windows)))]
impl ServiceShutdownSignals {
    fn new() -> std::io::Result<Self> {
        Ok(Self)
    }

    async fn recv(&mut self) -> std::io::Result<()> {
        tokio::signal::ctrl_c().await
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ServeMode {
    Monitor,
    Plain,
}

fn select_serve_mode(stdout_is_tty: bool, no_monitor: bool) -> ServeMode {
    if stdout_is_tty && !no_monitor {
        ServeMode::Monitor
    } else {
        ServeMode::Plain
    }
}

fn run_provider_cli(name: &str, command: ProviderGroup) -> Result<()> {
    let registry = Registry::with_default_alias();
    let provider = registry
        .provider(name)
        .ok_or_else(|| anyhow::anyhow!("unknown provider: {name}"))?;
    let handlers = provider.cli();
    match command {
        ProviderGroup::Auth { command } => match command {
            CodexAuthCommand::Login => {
                if let Err(err) = handlers.login() {
                    eprintln!("{err}");
                    std::process::exit(2);
                }
                Ok(())
            }
            CodexAuthCommand::Device => {
                if let Err(err) = handlers.device() {
                    eprintln!("{err}");
                    std::process::exit(2);
                }
                Ok(())
            }
            CodexAuthCommand::Status => {
                if let Err(err) = handlers.status() {
                    println!("{}", terminal_text(&err.to_string()));
                    std::process::exit(1);
                }
                Ok(())
            }
            CodexAuthCommand::Key(command) => duolane::providers::codex::cli_api_key::run(
                duolane::providers::codex::cli_api_key::CodexApiAuthCommand::Key(command),
            ),
            CodexAuthCommand::Order { sources, reset } => {
                duolane::providers::codex::cli_api_key::run(
                    duolane::providers::codex::cli_api_key::CodexApiAuthCommand::Order {
                        sources,
                        reset,
                    },
                )
            }
            CodexAuthCommand::Logout => {
                handlers.logout()?;
                Ok(())
            }
        },
    }
}

fn print_models(registry: &Registry) {
    let provider = "codex";
    use duolane::config::codex_auth::AuthSource;
    let order = duolane::config::codex_auth::load_order(
        &paths::config_dir(),
        std::env::var_os("DUOLANE_CODEX_AUTH_ORDER").as_deref(),
    );
    let chatgpt = order
        .as_ref()
        .map_or(true, |order| order.sources().contains(&AuthSource::ChatGpt));
    let api_key = order
        .as_ref()
        .is_ok_and(|order| order.sources().contains(&AuthSource::ApiKey));
    if chatgpt {
        if let Some(hint) = registry.signed_out().get(provider) {
            println!("{provider}: not signed in, {hint}");
        } else if let Some(models) = registry.grouped_models().get(provider) {
            println!("{provider}: {}", terminal_text(&models.join(", ")));
        }
    }
    if api_key {
        println!(
            "codex (api key): models come from your OpenAI account; a running proxy lists them at /v1/models"
        );
    }
}

fn token_may_travel(url: &reqwest::Url) -> bool {
    url.scheme() == "https"
        || match url.host() {
            Some(url::Host::Domain(host)) => host.eq_ignore_ascii_case("localhost"),
            Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
            Some(url::Host::Ipv6(ip)) => ip.to_canonical().is_loopback(),
            None => false,
        }
}

fn listen_url(bind_address: &str, port: u16) -> String {
    match bind_address.parse::<std::net::IpAddr>() {
        Ok(ip) => format!("http://{}", std::net::SocketAddr::new(ip, port)),
        Err(_) => format!("http://{bind_address}:{port}"),
    }
}

fn print_server_banner(
    bind_address: &str,
    port: u16,
    intercept_port: Option<u16>,
    registry: &Registry,
) {
    println!("duolane listening on {}", listen_url(bind_address, port));
    if let Some(intercept_port) = intercept_port {
        println!(
            "Intercept proxy on {}",
            listen_url("127.0.0.1", intercept_port)
        );
        println!("Intercept CA: {}", duolane::intercept::ca_path().display());
    }
    println!("Logs: {}", paths::log_file().display());
    let cfg = paths::config_dir();
    if cfg.exists() {
        println!("Config: {}", cfg.display());
    }
    if registry.source_startup().is_none_or(|startup| {
        startup
            .sources()
            .order()
            .sources()
            .contains(&duolane::config::codex_auth::AuthSource::ChatGpt)
    }) {
        print_models(registry);
    }
    println!();
    println!("Configure Claude Code:");
    println!("  export ANTHROPIC_BASE_URL=\"http://localhost:{port}\"");
    println!("  # Leave ANTHROPIC_AUTH_TOKEN and ANTHROPIC_API_KEY unset: Claude Code");
    println!("  # forwards your Claude subscription login for claude-* models, and any");
    println!("  # token set here overrides it and breaks the Claude route (401).");
    println!("  export ANTHROPIC_DEFAULT_OPUS_MODEL=\"claude-opus-5-5\"   # opus slot -> Claude");
    println!(
        "  export ANTHROPIC_DEFAULT_SONNET_MODEL=\"gpt-6.1-terra\"  # sonnet slot -> a backend above"
    );
    println!(
        "  export ANTHROPIC_DEFAULT_HAIKU_MODEL=\"claude-haiku-5-5\"  # small model -> Claude"
    );
}

#[allow(dead_code)]
fn alias_names() -> usize {
    ANTHROPIC_STYLE_ALIASES.len()
}

#[cfg(test)]
#[path = "main_tests.rs"]
mod tests;
