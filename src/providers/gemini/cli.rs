use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus};
use std::time::Duration;

use anyhow::{Context, Result, bail};

use crate::provider::AlreadyReported;

const LOGIN_COMMAND: &str = "duolane gemini auth login";

fn program() -> Result<PathBuf> {
    #[cfg(unix)]
    {
        crate::agy::find_program()
            .context("agy executable not found in PATH; install Antigravity CLI")
    }
    #[cfg(not(unix))]
    {
        Ok(PathBuf::from("agy"))
    }
}

fn command(program: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(program);
    command.env("AGY_CLI_FORCE_FILE_TOKEN_STORAGE", "true");
    command.args(args);
    command
}

fn run(args: &[&str]) -> Result<ExitStatus> {
    let program = program()?;
    command(&program, args)
        .status()
        .with_context(|| format!("could not start agy {}", args.join(" ")))
}

pub(super) fn login(no_browser: bool) -> Result<()> {
    let status = if no_browser {
        run(&["login", "--no-browser"])?
    } else {
        run(&["login"])?
    };
    if !status.success() {
        bail!("agy login failed");
    }
    match super::auth::load_login() {
        Ok(Some(login)) if login.expires_within(Duration::ZERO) => {
            bail!("agy login finished, but the login file is expired; retry `{LOGIN_COMMAND}`")
        }
        Ok(Some(_)) => {
            println!("Gemini login: present (Antigravity CLI file store)");
            Ok(())
        }
        Ok(None) => bail!(
            "agy login finished, but no login file was written in ~/.gemini/antigravity-cli/; update agy and retry `{LOGIN_COMMAND}`"
        ),
        Err(_) => bail!(
            "agy login finished, but the login file could not be read; check its ownership and permissions"
        ),
    }
}

pub(super) fn status() -> Result<()> {
    match super::auth::load_login() {
        Ok(Some(_)) => {
            println!("Gemini login: present (Antigravity CLI file store)");
            if let Ok(path) = super::auth::login_file_path() {
                println!("Storage: {}", path.display());
            }
            Ok(())
        }
        Ok(None) => {
            println!("Gemini login: missing (run `{LOGIN_COMMAND}`)");
            Err(AlreadyReported.into())
        }
        Err(_) => {
            println!("Gemini login: unreadable (check the Antigravity CLI login file)");
            Err(AlreadyReported.into())
        }
    }
}

pub(super) fn logout() -> Result<()> {
    let status = run(&["logout"])?;
    if !status.success() {
        bail!("agy logout failed");
    }
    match super::auth::load_login() {
        Ok(None) => {
            println!("Gemini login: removed (Antigravity CLI file store)");
            Ok(())
        }
        Ok(Some(_)) => bail!("agy logout finished, but a login file is still present"),
        Err(_) => bail!("agy logout finished, but the login file could not be read"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;
    use std::os::unix::fs::PermissionsExt;

    fn env_value<'a>(command: &'a Command, key: &str) -> Option<&'a OsStr> {
        command
            .get_envs()
            .find_map(|(name, value)| (name == OsStr::new(key)).then_some(value).flatten())
    }

    #[test]
    fn login_commands_force_file_storage_and_keep_the_browser_choice() {
        let browser = command(Path::new("/bin/agy"), &["login"]);
        assert_eq!(
            env_value(&browser, "AGY_CLI_FORCE_FILE_TOKEN_STORAGE"),
            Some(OsStr::new("true"))
        );
        assert_eq!(env_value(&browser, "GEMINI_FORCE_FILE_STORAGE"), None);
        let args: Vec<_> = browser.get_args().collect();
        assert_eq!(args, [OsStr::new("login")]);
        let headless = command(Path::new("/bin/agy"), &["login", "--no-browser"]);
        let args: Vec<_> = headless.get_args().collect();
        assert_eq!(args, [OsStr::new("login"), OsStr::new("--no-browser")]);
    }

    #[test]
    fn login_and_logout_report_the_antigravity_cli_result() {
        let root = tempfile::tempdir().unwrap();
        std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let bin = root.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        let script = bin.join("agy");
        std::fs::write(
            &script,
            r##"#!/bin/sh
set -eu
if [ "${AGY_CLI_FORCE_FILE_TOKEN_STORAGE:-}" != "true" ]; then exit 11; fi
if [ -n "${GEMINI_FORCE_FILE_STORAGE:-}" ]; then exit 12; fi
case "${1:-}" in
  login)
    mkdir -p "$HOME/.gemini/antigravity-cli"
    chmod 700 "$HOME/.gemini" "$HOME/.gemini/antigravity-cli"
    printf '{"token":{"access_token":"toy-token","expiry":"2099-01-01T00:00:00Z"}}' > "$HOME/.gemini/antigravity-cli/antigravity-oauth-token"
    chmod 600 "$HOME/.gemini/antigravity-cli/antigravity-oauth-token"
    ;;
  logout)
    rm -f "$HOME/.gemini/antigravity-cli/antigravity-oauth-token"
    ;;
  *) exit 13 ;;
esac
"##,
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();
        let path = std::env::join_paths([bin.as_path(), Path::new("/usr/bin"), Path::new("/bin")])
            .unwrap();
        let output = Command::new(std::env::current_exe().unwrap())
            .env_clear()
            .env("HOME", root.path())
            .env("TMPDIR", root.path())
            .env("PATH", path)
            .env("TEST_MARKER", root.path().join("probe-ran"))
            .args([
                "--exact",
                "--ignored",
                "providers::gemini::cli::tests::login_probe",
            ])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "status: {}\nstdout: {}\nstderr: {}",
            output.status,
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            root.path().join("probe-ran").exists(),
            "stdout: {}\nstderr: {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[test]
    #[ignore]
    fn login_probe() {
        let marker = std::env::var_os("TEST_MARKER").unwrap();
        std::fs::write(marker, b"ok").unwrap();
        super::login(false).unwrap();
        assert!(
            crate::providers::gemini::auth::load_login()
                .unwrap()
                .is_some()
        );
        super::logout().unwrap();
        assert!(
            crate::providers::gemini::auth::load_login()
                .unwrap()
                .is_none()
        );
    }
}
