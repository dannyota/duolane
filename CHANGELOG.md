# Changelog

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

## 0.19.0

### Added

- `duolane agy serve --turn-timeout-secs` and `--max-turn-timeout-secs` set the
  default Antigravity turn limit and the largest `timeout_secs` a client may
  send; 0 means no limit.
- `codex.pinVersion` also takes an object of per-family pins, such as
  `{"*": "6.1", "astra": "6.0"}`, and `DUOLANE_CODEX_PIN_VERSION` the same as
  `6.1,astra=6.0`.
- On Unix, a session that `duolane claude` started can move to another Claude
  profile in place and resume the same conversation:
  `! duolane accounts switch --here --next` inside the session, or `s` on a
  session row in the monitor.
- Named Claude profiles share user configuration from `~/.claude` and user-scope
  `mcpServers` from `~/.claude.json` at launch, with one-time migration backups
  and top-level settings `env` routing checks.

### Changed

- On Unix, `duolane claude` stays running as the parent of Claude Code instead
  of replacing itself with it.
- Opening the Usage view asks every Claude profile for its usage again, even one
  asked less than 30 seconds earlier.

## 0.18.0

### Added

- A header chip in the in-process monitor shows the saved Claude profile and its
  fuller fresh window, and `n` or a click on the chip opens a profile switcher
  over either view.
- `%` in the monitor switches plan usage numbers between percent used and
  percent left, saved across monitor runs in `monitor-usage-display`.
- `duolane agy serve` accepts mouse clicks on tasks, projects, and footer hints,
  vertical scrolling, and dragging the live drawer border; permission requests
  and confirmations stay keyboard-only.
- `codex.pinVersion` and `DUOLANE_CODEX_PIN_VERSION` pin the version that the
  Codex family aliases `terra`, `sol`, `astra`, and `luna` select, for example
  `6.1`. A family with no model of that version uses its newest model.

### Fixed

- Selecting a Claude profile no longer fails with a busy lock while the Usage
  view is reading that profile's usage.
- `duolane agy serve` waits up to one second, instead of a quarter, for open
  requests to finish when it stops.
- An Antigravity status, wait, or cancel request for an unknown task now reports
  `task not found in this workspace` instead of `agy request failed`.
- Antigravity turns now fail before sending the prompt as
  `requested model is unavailable` if Antigravity does not confirm the selected
  model, and task status reports the session's `model` and `effort` when known.

## 0.17.0

### Added

- `duolane agy wait TASK_ID` waits until a task ends and prints its final status
  once, so a caller can run it in the background. It exits 0 when the task
  completed, 1 when it ended otherwise, 2 on an error, and 124 when
  `--timeout-secs` passes.
- `agy_send_message`, `agy_send_review`, and `duolane agy send --effort` take a
  reasoning effort from the session's `effort_options`.
- A review turn may read files in the repository's other linked Git worktrees.
  Every other read outside the workspace, every command, and every file change
  is still rejected.
- The Usage view shows the Antigravity plan below ChatGPT. A click on a usage
  pane refreshes only that source, at most once every 30 seconds.
- `duolane accounts login default` signs the `default` login in again, and `L`
  works on the `default` row. Contributed by @nnatuan03.

### Changed

- A review turn tells Antigravity what it may do, and when a rejected request
  ends the turn without an answer, it asks Antigravity to continue, at most
  twice.
- When a client and the running `duolane agy serve` do not understand each
  other, the error says which one to restart.
- A Claude profile at 80 percent of a limit is marked as near it. Contributed by
  @nnatuan03.

### Fixed

- A status read with a cursor past the end now says to use `next_cursor`.
- A launch that refuses a symlinked project folder names the folder. Contributed
  by @nnatuan03.
- `pin-project-lite` is updated to 0.2.19, because 0.2.17 was yanked.

## 0.16.0

### Changed

- The local monitor's Usage view asks Anthropic and OpenAI for the current plan
  usage when it opens, on `r`, and every 5 minutes while it is open, without
  spending tokens. Claude profiles run `claude -p /usage`; ChatGPT uses the
  proxy's Codex login. A row shows `refreshing`, `stale <age>`, or
  `unknown · <reason>` instead of an old number, and status, `★`, and the total
  use only fresh values.
- The plugin's `agy-reviewer` subagent runs on Sonnet.

### Fixed

- Claude Code started for the `default` profile no longer inherits
  `CLAUDE_CONFIG_DIR` from duolane's environment.
- An idle five-hour window with no reset, and a five-hour reset printed with a
  date, are read correctly. The date form was contributed by @nnatuan03.
- Codex tests no longer fail or hang on a loaded machine. `make test` needs
  `cargo-nextest`.

## 0.15.0

### Added

