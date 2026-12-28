use std::ffi::OsString;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, ServerName};
use time::OffsetDateTime;

use crate::claude_accounts::{LaunchEnvironment, share_plugins};

use super::files::{self, CA_FILE, LEAF_FILE, PASSWORD_FILE};
use super::picker;
use super::renewal::{self, Due};
use super::{INTERCEPTED_HOST, INTERCEPTED_PORT, PROXY_USER, certs, proxy_names_listener};

pub(super) const HTTPS_PROXY: [&str; 2] = ["HTTPS_PROXY", "https_proxy"];
pub(super) const NO_PROXY: [&str; 2] = ["NO_PROXY", "no_proxy"];
pub(super) const CA_VARIABLE: &str = "NODE_EXTRA_CA_CERTS";
pub(super) const GZIP_VARIABLE: &str = "CLAUDE_CODE_GZIP_REQUEST_BODIES";
const FIRST_BYTE_VARIABLE: &str = "CLAUDE_STREAM_FIRST_BYTE_TIMEOUT_MS";
const IDLE_VARIABLE: &str = "CLAUDE_BYTE_STREAM_IDLE_TIMEOUT_MS";
pub(super) const BASE_URL_VARIABLE: &str = "ANTHROPIC_BASE_URL";
pub(super) const LOOPBACK_NO_PROXY: &str = "localhost,127.0.0.1,::1";
const IDLE_TIMEOUT_MS: &str = "300000";

const FIRST_BYTE_MARGIN_MS: u64 = 30_000;
const LISTENER_CHECK: Duration = Duration::from_secs(5);
const MAX_RESPONSE_HEAD: usize = 8 * 1024;
const START_FIRST: &str = "start `duolane serve --intercept` first";
const PASSWORD_SENT: &str =
    "the proxy password was sent to that process; run `duolane intercept cleanup` to replace it";

pub(super) struct Install {
    pub(super) password: String,
    pub(super) port: u16,
    pub(super) ca: PathBuf,
}

impl Install {
    pub(super) fn new(password: String) -> anyhow::Result<Self> {
        let ca = std::path::absolute(super::intercept_dir().join(CA_FILE))?;
        Ok(Self {
            password,
            port: super::port(),
            ca,
        })
    }

    pub(super) fn proxy_url(&self) -> String {
        self.profile_url(None, None)
    }

    pub(super) fn profile_url(&self, profile: Option<&str>, launch: Option<&str>) -> String {
        let mut user = match profile {
            Some(name) => format!("{PROXY_USER}.{name}"),
            None => PROXY_USER.to_string(),
        };
        if let Some(launch) = launch {
            user = format!("{user}+{launch}");
        }
        format!("http://{user}:{}@127.0.0.1:{}", self.password, self.port)
    }

    pub(super) fn fixed(&self) -> Vec<(&'static str, String)> {
        let url = self.proxy_url();
        vec![
            (HTTPS_PROXY[0], url.clone()),
            (HTTPS_PROXY[1], url),
            (CA_VARIABLE, self.ca.to_string_lossy().into_owned()),
            (GZIP_VARIABLE, "0".to_string()),
        ]
    }
}

