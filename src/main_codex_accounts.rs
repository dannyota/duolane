use clap::Subcommand;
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
}

fn account_name(name: &str) -> Result<String, &'static str> {
    duolane::codex_accounts::valid_account(name)
        .then(|| name.to_owned())
        .ok_or("invalid account name")
}

pub(super) fn run(command: CodexAccountsCommand) -> anyhow::Result<()> {
    let result = match command {
        CodexAccountsCommand::List => duolane::codex_accounts::list(),
        CodexAccountsCommand::Use { name } => duolane::codex_accounts::select(&name),
    };
    if let Err(err) = result {
        eprintln!("{}", terminal_text(&format!("{err:#}")));
        std::process::exit(1);
    }
    Ok(())
}
