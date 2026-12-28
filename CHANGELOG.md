# Changelog

## Unreleased

### Changed

- When Anthropic refuses the usage check of a Claude account, `r` and a refresh
  button send one Haiku message of about 650 tokens with that account and show
  the limits from its answer. The message opens the account's five hour window
  if none is open. Opening Usage and automatic checks never send it. It needs
  `duolane serve --intercept` and Claude model names that go to Claude.

### Fixed

- A usage check that Anthropic refuses for a few seconds only is asked again
  once instead of failing.
- An account whose organization blocks Claude Code reads `access disabled` after
  `r`, also while the usage check itself is refused, instead of `limited` from
  old numbers.
- `duolane agy serve` keeps working after an Antigravity CLI upgrade removes the
  version it started with. A missing `agy` is reported as
  `agy executable not found in PATH` instead of `agy request failed`.

## 0.29.0

### Added

- The `duolane agy serve` dashboard has an `All projects` row that removes a
  project filter and shows everything running. A filter also ends when its
  project closes.

### Changed

- Every named Claude profile uses the default plugin folder,
  `~/.claude/plugins`, so all profiles have the same plugins without downloading
  them again. Set `CLAUDE_CODE_PLUGIN_CACHE_DIR` to use another folder. Signing
  in to a plugin's MCP server, such as Atlassian, is still needed once per
  profile. Plugin data a profile saved earlier stays unused in its own
  `plugins/`.

### Fixed

- A Claude account whose usage check fails shows the numbers the proxy last saw,
  marked `proxy <age>`, instead of `unknown · not available`. When Anthropic
  refuses the check itself, the reason reads `check throttled` and automatic
  checks wait as asked. `r` always checks again.

## 0.28.0

### Added

- Several ChatGPT accounts. `duolane codex accounts login <name>` signs in to
  another account in its own Codex home, `use <name>` selects the account for
  the next Codex request without a restart, `list` shows each account's email
  and login state, and `remove <name>` signs out and deletes one. `default` is
  your existing `~/.codex` login; these commands never change it. Selection is
  manual: duolane never moves to another account by itself.
- The monitor shows every ChatGPT account with its own live limits. Use, add,
  sign in to, and remove accounts from its table.
- The `n` switcher has a Claude and a ChatGPT section, and the header shows one
  chip per provider.

### Changed

- `r`, a refresh button, and opening Usage always ask the provider again, unless
  a check started less than 5 seconds ago. Within 30 seconds of the last check
  they used to do nothing and leave the old number. A row that waits for its
  turn shows `refreshing`.
- In the monitor, only a key pressed after a confirmation shows can confirm it.
  Keys typed ahead and pastes are dropped.
- A signal during a shutdown, such as closing the window after `Ctrl-C`, forces
  the quit with exit code 130.

### Fixed

- Closing the terminal ends `duolane serve`, `monitor`, and `demo`. They used to
  keep running and use a full CPU core.
- Signing in to or removing a Claude profile refuses when its login changed
  after the confirmation, so it never acts on another account.
- The quota hook names a usable profile also when an expired profile holds the
  same account.
- Compaction history and continuation are replayed only to a known ChatGPT
  account. Two logins without an account ID no longer count as the same one.
- duolane never saves an organization ID as the ChatGPT account ID, which could
  make a later refresh fail until you signed in again.
- An in-place profile switch releases the profile before it reports the end, and
  no longer reports a switch that did not happen.
- On macOS, stopping an Antigravity turn, a usage check, or an account command
  leaves no child process behind.

## 0.27.0

### Added

- The monitor shows one notice when a Claude account reaches its plan limit,
  with the reset time and a suggested profile. `n` opens the switcher and `Esc`
  dismisses the notice on Overview.
- After the saved Claude profile changes, the monitor lists the switchable
  sessions that still run on the previous one. `o` opens the list and `S`
  switches the focused session after a confirmation. Set
  `monitor.sessionSwitchReminder` to `false` to turn the reminder off.
- `duolane accounts quota-hook`, a Claude Code `Stop` or `UserPromptSubmit`
  hook, warns a `duolane claude` session near its plan limit and names a profile
  to switch to. It runs only when you add it to your Claude Code settings.
  Contributed by @nnatuan03.
- `agy_get_quota` shows Antigravity quota groups and reset times.
  `agy_get_status` accepts a task ID prefix of 8 or more characters and can omit
  events or include the sent prompt. `agy_get_session` answers while a turn
  runs.
