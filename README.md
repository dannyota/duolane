# duolane

[![CI](https://github.com/dannyota/duolane/actions/workflows/ci.yml/badge.svg)](https://github.com/dannyota/duolane/actions/workflows/ci.yml)
[![Crates.io](https://img.shields.io/crates/v/duolane)](https://crates.io/crates/duolane)
[![Release](https://img.shields.io/github/v/release/dannyota/duolane)](https://github.com/dannyota/duolane/releases)
[![License](https://img.shields.io/github/license/dannyota/duolane)](LICENSE)

Use Claude and Codex models in one Claude Code session. duolane runs locally,
chooses the backend from the requested model, and shows each request in a
terminal monitor with live plan usage cards. Claude Code and Codex CLI manage
their own sign-ins. The local monitor fetches Claude limits directly on
supported macOS and Linux logins, with a bounded Claude Code fallback when
needed.

This is an unofficial project, not affiliated with Anthropic or OpenAI. Run it
only on a machine you trust. Expect breaking changes before `1.0.0`.

## Install

```bash
cargo install duolane --locked
duolane --version
```

No Rust toolchain? Download a binary and its checksum from
[GitHub Releases](https://github.com/dannyota/duolane/releases). See [Getting
Started][start] for platforms and source builds.

## Quick start

Sign in to Claude Code and the Codex CLI first. In one terminal:

```bash
duolane codex auth status
duolane serve --intercept
```

In a second terminal, from your project:

```bash
duolane claude --model sol
```

Use `/model sol` for Codex or pick a Claude model to go back to Claude. The
`terra`, `sol`, `astra`, and `luna` aliases follow the latest supported model of
each family. Pin a full model ID when you need a specific version. Translated
ChatGPT requests select `standard` access explicitly. Use
[`codex.accessProgram`][configuration] to opt into advertised Daybreak Blue or
restore server-default selection; OpenAI still enforces access and hardware-key
requirements.

This launch keeps Claude Code using its first-party API hostname, so Remote
Control can stay on. The wrapper does not install a system CA or edit Claude
Code proxy settings. For gateway mode or background agents, see
[Connections][connections].

## Antigravity collaboration

With Antigravity CLI installed and signed in, run `duolane agy serve` once. It
needs no proxy and serves every project. Install the Claude Code plugin once
with `/plugin marketplace add dannyota/duolane` and
`/plugin install duolane@duolane`, choosing user scope; it adds the `agy` tools,
an Antigravity review skill, and a hook that wakes the session when a task it
started ends. It needs duolane 0.15.0 or later for the bridge too, and 0.25.0 or
later for the hook. Each Claude Code session then works with the Antigravity
sessions of its own project directory, and either Claude Code model can delegate
to the same session. Turns run without a deadline by default. The bridge TUI
shows Antigravity plan usage cards (collapsing to one line below 120 by 36);
press `u` or click a plan card body for full usage details, `r` or a card's
refresh button to refresh, `f` or a Tasks `All` / `Running` / `Failed` chip to
filter tasks, and `Esc` to clear the chip, clear a project filter, or return
from details. By default Antigravity acts without asking for permission. See the
[CLI guide][agy-cli] for session selection, permissions, and live output.
Requested effort automatically lowers to a supported level when needed; status
reports the applied level. Recognized quota notices fail the task.

## Gemini route (opt-in)

The Gemini route is off by default. Google's
[Antigravity FAQ](https://antigravity.google/docs/faq/) forbids using
Antigravity credentials outside the official runtime and repurposing it as a raw
model proxy; a violation may suspend your Antigravity access. Enable it only if
you accept that risk. Install Antigravity CLI, run `duolane gemini auth login`
(it runs `agy login` with file token storage), then set
`"gemini": {"enabled": true}` in `config.json` or `DUOLANE_GEMINI=1`.
`duolane serve` prints a warning while the route is on. Requests for `carbon`,
`neon`, `hydrogen`, `helium`, and their `claude-` aliases then route to Gemini 4
Carbon, Gemini 4 Neon, Gemini 4 Hydrogen, and Gemini Helium. The route borrows
the access token from the `agy` file login, renews it through
`agy usage --json`, and never reads the system keychain. See the
[Gemini route design](docs/design/gemini.md) for limits and unverified behavior.

## Everyday commands

| Command                                   | Purpose                                                       |
| ----------------------------------------- | ------------------------------------------------------------- |
| `duolane models`                          | Discover model IDs and aliases                                |
| `duolane monitor`                         | Attach a dashboard to the running proxy                       |
| `duolane agents setup`                    | Install opt-in Claude Code subagents for Codex families       |
| `duolane codex accounts list`             | Show each ChatGPT account and its login                       |
| `duolane codex accounts login <name>`     | Sign in to another ChatGPT account                            |
| `duolane codex accounts use <name>`       | Use this account for new Codex requests, without a restart    |
| `duolane codex accounts remove <name>`    | Sign out of a named ChatGPT account and delete it             |
| `duolane accounts list`                   | Show Claude profiles and which one is selected                |
| `duolane accounts use [name]`             | Pick which Claude login the next `duolane claude` uses        |
| `duolane accounts remove <name>`          | Sign out of a named Claude profile and delete it              |
| `duolane accounts switch [name]`          | Select another Claude login and resume the last session       |
| `! duolane accounts switch --here --next` | Inside a session that ran out, resume it under the next login |
| `duolane accounts quota-hook`             | Claude Code hook that warns a session near its plan limit     |
| `duolane --help`                          | Discover commands and options                                 |

To use a second ChatGPT account, run `duolane codex accounts login <name>`. In
the monitor of `duolane serve`, `u` shows how much of each account's limits is
used, and `n` switches the Claude or ChatGPT account. From the shell, switch
with `duolane codex accounts use <name>`. See [ChatGPT Accounts][chatgpt].

Overview starts with Claude, Codex, and Connections cards that collapse to one
line on smaller terminals, followed by Sessions, Active requests, Recent
requests with `All`, `Claude`, `Codex`, and `Errors` filter chips (`f`), and a
`Detail` drawer (`l`) on 120 by 36 or larger terminals. Click a plan card body
or press `u` for Usage, `Esc` to return, `r` to refresh plan sources, or a
card's refresh button to refresh that card. Drag visible text in monitor usage
cards, the `Detail` drawer, detail panels, and Usage panes, or Antigravity usage
cards and task panes, to select it; release requests a terminal clipboard copy
and `Esc` clears the selection. See [monitor controls][cli] for panes, controls,
and clipboard settings.

## Documentation

- [Getting Started][start]: installation, login, and the first request.
- [Connections][connections]: intercept, gateway, Remote Control, and cleanup.
- [CLI][cli]: model selection, agents, and command reference.
- [Claude Accounts][accounts]: several Claude logins, one transcript.
- [ChatGPT Accounts][chatgpt]: several ChatGPT logins, switched without a
  restart.
- [Configuration][configuration]: ports, Codex transport, and state paths.
- [Troubleshooting][troubleshooting]: common failures and safe recovery.

See [Contributing](CONTRIBUTING.md) for development and [Security](SECURITY.md)
to report issues privately. Architecture and decisions live in [docs/](docs/).

## Credits

Built on [`raine/claude-code-proxy`](https://github.com/raine/claude-code-proxy)
and
[`fcakyon/claude-code-with-codex`](https://github.com/fcakyon/claude-code-with-codex).
Licensed under [MIT](LICENSE).

[start]: https://github.com/dannyota/duolane/wiki/Getting-Started
[connections]: https://github.com/dannyota/duolane/wiki/Connections
[cli]: https://github.com/dannyota/duolane/wiki/CLI
[agy-cli]:
  https://github.com/dannyota/duolane/wiki/CLI#antigravity-collaboration
[accounts]: https://github.com/dannyota/duolane/wiki/Claude-Accounts
[chatgpt]: https://github.com/dannyota/duolane/wiki/ChatGPT-Accounts
[configuration]: https://github.com/dannyota/duolane/wiki/Configuration
[troubleshooting]: https://github.com/dannyota/duolane/wiki/Troubleshooting

### Codex API key

`duolane codex auth key set` reads a key from a hidden prompt or standard input
and verifies it before saving. Use `--no-verify` for offline setup. Stored keys
are supported on macOS and Linux; Windows uses `DUOLANE_OPENAI_API_KEY` only.
`duolane codex auth key remove` removes the stored key. The environment key wins
over a stored key.

A key alone does not enable API billing. Choose sources explicitly with
`duolane codex auth order api-key` or
`duolane codex auth order chatgpt api-key`. API use is billed at OpenAI API
rates. `duolane codex auth order --reset` restores the default ChatGPT order;
`DUOLANE_CODEX_AUTH_ORDER` overrides the saved order. Restart a running proxy
when credentials or order change.
