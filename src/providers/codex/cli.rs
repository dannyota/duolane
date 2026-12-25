use crate::codex_accounts::{self, Login};
use crate::provider::{AlreadyReported, CliHandlers};
use crate::text::terminal_text;

use super::auth::token_store::{CodexCliAuthStore, CodexTokenStore};

pub(crate) struct CodexCli;

impl CliHandlers for CodexCli {
    fn login(&self) -> Result<(), anyhow::Error> {
        Err(managed_by_codex())
    }

    fn device(&self) -> Result<(), anyhow::Error> {
        Err(managed_by_codex())
    }

    fn status(&self) -> Result<(), anyhow::Error> {
        let selected = codex_accounts::selected();
        if let Some(header) = &selected.header {
            println!("{header}");
        }
        let (auth, path, command) = match selected.login {
            Login::Failed(failure) => {
                println!("{}", terminal_text(&failure));
                super::cli_api_key::status()?;
                return Err(AlreadyReported.into());
            }
            Login::Named { name, path, auth } => (
                Ok(auth),
                Some(path),
                format!("duolane codex accounts login {name}"),
            ),
            Login::Path(path) => {
                let auth = match &path {
                    Some(path) => {
                        CodexTokenStore::new(CodexCliAuthStore::new(path.clone())).load_auth()
                    }
                    None => Ok(None),
                };
                (auth, path, "codex login".to_owned())
            }
        };
        let shown = path.map(|path| terminal_text(&path.to_string_lossy()));
        match &auth {
            Ok(Some(auth)) => {
                println!(
                    "Account: {}",
                    crate::account_store::clean(auth.account_id.as_deref().unwrap_or("(none)"))
                );
                let renews = !auth.refresh.is_empty();
                println!("{}", format_expiry(auth.expires, now_ms(), renews));
                println!("Storage: {} (Codex CLI)", shown.unwrap_or_default());
            }
            Ok(None) => match shown {
                Some(shown) => println!("No Codex credentials. Run `{command}` to create {shown}"),
                None => println!("No Codex credentials. Run `{command}`"),
            },
            Err(error) => println!("{}", terminal_text(&error.to_string())),
        }
        let key_usable = super::cli_api_key::status()?;
        match auth {
            Ok(Some(_)) => Ok(()),
            Ok(None) if key_usable => Ok(()),
            Ok(None) => anyhow::bail!("No usable Codex credentials"),
            Err(error) => Err(error),
        }
    }

    fn logout(&self) -> Result<(), anyhow::Error> {
        println!(
            "Codex credentials are managed by the Codex CLI; run `codex logout` to remove the login in {}",
            terminal_text(&codex_accounts::login_path().to_string_lossy())
        );
        if let Some(name) = codex_accounts::named_selection() {
            println!(
                "To sign out of the selected account and delete it, run duolane codex accounts remove {name}"
            );
        }
        Ok(())
    }
}

fn managed_by_codex() -> anyhow::Error {
    let named = codex_accounts::named_selection()
        .map(|name| format!("\nFor the selected account, run duolane codex accounts login {name}"))
        .unwrap_or_default();
    anyhow::anyhow!(
        "Codex auth is provided by the Codex CLI. Run `codex login` to create {}; this proxy reads it directly.{named}",
        terminal_text(&codex_accounts::login_path().to_string_lossy())
    )
}

pub(crate) static CODEX_CLI: CodexCli = CodexCli;

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn format_expiry(expires: u64, now: u64, renews: bool) -> String {
    let remaining = (i128::from(expires) - i128::from(now)).div_euclid(1000);
    let iso = time::OffsetDateTime::from_unix_timestamp_nanos(i128::from(expires) * 1_000_000)
        .ok()
        .and_then(|dt| {
            let fmt = time::format_description::parse_borrowed::<2>(
                "[year]-[month]-[day]T[hour]:[minute]:[second].[subsecond digits:3]Z",
            )
            .ok()?;
            dt.format(&fmt).ok()
        })
        .unwrap_or_else(|| "invalid".to_string());
    let when = match (expires <= now, renews) {
        (false, _) => format!("in {remaining}s"),
        (true, true) => "expired; refreshes on the next request".to_owned(),
        (true, false) => "expired".to_owned(),
    };
    format!("Expires: {iso} ({when})")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_expiry_with_future_expiry() {
        let output = format_expiry(4102444800000, 4102444790000, true);
        assert!(output == "Expires: 2100-01-01T00:00:00.000Z (in 10s)");
    }

    #[test]
    fn format_expiry_with_past_expiry() {
        let at = "Expires: 2000-01-01T00:00:00.000Z";
        let (expires, now) = (946684800000, 946684810000);
        let renewed = format_expiry(expires, now, true);
        assert!(renewed == format!("{at} (expired; refreshes on the next request)"));
        assert!(format_expiry(expires, now, false) == format!("{at} (expired)"));
    }
}