- `agy_create_review_session` and `agy_get_review_session` open sessions for
  read-only reviews.

### Changed

- Antigravity review turns run in a private profile that the bridge creates and
  removes. Whatever your own Antigravity settings allow, the bridge approves
  only file reads in the workspace and its linked worktrees and denies every
  other request. If another tool runs without asking, other than a plan update,
  the review fails with `review_policy_violation`. This is not a sandbox: global
  `~/.gemini/` extensions still load, and such a tool can act before the bridge
  stops the turn.
- A review refuses to start while the workspace or any folder above it has
  enabled Antigravity hooks or MCP servers, or any plugins, custom agents,
  workflows, linked `.gemini` folder, or `.gemini/config.json`. The error names
  the file or folder and how many levels above the workspace it is.
- Reviews need the new binary, bridge, and plugin together. Upgrade `duolane`,
  restart `duolane agy serve`, run `/plugin update duolane@duolane` in each
  Claude profile that has the plugin, and start a new session.

### Fixed

- An Antigravity turn that ends on a confirmed quota notice is reported as
  `failed` with `quota_exhausted` and the reset time, not as `completed`. When
  account usage cannot confirm the notice, the reason is `quota_unconfirmed`.
- Reviews complete with Antigravity 1.6 models, such as Gemini Helium, which
  update a plan unprompted, read images with media options, and exit slowly when
  several sessions run.

## 0.26.0

### Added

- The ChatGPT source accepts an unlisted Codex family model ID such as
  `gpt-6.3-astra` on the Responses Lite lane. New family versions no longer need
  a duolane release or a Codex CLI catalog refresh.
- A family's own `codex.pinVersion` pin, such as `{"astra": "6.3"}`, selects
  that exact version even when the catalog does not list it. The `*` pin keeps
  its fallback to the newest listed version.

### Changed

- The model catalog supplies ultrafast support through `service_tiers` and
  `additional_speed_tiers`, with the built-in list used when the catalog omits
  tier metadata.
- Every Luna moves to a full-lane Sol for hosted web search. A Sol pin can
  select an unlisted version; a catalog-listed Lite-only Sol falls back to a
  full-lane candidate.

### Fixed

- The requested model and the Sol selected for hosted search both pass source
  eligibility checks before a request goes upstream.
- API-key discovery honours effective version pins, including before its first
  model list arrives. The picker's `[1m]` hint requires an eligible model.

## 0.25.0

### Added

- The Claude Code plugin wakes the session when an Antigravity task it started
  with `agy_send_message` or `agy_send_review` ends, through a hook that runs
  the new `duolane agy notify`. The report gives the task ID, status, stop
  reason, and result size, never the result text, so Claude reads the result
  with `agy_get_status`. Sends from `agy-reviewer` are skipped, and with a
  binary that has no `notify` the hook stays silent.

### Changed

- With the plugin, the `agy` MCP instructions describe the hook instead of
  advising `duolane agy wait`. Run `/plugin update duolane@duolane` and start a
  new session to get the hook.
- Project paths in the `agy` MCP instructions drop invisible and bidirectional
  characters and line separators.

## 0.24.0

### Added

- The monitor's Overview shows Claude, Codex, and Connections cards with each
  plan's five hour and weekly windows, a tick for how much of each window has
  passed, `!` from 80% used, and `▲` when a weekly window is used faster than it
  passes. `[↻ age]` on a card refreshes it, `r` refreshes both, and a click on a
  card or `u` opens Usage. Below 120 by 36 the cards fit on one line.
- The monitor keeps the Claude profile in use and the ChatGPT subscription
  current every 5 minutes, without opening Usage.
- Recent requests has `All`, `Claude`, `Codex`, and `Errors` filters, cycled
  with `f`, and a `Detail` drawer, toggled with `l`, previews the selected
  session or request. `Errors` replaces the Events table.
- The `duolane agy serve` screen shows one card per Antigravity plan group and a
  Bridge card, refreshed at start, on `r`, and every 5 minutes unless 40 of the
  50 process slots are in use. Its Tasks table has `All`, `Running`, and
  `Failed` filters on `f`.
- The plan column shows the plan tier when Claude Code reports one, such as
  `max_20x`.

### Changed

- The monitor has no tabs: `u` opens Usage and `Esc` returns. The footer reads
  `n profile` and `s session`.
- The Claude card names the profile used most recently, so the proxy remembers
  when each profile last got a response in `claude-usage.json`.