- A Claude Code plugin. Install it with
  `/plugin marketplace add dannyota/duolane` and
  `/plugin install duolane@duolane` at user scope. It provides the `agy` MCP
  tools, an `agy-review` skill, and an `agy-reviewer` subagent that asks
  Antigravity for a review turn. A review turn rejects every permission request,
  so it cannot change files.
- The `duolane agy serve` screen is now a dashboard with projects, tasks, and a
  live event drawer, plus task details and help. It collapses on small
  terminals.
- `agy_get_session` reads one session. `agy_get_status` can wait up to 60
  seconds with `wait_secs` and returns the final `result`.

### Changed

- With `--review`, allowing a permission request needs the random four-character
  code shown with the whole request, followed by `Enter`. `Esc` rejects. The
  screen starts only in the terminal's foreground process group.
- Every `permission_resolved` event records an `outcome` and a `reason`, shown
  on the bridge screen and in task status.

### Fixed

- Review mode rejected every file write without saying why, because the reviewed
  action was capped at 512 characters. The bound is now 64 KiB, and a call whose
  cached details were lost is rejected with a stated reason.
- Requests to bypass the terminal sandbox are rejected in both modes.
- Deleted Antigravity sessions no longer appear in lists, and their errors no
  longer show JSON-RPC codes.

## 0.14.0

### Added

- `duolane agy serve` runs one Antigravity bridge for all projects on macOS and
  Linux. Register `duolane agy mcp` once at user scope to let Claude Code list
  and create Antigravity sessions, send messages, read progress, and cancel
  tasks in each project. The optional `model` selects an advertised Antigravity
  model for the turn.
- The bridge bypasses Antigravity permission prompts by default. Start it with
  `duolane agy serve --review` to review permission requests in its terminal.

## 0.13.1

### Fixed

- Signing in to a Claude profile from the monitor no longer crashes on macOS
  before the browser step. The sign-in now gets the terminal device instead of
  `/dev/tty`, which Claude Code cannot watch there. After a failed sign-in, the
  same name can be used again instead of being refused as an existing profile.
  Contributed by @nnatuan03.

## 0.13.0

### Added

- The monitor's Usage view shows each Claude profile in a table with its status
  (`available`, `limited` with the time to reset, or `unknown`), the age of its
  values, its account, plan, and login time, and a suggested profile. Buttons
  and the keys `a`, `l`, `d`, and `s` add a profile, sign in again, remove one,
  or switch and resume, each after a confirmation. An action runs only on the
  profile that was confirmed, even if one of the same name was created again
  meanwhile. Contributed by @nnatuan03.
- In Ghostty, Kitty, and foot the pointer shows a resize shape over the Active
  requests border.

### Changed

- CI skips the Rust tests for changes that are only documentation or a version
  bump, when the parent commit passed them.

## 0.12.0

### Changed

- Active requests on the monitor Overview keeps a fixed height, 10 lines at
  start, instead of resizing as requests come and go. Drag its bottom border
  with the left mouse button to change it for the rest of the monitor's run.

## 0.11.0

### Changed

- `/v1/messages` uses the full Responses lane by default for the built-in models
  known to exist there, so they can call several tools at once. `gpt-6.2-sol`
  and `gpt-6.2-astra` join that list, and the `sol`, `astra`, and `terra`
  aliases follow it. `codex.fullLane: false` or `DUOLANE_CODEX_FULL_LANE=off`
  turns it off. Chat Completions and native Responses keep Lite unless the full
  lane is set.
- The Codex base instructions are also sent on the full lane, before Claude
  Code's system prompt, as the Codex client sends them.
- A pooled WebSocket that returned less than 10 seconds ago is reused without a
  ping round trip; a socket the server already closed is still caught before the
  send.

### Fixed

- Chat Completions sends Lite-only fields only on Lite, and a Luna hosted search
  moves to a known full-lane model.

## 0.10.0

### Changed

- Continuation is on by default. When a Codex WebSocket request extends a
  recorded response, duolane sends `previous_response_id` with only the new
  items. A response is recorded only when the output the backend stored matches
  what the client received, so every doubt sends the full context.
  `DUOLANE_CODEX_PREVIOUS_RESPONSE_ID=off` or `codex.previousResponseId: false`
  turns it off.
- A conversation's WebSocket is kept for its next request even when that request
  cannot continue, and is dropped on a retry after a failure, on a move to HTTP,
  and on an account change.
- The Release workflow reuses the tests CI already passed on the tagged commit
  and always runs the dependency policy.

### Added

- The monitor Overview has a summary of the Claude and Codex lanes and of the
  Codex connections: queued requests, handshakes, socket reuse, HTTP fallbacks,
  and origin 403s. Active requests show their phase (`queued #n`, `connecting`,
  `thinking`, `streaming`) and a timeline; Recent requests show Wait, First, and
  Total.

## Earlier releases

See [0.1.0 to 0.9.0](docs/changelog/0.1-0.9.md).