pub(super) fn timeouts() -> [(&'static str, String); 2] {
    [
        (
            FIRST_BYTE_VARIABLE,
            (crate::config::codex_header_timeout_ms() + FIRST_BYTE_MARGIN_MS).to_string(),
        ),
        (IDLE_VARIABLE, IDLE_TIMEOUT_MS.to_string()),
    ]
}

pub(super) fn variable(name: &str) -> Option<String> {
    std::env::var_os(name)
        .map(|value| value.to_string_lossy().into_owned())
        .filter(|value| !value.trim().is_empty())
}

pub(super) fn same_file(value: &str, expected: &Path) -> bool {
    let value = Path::new(value);
    match (
        std::fs::canonicalize(value),
        std::fs::canonicalize(expected),
    ) {
        (Ok(value), Ok(expected)) => value == expected,
        _ => std::path::absolute(value).is_ok_and(|value| value == expected),
    }
}

pub fn run(arguments: Vec<OsString>, expected: Option<(&str, Option<&str>)>) -> anyhow::Result<()> {
    run_platform(arguments, expected)
}

pub(super) fn prepare_intercept() -> anyhow::Result<Install> {
    let dir = super::intercept_dir();
    let required = |name: &str| {
        files::read(&dir.join(name))?
            .ok_or_else(|| anyhow::anyhow!("{name} is missing in {}; {START_FIRST}", dir.display()))
    };
    let ca = required(CA_FILE)?;
    let leaf = required(LEAF_FILE)?;
    let password = String::from_utf8(required(PASSWORD_FILE)?)
        .map(|text| text.trim().to_string())
        .ok()
        .filter(|text| files::valid_password(text))
        .ok_or_else(|| anyhow::anyhow!("{PASSWORD_FILE} is not valid; {START_FIRST}"))?;
    let leaf = CertificateDer::from_pem_slice(&leaf)?;
    let authorities = certs::authorities(&ca);
    match renewal::due(&authorities, &leaf, OffsetDateTime::now_utc()) {
        Due::Expired => anyhow::bail!(renewal::EXPIRED),
        Due::Soon => eprintln!("warning: {}", renewal::SOON),
        Due::Fine => {}
    }
    let install = Install::new(password)?;
    check_environment(&install)?;
    check_listener(&install, &authorities, &leaf)?;
    Ok(install)
}

#[cfg(unix)]
pub(super) fn build_child_command(
    arguments: &[OsString],
    profile: Option<&crate::claude_accounts::Profile>,
    install: &Install,
    launch: Option<&str>,
    cwd: Option<&Path>,
    environment: &LaunchEnvironment,
) -> Command {
    let mut command = child_command(
        arguments,
        profile,
        install,
        super::settings::MANAGED_SETTINGS.map(Path::new),
        launch,
        environment,
    );
    if let Some(cwd) = cwd {
        command.current_dir(cwd);
    }
    command
}

fn child_command(
    arguments: &[OsString],
    profile: Option<&crate::claude_accounts::Profile>,
    install: &Install,
    managed: Option<&Path>,
    launch: Option<&str>,
    environment: &LaunchEnvironment,
) -> Command {
    let mut command = Command::new("claude");
    command
        .args(picker::arguments(arguments, profile, managed))
        .args(arguments)
        .env_remove(BASE_URL_VARIABLE)
        .env_remove("DUOLANE_OPENAI_API_KEY")
        .env_remove(crate::account_store::HANDOFF)
        .envs(child_variables(
            install,
            &environment.extra_no_proxy,
            profile.is_some(),
        ));
    if let Some(plugins) = &environment.plugins_dir {
        share_plugins(&mut command, plugins);
    }
    match launch {
        Some(launch) => {
            command.env(super::launch::VARIABLE, launch);
        }
        None => {
            command.env_remove(super::launch::VARIABLE);
        }
    }
    let name = profile.and_then(|profile| {
        command.env("CLAUDE_CONFIG_DIR", profile.path());
        profile
            .name()
            .filter(|name| crate::claude_accounts::valid_profile_tag(name))
    });
    let url = install.profile_url(name, launch);
    for name in HTTPS_PROXY {
        command.env(name, &url);
    }
    command
}

fn child_variables(
    install: &Install,
    extra_no_proxy: &[String],
    merge_both_cases: bool,
) -> Vec<(&'static str, String)> {
    let mut variables = install.fixed();
    let (upper, lower) = super::settings_env::merge_no_proxy_values(
        variable(NO_PROXY[0]).as_deref(),
        variable(NO_PROXY[1]).as_deref(),
        extra_no_proxy,
        merge_both_cases,
    );
    variables.push((NO_PROXY[0], upper));
    variables.push((NO_PROXY[1], lower));
    variables.extend(
        timeouts()
            .into_iter()
            .filter(|(name, _)| variable(name).is_none()),
    );
    variables
}

fn check_environment(install: &Install) -> anyhow::Result<()> {
    for name in super::PROXY_VARIABLES {
        if variable(name).is_some_and(|value| !proxy_names_listener(&value, install.port)) {
            anyhow::bail!(
                "refusing to start: {name} names another proxy; unset it or point it at the intercept listener"
            );
        }
    }
    if variable(CA_VARIABLE).is_some_and(|value| !same_file(&value, &install.ca)) {
        anyhow::bail!(
            "refusing to start: {CA_VARIABLE} names another file than {}",
            install.ca.display()
        );
    }
    for name in NO_PROXY {
        if variable(name).is_some_and(|value| bypasses_intercept(&value)) {
            anyhow::bail!(
                "refusing to start: {name} would send {INTERCEPTED_HOST} around the intercept proxy"
            );
        }
    }
    Ok(())
}

pub(super) fn bypasses_intercept(no_proxy: &str) -> bool {
    no_proxy
        .split(|character: char| character == ',' || character.is_whitespace())
        .filter(|entry| !entry.is_empty())
        .any(|entry| {
            let entry = entry.to_ascii_lowercase();
            if entry == "*" {
                return true;
            }
            let host = entry
                .rsplit_once(':')
                .filter(|(_, port)| port.bytes().all(|byte| byte.is_ascii_digit()))
                .map_or(entry.as_str(), |(host, _)| host);
            let host = host.trim_start_matches('*').trim_start_matches('.');
            !host.is_empty()
                && (host == INTERCEPTED_HOST
                    || INTERCEPTED_HOST
                        .strip_suffix(host)
                        .is_some_and(|prefix| prefix.ends_with('.')))
        })
}

fn check_listener(
    install: &Install,
    authorities: &[CertificateDer<'static>],
    leaf: &CertificateDer<'static>,
) -> anyhow::Result<()> {
    let deadline = Instant::now() + LISTENER_CHECK;
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, install.port));
    let mut roots = rustls::RootCertStore::empty();
    for authority in authorities {
        roots.add(authority.clone())?;
    }
    let mut config = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()?
    .with_root_certificates(roots)
    .with_no_client_auth();
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    let name = ServerName::try_from(INTERCEPTED_HOST)?;
    let mut tls = rustls::ClientConnection::new(Arc::new(config), name)?;
    let down = || anyhow::anyhow!("the intercept listener on {address} is down; {START_FIRST}");
    let remaining = remaining(deadline).ok_or_else(down)?;
    let mut stream = TcpStream::connect_timeout(&address, remaining).map_err(|_| down())?;
    let credentials = STANDARD.encode(format!("{PROXY_USER}:{}", install.password));
    let target = format!("{INTERCEPTED_HOST}:{INTERCEPTED_PORT}");
    let head = format!(
        "CONNECT {target} HTTP/1.1\r\nHost: {target}\r\nProxy-Authorization: Basic {credentials}\r\n\r\n"
    );
    exchange(&mut stream, &mut tls, head.as_bytes(), deadline, leaf)
        .map_err(|reason| anyhow::anyhow!("the listener on {address} {reason}; {PASSWORD_SENT}"))
}

