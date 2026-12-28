# Design

These documents describe the intended product. Where the code differs, the
[plans](../plans/) track the gap.

| Design                                                | Owns                                                            |
| ----------------------------------------------------- | --------------------------------------------------------------- |
| [Architecture](architecture.md)                       | Routing, request flow, and invariants                           |
| [Codex route](codex.md)                               | Translation, lanes, retries, and Codex errors                   |
| [Codex access program](codex-access-program.md)       | Explicit standard or Daybreak Blue selection for Messages       |
| [Codex alias version pin](codex-pin-version.md)       | One setting that pins the version the family aliases select     |
| [Codex service tiers](codex-service-tiers.md)         | Tier suffixes, per-model and global tier settings, precedence   |
| [Continuation](continuation.md)                       | When a Codex request may send only its new items                |
| [Security](security.md)                               | Trust boundaries, inbound rules, credentials, limits            |
| [Intercept mode](intercept.md)                        | TLS interception for the Claude Code API host                   |
| [Claude accounts](claude-accounts.md)                 | Named Claude Code login selection and profile lifecycle         |
| [Codex accounts](codex-accounts.md)                   | Named Codex homes, account selection, locks, commands           |
| [Codex account requests](codex-accounts-requests.md)  | Request binding, refresh, and model catalog of an account       |
| [Shared configuration](shared-claude-config.md)       | Shared Claude Code user configuration and MCP servers           |
| [Shared session data](shared-session-data.md)         | Automatic Claude Code session-data links and migration          |
| [Switch in place](switch-in-place.md)                 | Supervised session restart under another Claude profile         |
| [OpenAI API key](openai-api-key.md)                   | Codex credential sources, their order, and key storage          |
| [Monitor controls](monitor.md)                        | Dashboard input and terminal ownership                          |
| [TUI layout](tui-layout.md)                           | Bands, usage cards, chips, drawer, and collapse on both screens |
| [TUI text selection](tui-selection.md)                | Pane selection and OSC 52 clipboard requests on both screens    |
| [Monitor accounts](monitor-accounts.md)               | Claude profiles, account details, and actions in Usage          |
| [Monitor Codex accounts](monitor-codex-accounts.md)   | ChatGPT accounts in Usage, and Codex card                       |
| [Monitor account switcher](monitor-switcher.md)       | The `n` switcher and the header chips                           |
| [How a dashboard ends](dashboard-exit.md)             | Quit, signals, a closed terminal, and what `serve` waits for    |
| [Monitor notices](monitor-notices.md)                 | Limit notices and previous-profile session reminders            |
| [Live usage](live-usage.md)                           | Asking the providers for current plan usage                     |
| [Claude proxy reading](claude-proxy-reading.md)       | The proxy's numbers shown when a usage check fails              |
| [Claude quota message](claude-quota-message.md)       | The small message sent when the usage endpoint refuses a check  |
| [Claude quota hook](claude-quota-hook.md)             | The Claude Code hook that warns near a limit                    |
| [Claude usage command](claude-usage-command.md)       | The `/usage` fallback command, its cleanup, and its output      |
| [Release publishing](release.md)                      | GitHub Release and crates.io publishing gates                   |
| [Antigravity collaboration](antigravity.md)           | The Antigravity bridge, its MCP tools, and approvals            |
| [Antigravity compatibility](agy-compatibility.md)     | Quota notice classification and observed ACP behavior           |
| [Review release checks](agy-release-checks.md)        | Live checks before a release, and their results                 |
| [Antigravity bridge screen](agy-screen.md)            | What `duolane agy serve` shows and which keys act               |
| [Review worktree reads](agy-review-reads.md)          | Which reads of the repository's worktrees a review turn allows  |
| [Review read roots](agy-review-roots.md)              | Which folders a review turn may read, and how paths are checked |
| [Review workspace preflight](agy-review-preflight.md) | Which repository customizations block a review before it starts |
| [Waiting for an Antigravity task](agy-wait.md)        | `duolane agy wait` and the bridge version error                 |
| [Reporting the end of a task](agy-notify.md)          | `duolane agy notify`, its plugin hook, and the hook text        |
| [Claude Code plugin](claude-code-plugin.md)           | The `duolane` plugin, its install, and version checks           |
