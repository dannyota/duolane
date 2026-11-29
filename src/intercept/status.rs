use std::path::{Path, PathBuf};

use super::manifest;
use super::renewal::{self, Due};
use super::settings::{desktop_settings_path, differing};
use super::wrapper::Ready;

const SETUP: &str = "run `duolane intercept setup`";
const DESKTOP_SETUP: &str = "run `duolane intercept setup --desktop`";

struct Report {
    problems: usize,
}

impl Report {
    fn ok(&self, text: &str) {
        println!("ok       {text}");
    }

    fn note(&self, text: &str) {
        println!("note     {text}");
    }

    fn problem(&mut self, text: &str) {
        self.problems += 1;
        println!("problem  {text}");
    }
}

pub fn status() -> anyhow::Result<()> {
    let mut report = Report { problems: 0 };
    let ready = match Ready::load() {
        Ok(ready) => Some(ready),
        Err(error) => {
            report.problem(&format!("intercept files: {error:#}"));
            None
        }
    };
    if let Some(ready) = &ready {
        match ready.due {
            Due::Fine => report.ok("certificate: valid for at least 14 more days"),
            Due::Soon => report.note(&format!("certificate: {}", renewal::SOON)),
            Due::Expired => report.problem(&format!("certificate: {}", renewal::EXPIRED)),
        }
        match ready.check_listener() {
            Ok(()) => report.ok(&format!(
                "listener: 127.0.0.1:{} presents duolane's certificate",
                ready.install.port
            )),
            Err(error) => report.problem(&format!("listener: {error:#}")),
        }
    }
    let recorded = manifest::load(&super::intercept_dir())
        .ok()
        .flatten()
        .map(|manifest| manifest.settings_file);
    let desktop = desktop_app();
    let desktop_path = desktop_settings_path()?;
    match &recorded {
        Some(path) => check_settings(&mut report, ready.as_ref(), "settings", path, SETUP),
        None => report.note(&format!(
            "settings: no Claude Code settings file holds the intercept proxy; {SETUP} for background sessions"
        )),
    }
    match desktop {
        None => report.note("Claude Desktop: not found"),
        Some(app) => {
            report.ok(&format!(
                "Claude Desktop: {}{}",
                app.display(),
                bundled_versions()
            ));
            if recorded.as_deref() != Some(desktop_path.as_path()) {
                check_settings(
                    &mut report,
                    ready.as_ref(),
                    "Claude Desktop settings",
                    &desktop_path,
                    DESKTOP_SETUP,
                );
            } else {
                report.ok("Claude Desktop reads the same settings file");
            }
        }
    }
    match report.problems {
        0 => Ok(()),
        1 => anyhow::bail!("1 problem found"),
        count => anyhow::bail!("{count} problems found"),
    }
}

fn check_settings(
    report: &mut Report,
    ready: Option<&Ready>,
    label: &str,
    path: &Path,
    remedy: &str,
) {
    let Some(install) = ready.map(|ready| &ready.install) else {
        return report.problem(&format!(
            "{label}: {} cannot be checked without the intercept files",
            path.display()
        ));
    };
    match differing(path, install) {
        Ok(names) if names.is_empty() => report.ok(&format!(
            "{label}: {} routes Claude Code through the intercept proxy",
            path.display()
        )),
        Ok(names) => report.problem(&format!(
            "{label}: {} lacks or differs in {}; {remedy}",
            path.display(),
            names.join(", ")
        )),
        Err(error) => report.problem(&format!("{label}: {error:#}")),
    }
}

fn desktop_app() -> Option<PathBuf> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    let home = std::env::var_os("HOME").map(PathBuf::from);
    [
        Some(PathBuf::from("/Applications")),
        home.map(|home| home.join("Applications")),
    ]
    .into_iter()
    .flatten()
    .map(|dir| dir.join("Claude.app"))
    .find(|app| app.is_dir())
}

fn bundled_versions() -> String {
    let Some(home) = std::env::var_os("HOME") else {
        return String::new();
    };
    let dir = Path::new(&home).join("Library/Application Support/Claude/claude-code");
    let Ok(entries) = std::fs::read_dir(dir) else {
        return String::new();
    };
    let mut versions: Vec<String> = entries
        .filter_map(Result::ok)
        .filter(|entry| entry.path().is_dir())
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| {
            name.bytes()
                .all(|byte| byte.is_ascii_digit() || byte == b'.')
        })
        .collect();
    versions.sort_by_key(|version| {
        version
            .split('.')
            .map(|part| part.parse::<u64>().unwrap_or(0))
            .collect::<Vec<_>>()
    });
    if versions.is_empty() {
        String::new()
    } else {
        format!(", bundled Claude Code {}", versions.join(", "))
    }
}