fn exchange(
    stream: &mut TcpStream,
    tls: &mut rustls::ClientConnection,
    head: &[u8],
    deadline: Instant,
    leaf: &CertificateDer<'static>,
) -> Result<(), String> {
    let unanswered = || "did not answer CONNECT".to_string();
    arm(stream, deadline)
        .and_then(|()| stream.write_all(head))
        .map_err(|_| unanswered())?;
    match read_status(stream, deadline).ok_or_else(unanswered)? {
        200 => {}
        407 => {
            return Err(
                "refused the proxy password; restart `duolane serve --intercept`".to_string(),
            );
        }
        status => return Err(format!("answered CONNECT with {status}")),
    }
    let other =
        || "presented another certificate than duolane's; check what holds that port".to_string();
    while tls.is_handshaking() {
        if let Err(error) = arm(stream, deadline).and_then(|()| tls.complete_io(stream)) {
            let rejected = error
                .get_ref()
                .and_then(|inner| inner.downcast_ref::<rustls::Error>())
                .is_some_and(|inner| matches!(inner, rustls::Error::InvalidCertificate(_)));
            return Err(if rejected {
                other()
            } else {
                "did not finish the TLS handshake".to_string()
            });
        }
    }
    let presented = tls.peer_certificates().and_then(|chain| chain.first());
    if presented != Some(leaf) {
        return Err(other());
    }
    Ok(())
}

