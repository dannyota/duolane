use clap::Subcommand;
use duolane::codex_accounts::Confirmed;
use duolane::text::terminal_text;

#[derive(Debug, Subcommand)]
pub(super) enum CodexAccountsCommand {
    #[command(about = "Show each ChatGPT account and its login")]
    List,
    #[command(about = "Choose the account Codex requests use")]
    Use {
        #[arg(value_name = "NAME", value_parser = account_name)]
        name: String,
    },
    #[command(about = "Sign in to a named ChatGPT account")]
    Login {
        #[arg(value_name = "NAME", value_parser = account_name)]
        name: String,
        #[arg(
            long,
            hide = true,
            value_name = "IDENTITY",
            requires = "expect_login",
            conflicts_with = "expect_absent"
        )]
        expect: Option<String>,
        #[arg(long, hide = true, value_name = "DIGEST", requires = "expect")]
        expect_login: Option<String>,
        #[arg(long, hide = true)]
        expect_absent: bool,
    },
    #[command(about = "Sign out of a named ChatGPT account and delete it")]
    Remove {
        #[arg(value_name = "NAME", value_parser = account_name)]
        name: String,
        #[arg(long, help = "Skip the confirmation")]
        yes: bool,
        #[arg(long, hide = true, value_name = "IDENTITY", requires = "expect_login")]
        expect: Option<String>,
        #[arg(long, hide = true, value_name = "DIGEST", requires = "expect")]
        expect_login: Option<String>,
    },
}

fn account_name(name: &str) -> Result<String, &'static str> {
    duolane::codex_accounts::valid_account(name)
        .then(|| name.to_owned())
        .ok_or(
            "invalid account name: use 1 to 32 of a-z, 0-9, - and _, starting with a letter or digit",
        )
}

pub(super) fn run(command: CodexAccountsCommand) -> anyhow::Result<()> {
    let result = match command {
        CodexAccountsCommand::List => duolane::codex_accounts::list(),
        CodexAccountsCommand::Use { name } => duolane::codex_accounts::select(&name),
        CodexAccountsCommand::Login {
            name,
            expect,
            expect_login,
            expect_absent,
        } => duolane::codex_accounts::login(
            &name,
            Confirmed::from_args(expect, expect_login).as_ref(),
            expect_absent,
        ),
        CodexAccountsCommand::Remove {
            name,
            yes,
            expect,
            expect_login,
        } => {
            let expected = Confirmed::from_args(expect, expect_login);
            let monitored = expected.is_some();
            duolane::codex_accounts::remove(&name, yes, expected).map(|skipped| {
                if skipped && monitored {
                    std::process::exit(duolane::codex_accounts::SIGN_OUT_SKIPPED);
                }
            })
        }
    };
    if let Err(err) = result {
        eprintln!("{}", terminal_text(&format!("{err:#}")));
        std::process::exit(1);
    }
    Ok(())
}
