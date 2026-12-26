use anyhow::Result;
use clap::Subcommand;
use duolane::claude_accounts::Confirmed;

#[derive(Debug, Subcommand)]
pub(super) enum AccountsCommand {
    #[command(about = "Sign in to default or a named Claude profile")]
    Login {
        #[arg(value_name = "NAME")]
        name: Option<String>,
        #[arg(
            long,
            hide = true,
            requires = "expect_login",
            conflicts_with = "expect_absent"
        )]
        expect: Option<String>,
        #[arg(long, hide = true, requires = "expect")]
        expect_login: Option<String>,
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
        #[arg(
            long,
            conflicts_with_all = ["expect", "args"],
            help = "Restart the current duolane claude session under the profile and resume it"
        )]
        here: bool,
        #[arg(long, hide = true)]
        expect: Option<String>,
        #[arg(last = true, value_name = "CLAUDE_ARGS")]
        args: Vec<std::ffi::OsString>,
    },
    #[command(about = "Show each profile's account, plan, and login")]
    List,
    #[command(about = "Warn a duolane claude session near its plan limit, as a Claude Code hook")]
    QuotaHook,
    #[command(about = "Sign out of a named Claude profile and delete it")]
    Remove {
        #[arg(value_name = "NAME")]
        name: String,
        #[arg(long, help = "Skip the confirmation prompt")]
        yes: bool,
        #[arg(long, hide = true, requires = "expect_login")]
        expect: Option<String>,
        #[arg(long, hide = true, requires = "expect")]
        expect_login: Option<String>,
    },
}

pub(super) fn run(command: AccountsCommand) -> Result<()> {
    match command {
        AccountsCommand::Login {
            name,
            expect,
            expect_login,
            expect_absent,
        } => {
            let expected = Confirmed::from_args(expect, expect_login);
            let name = duolane::claude_accounts::login(name, expected, expect_absent)?;
            duolane::claude_accounts::announce(&name)
        }
        AccountsCommand::Use { name } => duolane::claude_accounts::select(name),
        AccountsCommand::Switch {
            name,
            next,
            here: true,
            ..
        } => duolane::claude_accounts::switch_here(name, next),
        AccountsCommand::Switch {
            name,
            next,
            args,
            expect,
            here: false,
        } => duolane::claude_accounts::switch(name, next, args, expect),
        AccountsCommand::List => duolane::claude_accounts::list(),
        AccountsCommand::QuotaHook => duolane::claude_accounts::quota_hook(),
        AccountsCommand::Remove {
            name,
            yes,
            expect,
            expect_login,
        } => {
            let expected = Confirmed::from_args(expect, expect_login);
            duolane::claude_accounts::remove(name, yes, expected)
        }
    }
}