fn remaining(deadline: Instant) -> Option<Duration> {
    deadline
        .checked_duration_since(Instant::now())
        .filter(|left| !left.is_zero())
}

fn arm(stream: &TcpStream, deadline: Instant) -> std::io::Result<()> {
    let left = remaining(deadline).ok_or(std::io::ErrorKind::TimedOut)?;
    stream.set_read_timeout(Some(left))?;
    stream.set_write_timeout(Some(left))
}

fn read_status(stream: &mut TcpStream, deadline: Instant) -> Option<u16> {
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        if head.len() >= MAX_RESPONSE_HEAD {
            return None;
        }
        arm(stream, deadline).ok()?;
        if stream.read(&mut byte).ok()? == 0 {
            return None;
        }
        head.push(byte[0]);
    }
    std::str::from_utf8(&head)
        .ok()?
        .split(' ')
        .nth(1)?
        .parse()
        .ok()
}

#[cfg(unix)]
fn run_platform(
    arguments: Vec<OsString>,
    expected: Option<(&str, Option<&str>)>,
) -> anyhow::Result<()> {
    let original_cwd = std::env::current_dir()
        .and_then(|dir| dir.canonicalize())
        .ok();
    let classified = super::classify::classify(&arguments);
    let terminal = super::terminal::Terminal::save();
    let explicit_config_dir =
        std::env::var_os("CLAUDE_CONFIG_DIR").is_some_and(|value| !value.is_empty());
    if let Some(reason) = super::classify::should_report_notice(
        terminal.is_interactive_stdio(),
        explicit_config_dir,
        &classified,
    ) {
        eprintln!("note: switching in place disabled: {reason}");
    }
    let want_switch =
        terminal.is_interactive_stdio() && !explicit_config_dir && classified.switchable();
    let install = prepare_intercept()?;
    let check_cwd = match &original_cwd {
        Some(dir) => dir.clone(),
        None => std::env::current_dir()?,
    };
    super::settings_env::check_non_user_settings(&check_cwd, &arguments)?;
    let (profile, default_lock, environment) =
        crate::claude_accounts::prepare_launch(expected, install.port)?;
    if let Some(profile) = &profile {
        profile.recheck()?;
    }
    let user_check = if let Some(profile) = &profile {
        match profile.settings()? {
            Some(bytes) => super::settings_env::check_effective_user_settings_bytes(
                &bytes,
                &profile.path().join("settings.json").display().to_string(),
                install.port,
                &install.password,
                false,
            )?,
            None => super::settings_env::EffectiveUserCheck {
                disables_switching: false,
                cleanup_note: None,
            },
        }
    } else {
        let user_path = super::settings::settings_path()?;
        super::settings_env::check_effective_user_settings_file(
            &user_path,
            install.port,
            &install.password,
            explicit_config_dir,
        )?
    };
    if let Some(note) = &user_check.cleanup_note {
        eprintln!("{note}");
    }
    let want_switch = want_switch && !user_check.disables_switching;
    let name = profile
        .as_ref()
        .and_then(|profile| profile.name())
        .unwrap_or("default")
        .to_owned();
    let (registration, launch_id) = if want_switch {
        let id = super::launch::new_id();
        match super::launch::Registration::create(&id, &name) {
            Ok(registration) => (Some(registration), Some(id)),
            Err(error) => {
                eprintln!("note: switching in place is unavailable: {error:#}");
                (None, None)
            }
        }
    } else {
        (None, None)
    };
    let command = build_child_command(
        &arguments,
        profile.as_ref(),
        &install,
        launch_id.as_deref(),
        None,
        &environment,
    );
    drop(profile);
    drop(default_lock);
    super::supervisor::run(
        classified,
        (command, name),
        registration,
        launch_id,
        terminal,
        original_cwd,
    )
}

