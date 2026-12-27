# ADR 0006: Share user configuration across Claude profiles

Status: accepted 2026-12-05 by the owner.

## Context

Named Claude profiles relocate configuration as well as login state. A switch
can therefore lose the owner's settings, instructions, agents, skills, plugins,
and MCP servers. The owner wants one user configuration with separate logins
(2026-12-04): one person uses this laptop, and other users run duolane on their
own laptops. This fits the
[single-user threat model](../design/security.md#trust-boundaries).

The required set is `settings.json`, `CLAUDE.md`, `agents/`, `skills/`,
`commands/`, `plugins/`, and user-scope `mcpServers`. The owner prefers links
for configuration and a launch-time copy for MCP. Native file replacement and
account-synced directories require narrower sharing methods.

### Verified upstream behavior

Checked against first-party documentation on 2026-12-04:

| Fact                                                                                                                      | Source                                                                                                                                                                                                                   |
| ------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| `CLAUDE_CONFIG_DIR` moves settings, session history, and plugins from `~/.claude`                                         | [Environment variables](https://code.claude.com/docs/en/env-vars#variables)                                                                                                                                              |
| `.claude.json` moves from `~/.claude.json` to `<config dir>/.claude.json`                                                 | [Directory reference](https://code.claude.com/docs/en/claude-directory)                                                                                                                                                  |
| `settings.json` holds user settings; `.claude.json` also holds account details, project trust, and global UI preferences  | [Settings files](https://code.claude.com/docs/en/settings#settings-files-and-who-they-affect)                                                                                                                            |
| User MCP definitions are top-level `mcpServers`; local definitions are under `projects`; project scope uses `.mcp.json`   | [MCP scopes](https://code.claude.com/docs/en/mcp#mcp-installation-scopes)                                                                                                                                                |
| User instructions, rules, agents, skills, and commands live under the configuration directory                             | [Memory](https://code.claude.com/docs/en/memory#user-level-rules), [subagents](https://code.claude.com/docs/en/sub-agents#choose-the-subagent-scope), [skills](https://code.claude.com/docs/en/skills#where-skills-live) |
| Keybindings, themes, output styles, and workflows also have user paths                                                    | [File reference](https://code.claude.com/docs/en/claude-directory#file-reference)                                                                                                                                        |
| Claude Code downloads skills into `skills/synced/` and may overwrite or remove them                                       | [Synced skills](https://code.claude.com/docs/en/skills#how-synced-skills-behave)                                                                                                                                         |
| Plugins mix installed code and records with persistent runtime data and account-synced content                            | [Plugin disk layout](https://code.claude.com/docs/en/plugins/loading#find-plugins-on-disk), [plugin sync](https://code.claude.com/docs/en/plugins/loading#synced-plugins)                                                |
| Native marketplace commands declare sources in user settings; startup fetches declared marketplaces and enabled plugins   | [Plugin loading](https://code.claude.com/docs/en/plugins/loading#check-which-stage-a-plugin-reached)                                                                                                                     |
| Sensitive plugin options use secure storage                                                                               | [Plugin configuration](https://code.claude.com/docs/en/plugins/components#ask-the-user-for-configuration-values)                                                                                                         |
| macOS uses Keychain with a `0600` `.credentials.json` fallback; Linux uses that file; both are scoped by config directory | [Credential management](https://code.claude.com/docs/en/authentication#credential-management)                                                                                                                            |
| Keyless Console sign-ins use Anthropic profiles outside this directory and are not isolated by it                         | [Multiple accounts](https://code.claude.com/docs/en/authentication#log-in-with-multiple-accounts)                                                                                                                        |
| In ordinary terminal sessions, settings `env` values overwrite inherited shell variables; higher settings scopes win      | [Environment precedence](https://code.claude.com/docs/en/env-vars#precedence), [settings env](https://code.claude.com/docs/en/settings-reference#how-env-values-interact-with-your-shell)                                |

### Local evidence

Only entry names, modes, ownership, and JSON key names were inspected. No
Keychain item, credential file, or `oauthAccount` contents were inspected.

- The default directory is `0755`; `settings.json` and `CLAUDE.md` are `0644`.
  `agents/`, `skills/`, `plugins/`, and `local-marketplace/` exist, and
  `statusline.sh` is executable. Existing profiles have their own configuration
  copies. Two observed profile roots are `0700`; another is `0755`.
- Default and profile `skills/` contain `synced/` and `.trash/`. Their plugin
  roots also contain `data/`, `synced/`, and `store/`.
- Both inspected `.claude.json` files have `oauthAccount`,
  `hasCompletedOnboarding`, `lastOnboardingVersion`, `projects`, `machineID`,
  `userID`, and account cache key names. Only the default has `mcpServers`.
- The owner's `settings.json` has no `env` key at inspection time. Intercept
  setup can add one later, so absence does not remove the precedence risk.

A hermetic check on Claude Code 2.1.336 used a disposable home and config dir,
toy files, no inherited credentials, and `--bare` to skip Keychain reads.
`claude --bare plugin marketplace add <local-toy-marketplace> --scope user`
updated the target of a `settings.json` symlink and preserved the link. The
command did not edit `CLAUDE.md`. A separate temporary-file rename over each
link replaced both links. The temporary tree was deleted. One successful native
writer does not establish that every settings or instruction writer preserves
links.

## Decision

Keep the default configuration authoritative. Use directory links for authored
content and launch-time copies for files and the user MCP map. The
[shared configuration design](../design/shared-claude-config.md) owns the exact
items, additions and reasons, migration, source path checks, copy behavior, and
proxy env sanitization. [Security](../design/security.md#credentials) owns the
private-state boundary and [limits](../design/security.md#limits).

Keep a real `skills/` container and link its authored entries. Point every named
profile at the default plugin folder with Claude Code's own
`CLAUDE_CODE_PLUGIN_CACHE_DIR`, and leave the files inside to Claude Code.
Linking plugin code instead could collide with its fetch and install work. Copy
file configuration rather than depend on every native writer preserving a file
link.

Use one explicit migration confirmation during ordinary launch. A supervised
switch requires a target with no migration conflicts. Keep backups and copied
file ownership metadata inside the profile so profile removal cleans them up.

Copy only changed desired content and keep a hash of each published copy. Warn
and back up a profile edit before refreshing it. Accept a missing profile
`.claude.json`. Use the duolane preparation lock without claiming it locks
native writers. The owner closes target profile sessions before preparation; a
running native writer can race or undo the copy. The next launch reapplies the
authoritative MCP map. No content snapshot, write-back, or native-lock adapter
is needed.

## Consequences

- Switching profiles keeps one source for authored configuration. Global file
  and MCP edits belong in the default source; profile copies are refreshed on
  launch, so temporary profile edits do not become a second authority.
- Account-synced capabilities and account policy can still differ by profile.
- Plugins, their data, and their updates are common to all profiles. Sessions of
  several profiles write one plugin folder, as several sessions of the default
  profile already do. A sign-in to a plugin's MCP server stays per profile.
- Settings checks protect wrapper routing, usage attribution, and switch
  identity. Named launches validate source proxy values before sanitizing the
  copy; valid saved setup values allow a default launch with switching in place
  disabled.
- Native concurrent writes remain possible if the owner leaves a target session
  running. Atomic publication prevents partial files, not lost updates between
  independent writers.
- Configuration directory separation does not guarantee subscription billing.
  Shared authentication helpers and managed policy retain Claude Code's own
  precedence; the existing `/status` guidance still applies.

## Unverified behavior

- Other native file writers were not tested. File copies avoid relying on their
  handling of symlinks.
- Whether a settings `env` value for the plugin folder applies before Claude
  Code reads its plugins was not checked.
- Project trust's account keying and undocumented account/cache fields remain
  unknown. The security boundary keeps that state private without interpreting
  it. The shared `plugins/store/` held only display state of built-in plugins
  when checked; its complete contents are undocumented.
- macOS Keychain key derivation, path aliases, and Linux behavior were checked
  from documentation only, without a live credential experiment.

## Alternatives rejected

- Link the whole config directory or `.claude.json`: it joins account state.
- Link file configuration: a replacement writer can turn a link into a local
  copy; supporting one writer does not establish the contract for every writer.
- Link whole `skills/` and `plugins/`: account sync can change shared content.
- Let each profile install its own plugins from the copied declarations:
  profiles ended up with different plugins, down to 1 of 15.
- Copy MCP sign-ins between profiles: a server that
  [rotates refresh tokens](https://developer.atlassian.com/cloud/oauth/getting-started/refresh-tokens/)
  can reject every copy but the last one refreshed.
- Merge native plugin JSON or add native lock compatibility: both introduce
  undocumented contracts without preventing a running writer's stale update.
- Copy account files with a credential denylist: new account fields could cross
  profiles. The MCP map is an exact allowlist.
- Copy with `claude mcp remove`: that command can delete OAuth state
  ([MCP](https://code.claude.com/docs/en/mcp)).

## History

- 2026-12-04: proposed after the owner requested one local configuration with
  separate logins.
- 2026-12-04: review removed native locks, plugin JSON merges, and migration
  journals; the symlink experiment led to file copies. The owner confirmed:
  owner-installed skills and plugins are shared, account-synced ones stay per
  profile; `settings.json` and `CLAUDE.md` are copied rather than linked, so
  edits made in a profile session are backed up and overwritten at the next
  launch.
- 2026-12-04: further review removed plugin code links, scoped routing checks to
  top-level settings `env`, and added copy hashes, executable modes, and stale
  link removal.
- 2026-12-05: accepted by the owner.
- 2026-12-27: the owner chose one plugin folder for all profiles by default. A
  disposable profile without it listed none of the 15 installed plugins on
  Claude Code 2.1.358, and all 15 without errors when pointed at a copy of the
  folder. A session with a real login loaded all 15 from the shared folder,
  wrote `store/` there, and kept account-synced plugins in the profile.