### Fixed

- A Claude plan that reports no usage window reads `no limits reported` instead
  of `unknown · not available`, and the `★` suggestion prefers a profile with
  room, then one with no limits reported, then one near its limit.
- A usage check the account's organization refuses reads `access disabled`.
- Monitor text from requests and sessions has escape sequences and bidirectional
  and invisible characters removed in every pane.
- The bridge restores the terminal before it waits for a running usage check,
  and stops that check on every exit path.

## 0.23.1

### Fixed

- On systems with `umask 0002`, such as Ubuntu, duolane accepts directories and
  files you own that your own primary group can write, such as `~/.claude` at
  `0775`. Write access by another group or by others is still refused.
- Account store errors name the path, its mode, and the `chmod` command that
  fixes it, instead of only `Permission denied (os error 13)`. A config
  directory its owner cannot write, such as `~/.config/duolane` at `0555`, is
  reported before sign-in starts.
- `duolane accounts login` says how to install Claude Code when `claude` is not
  on `PATH`.
- serde_json 1.0.157 fixes RUSTSEC-2026-0649 and RUSTSEC-2026-0650. Deeply
  nested JSON from a model, a client, or an upstream could overflow the stack
  and stop the proxy.

## 0.23.0

### Changed

- Named Claude profiles share Claude Code session data with `~/.claude` on every
  named launch, with no prompt. `projects/`, `file-history/`, `plans/`,
  `tasks/`, and `paste-cache/` become links to the same folders in `~/.claude`,
  so a session resumes under any profile and `/rewind` works after a switch. The
  first launch moves existing profile session data into `~/.claude`; differing
  files go to `<profile>/.duolane-config/backups/`. Prompt recall
  (`history.jsonl`) stays per profile.
- The typed `yes` before sharing a project's history is gone. Named launches
  accept non-ASCII and long working directories, `CLAUDE_CODE_PROJECT_DIR_NAME`,
  `--worktree`, and `-w`; `--worktree` and `-w` still cannot switch in place.
- `duolane accounts remove` checks the whole profile before signing out and
  never follows the profile's links into `~/.claude`.

### Fixed

- The usage check no longer leaves an empty project folder in
  `~/.claude/projects`.

## 0.22.0

### Added

- `codex.serviceTiers` in `config.json` runs chosen Codex models on a service
  tier without a suffix, for example `{"sol": "ultrafast", "terra": "fast"}`. A
  key is a family or an exact model id.
- `default` is a service tier value that selects the standard tier.

### Changed

- A tier suffix on the requested model, as in `sol-fast`, wins over
  `codex.serviceTier` and `DUOLANE_CODEX_SERVICE_TIER`. Before, the configured
  tier won.

## 0.21.0

### Changed

- Antigravity turns and plugin reviews run without a deadline by default. An
  explicit timeout still applies. Setting only a bridge ceiling also sets the
  default timeout for each turn.
- Press `u` in `duolane agy serve` to see Antigravity usage. The proxy monitor
  shows Claude and ChatGPT usage.

### Fixed

- Claude Usage shows 100% used for a confirmed exhausted five-hour or weekly
  window, including when the reset time is unknown.

## 0.20.0

### Added

- Drag visible text within monitor detail and Usage panes, or Antigravity task
  panes, to select it. Release requests an OSC 52 clipboard copy; `Esc` clears
  the selection.
- `codex.accessProgram` and `DUOLANE_CODEX_ACCESS_PROGRAM` select `standard`,
  `daybreak_blue`, or `server-default` for translated ChatGPT Messages. Requests
  now explicitly use `standard` by default. Blue still requires model support
  and backend authorization.

### Changed

- Claude Usage on supported macOS and Linux logins uses a bounded HTTP request,
  with account checks and one bounded Claude Code fallback for renewal or
  unsupported credential storage.
- Antigravity lowers an unavailable requested effort to the highest supported
  level no greater than it. Status reports actual `effort` and
  `requested_effort` when lowered.

### Fixed

- Recognized Antigravity quota notices end as `failed` with
  `stop_reason: quota_exhausted`, including notices for third-party models.
- Structured Codex policy and access denials remain final through handshake,
  streaming, partial reads, parser failures, and compaction. They do not trigger
  credential refresh, source fallback, or program downgrade.

## Earlier releases

See [0.10.0 to 0.19.0](docs/changelog/0.10-0.19.md) and
[0.1.0 to 0.9.0](docs/changelog/0.1-0.9.md).