#[cfg(not(unix))]
fn run_platform(
    arguments: Vec<OsString>,
    expected: Option<(&str, Option<&str>)>,
) -> anyhow::Result<()> {
    let explicit_config_dir =
        std::env::var_os("CLAUDE_CONFIG_DIR").is_some_and(|value| !value.is_empty());
    let install = prepare_intercept()?;
    let cwd = std::env::current_dir()?;
    super::settings_env::check_non_user_settings(&cwd, &arguments)?;
    let (profile, default_lock, environment) =
        crate::claude_accounts::prepare_launch(expected, install.port)?;
    let user_path = super::settings::settings_path()?;
    let user_check = super::settings_env::check_effective_user_settings_file(
        &user_path,
        install.port,
        &install.password,
        explicit_config_dir,
    )?;
    if let Some(note) = &user_check.cleanup_note {
        eprintln!("{note}");
    }
    let mut command = child_command(
        &arguments,
        profile.as_ref(),
        &install,
        super::settings::MANAGED_SETTINGS.map(Path::new),
        None,
        &environment,
    );
    drop(profile);
    drop(default_lock);
    let mut child = command.spawn().map_err(launch_error)?;
    let status = child.wait()?;
    std::process::exit(status.code().unwrap_or(1))
}

#[cfg(all(test, unix))]
mod account_tests {
    use super::*;
    use crate::claude_accounts::PLUGINS_VARIABLE;

    #[test]
    fn intercept_child_removes_openai_key_and_unswitchable_launch_env() {
        let install = Install {
            password: "toy".into(),
            port: 1234,
            ca: PathBuf::new(),
        };
        let command = child_command(&[], None, &install, None, None, &Default::default());
        assert!(
            command
                .get_envs()
                .any(|(key, value)| key == "DUOLANE_OPENAI_API_KEY" && value.is_none())
        );
        assert!(
            command
                .get_envs()
                .any(|(key, value)| key == super::super::launch::VARIABLE && value.is_none())
        );
        let proxy = command
            .get_envs()
            .filter(|(key, _)| *key == "HTTPS_PROXY")
            .last()
            .and_then(|(_, value)| value)
            .unwrap()
            .to_string_lossy();
        assert_eq!(proxy, "http://duolane:toy@127.0.0.1:1234");
    }

    #[test]
    fn a_launched_session_does_not_inherit_the_handoff_mark() {
        let install = Install {
            password: "toy".into(),
            port: 1234,
            ca: PathBuf::from("ca"),
        };
        let command = child_command(&[], None, &install, None, None, &Default::default());
        assert!(
            command
                .get_envs()
                .any(|(name, value)| name == "DUOLANE_HANDOFF" && value.is_none())
        );
    }

    #[test]
    fn intercept_child_keeps_arguments_and_sets_only_child_profile() {
        assert!(
            Command::new(std::env::current_exe().unwrap())
                .env_clear()
                .stdin(std::process::Stdio::null())
                .args([
                    "--exact",
                    "--ignored",
                    "intercept::wrapper::account_tests::intercept_child_profile_probe",
                ])
                .status()
                .unwrap()
                .success()
        );
    }

    #[test]
    #[ignore]
    fn intercept_child_profile_probe() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().unwrap();
        let named = root.path().join("backup");
        std::fs::create_dir(&named).unwrap();
        std::fs::set_permissions(&named, std::fs::Permissions::from_mode(0o700)).unwrap();
        unsafe { std::env::set_var("CLAUDE_CONFIG_DIR", root.path()) }
        let profile = crate::claude_accounts::Profile::test_profile(&named);
        let install = Install {
            password: "toy".into(),
            port: 1234,
            ca: root.path().join("ca"),
        };
        let args = vec![OsString::from("--resume"), OsString::from("fixture")];
        let managed = root.path().join("managed.json");
        let command = child_command(
            &args,
            Some(&profile),
            &install,
            Some(&managed),
            Some("0123456789abcdef0123456789abcdef"),
            &Default::default(),
        );
        let actual: Vec<_> = command.get_args().collect();
        assert_eq!(
            &actual[actual.len() - args.len()..],
            args.iter().map(|arg| arg.as_os_str()).collect::<Vec<_>>()
        );
        assert!(
            command
                .get_envs()
                .any(|(key, value)| key == "CLAUDE_CONFIG_DIR" && value == Some(named.as_os_str()))
        );
        let proxy = |command: &Command| -> Vec<String> {
            HTTPS_PROXY
                .iter()
                .filter_map(|name| {
                    command
                        .get_envs()
                        .filter(|(key, _)| key == name)
                        .last()
                        .and_then(|(_, value)| value)
                        .map(|value| value.to_string_lossy().into_owned())
                })
                .collect()
        };
        assert_eq!(
            proxy(&command),
            ["http://duolane.backup+0123456789abcdef0123456789abcdef:toy@127.0.0.1:1234"; 2]
        );
        let unmanaged = child_command(
            &args,
            None,
            &install,
            Some(&managed),
            Some("0123456789abcdef0123456789abcdef"),
            &Default::default(),
        );
        assert_eq!(
            proxy(&unmanaged),
            ["http://duolane+0123456789abcdef0123456789abcdef:toy@127.0.0.1:1234"; 2]
        );
        assert!(
            !unmanaged
                .get_envs()
                .any(|(key, _)| key == "CLAUDE_CONFIG_DIR")
        );
        let unswitchable = child_command(
            &args,
            Some(&profile),
            &install,
            Some(&managed),
            None,
            &Default::default(),
        );
        assert_eq!(
            proxy(&unswitchable),
            ["http://duolane.backup:toy@127.0.0.1:1234"; 2]
        );
        assert!(
            unswitchable
                .get_envs()
                .any(|(key, value)| key == super::super::launch::VARIABLE && value.is_none())
        );
        let environment = LaunchEnvironment {
            plugins_dir: Some(root.path().join("plugins")),
            ..Default::default()
        };
        let plugins = |inherited: &str, environment: &LaunchEnvironment| {
            unsafe { std::env::set_var(PLUGINS_VARIABLE, inherited) }
            child_command(&[], Some(&profile), &install, None, None, environment)
                .get_envs()
                .find(|(key, _)| *key == PLUGINS_VARIABLE)
                .and_then(|(_, value)| value.map(PathBuf::from))
        };
        assert_eq!(plugins("", &environment), environment.plugins_dir);
        assert_eq!(plugins("chosen", &environment), None);
        assert_eq!(plugins("", &Default::default()), None);
    }
}

pub(super) fn launch_error(error: std::io::Error) -> anyhow::Error {
    if error.kind() == std::io::ErrorKind::NotFound {
        anyhow::anyhow!("claude is not on PATH; install Claude Code or add it to PATH")
    } else {
        anyhow::anyhow!("cannot start claude: {error}")
    }
}
