# CLI

| Command                                        | What it does                                                                                                                          |
| ---------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------- |
| `duolane serve`                                | Start the proxy and its monitor; omit `serve` for the same behavior                                                                   |
| `duolane serve --port <port>`                  | Listen on this port instead of `PORT` or `config.json`                                                                                |
| `duolane serve --no-monitor`                   | Run without the dashboard, as when output is not a terminal                                                                           |
| `duolane serve --intercept`                    | Also start the local intercept listener                                                                                               |
| `duolane claude [args]`                        | Pass arguments to Claude Code and route this launch through intercept                                                                 |
| `duolane models`                               | List known model IDs, aliases, and sign-in hints                                                                                      |
| `duolane monitor`                              | Attach a read-only monitor to a running proxy                                                                                         |
| `duolane monitor --url <url>`                  | Attach to the proxy at this URL instead of the local port                                                                             |
| `duolane codex auth status`                    | Check the Codex CLI login, API key, and source order                                                                                  |
| `duolane codex auth login`, `device`, `logout` | Sign-in and sign-out belong to the Codex CLI; these print the `codex` command to run                                                  |
| `duolane codex auth key set`                   | Store an OpenAI API key after verifying it                                                                                            |
| `duolane codex auth key remove`                | Remove the stored OpenAI API key                                                                                                      |
| `duolane codex auth order [source...]`         | Show or save the order of `chatgpt` and `api-key`                                                                                     |
| `duolane codex accounts list`                  | Show each ChatGPT account and its login state                                                                                         |
| `duolane codex accounts use <name>`            | Use this ChatGPT account for new Codex requests, without a restart                                                                    |
| `duolane codex accounts login <name>`          | Sign in to a named ChatGPT account with the Codex CLI; needs a terminal                                                               |
| `duolane codex accounts remove <name>`         | Sign out of a named ChatGPT account and delete it; `--yes` skips the question                                                         |
| `duolane accounts login [name]`                | Sign in to `default` or a named Claude Code profile                                                                                   |
| `duolane accounts use [name]`                  | Select the profile for the next `duolane claude` launch                                                                               |
| `duolane accounts list`                        | Show each profile's account, plan, and usage                                                                                          |
| `duolane accounts remove <name> [--yes]`       | Sign out of a named profile and delete it; `--yes` skips the confirmation                                                             |
| `duolane accounts switch [name]`               | Select another profile and resume the latest session under it                                                                         |
| `duolane accounts switch --next`               | Pick the next profile that holds a different account                                                                                  |
| `duolane accounts switch --here <name>`        | On Unix, move the running session to another profile, or `--next`; see [Claude Accounts](Claude-Accounts.md#switch-a-running-session) |
| `duolane accounts quota-hook`                  | Claude Code hook that warns near the plan limit; see [Claude Accounts](Claude-Accounts.md#warn-before-the-limit)                      |
| `duolane agents setup [--force]`               | Install the Codex-family subagents; `--force` also replaces files you changed                                                         |
| `duolane agents remove`                        | Remove only the unchanged agents installed by setup                                                                                   |
| `duolane agy serve`                            | Run the Antigravity bridge for every project                                                                                          |
| `duolane agy <command>`                        | Work with Antigravity sessions and tasks; see [Antigravity collaboration](#antigravity-collaboration)                                 |
| `duolane intercept setup`                      | Opt in to persistent intercept settings                                                                                               |
| `duolane intercept cleanup`                    | Remove the settings and files setup installed                                                                                         |
| `duolane intercept renew`                      | Replace the intercept certificate while the proxy is stopped                                                                          |
| `duolane version`                              | Print the version; `duolane --version` does the same                                                                                  |

Use `duolane --help` or `duolane serve --help` to see available flags.

## Models

Claude model IDs such as `claude-opus-5-5` normally route to the Claude login.
Codex IDs and the aliases `terra`, `sol`, `astra`, and `luna` route to Codex.
Each alias selects the latest available version in its family from the source
handling the request. The ChatGPT login uses the local Codex catalog, falling
back to built-in models for a family not listed there. The API key source uses
OpenAI's model list, or built-in models before that list is available. Use a
full model ID to pin a single request, or set `codex.pinVersion` or
`DUOLANE_CODEX_PIN_VERSION` to pin family aliases to a version, either one
version for every family (`6.1`) or per family (`{"*": "6.1", "astra": "6.0"}`
in the file, `6.1,astra=6.0` in the environment). An empty entry (`"luna": ""`
or `luna=`) leaves one family unpinned. A pin matches every version that starts
with it, so `6` picks the newest 6.x and `6.0` picks 6.0 only. A family without
the pinned version stays on its latest model.

`claude-terra`, `claude-sol`, `claude-astra`, and `claude-luna` replace the old
`anthropic-` aliases. Add `-fast` to a family alias or a full Codex model ID, as
in `sol-fast`, to ask for the priority tier, or `-ultrafast` where the model
offers it: always on a family alias, and on a full ID only for built-in models.
A model without `ultrafast` runs on `fast`; the OpenAI API key source never
offers it. A suffix wins over `codex.serviceTier` and `codex.serviceTiers`. See
[Codex service tiers](Configuration.md#codex-service-tiers).

Switch in Claude Code with `/model`. The duolane picker adds `[1m]` to models
with documented 1M context. It does not set Claude Code's compaction policy.
`/model <codex model>` also becomes the default for new sessions; pick a Claude
model before you run Claude Code without duolane. For agent files, see
[Claude Code agents](Configuration.md#claude-code-agents).

## Monitor usage

Overview starts with a row of usage cards: `Claude` (the most recently used
profile, or the saved one, in the local Unix monitor), `Codex` (the ChatGPT
subscription), and `Connections` (Codex WebSocket queue, handshakes, reuse,
fallbacks, and 403 counts). Below 120 columns or 36 rows, or when an open detail
needs the rows, the cards collapse to one line with an 18-cell right-end slot;
below that with a detail open, the band hides.

Below the cards sit Sessions, Active requests, Recent requests, and a 5-row
`Detail` drawer above the footer. The Recent requests title carries filter chips
`All`, `Claude`, `Codex` (including API key requests), and `Errors` (failed
requests, HTTP 400 or above, or error messages, excluding expected thread
retries, which show as `Retry requested: N` under every chip). Press `f`, click
the `f` footer hint, or click a chip (releasing without movement) to filter
Recent requests; open session or request details stay bound to their item across
chip changes. The `Detail` drawer previews the keyboard-selected session or
request and hides below 120 by 36, while a full detail is open, or after `l` (or
its footer hint; in Usage `l` still starts a sign in).

The monitor has no tabs. Press `u`, click the `u` footer hint, or click the body
of the Claude or Codex card (or a plan segment in the one-line band) to open
Usage. While Usage is open, the header shows `Usage`; press `Esc` or click the
`Esc` footer hint to return to Overview. The clickable hints in the footer work
as their keys.

In the local Unix monitor, each refreshable plan card ends its title with a
refresh button showing the value's age (or `[↻ …]` while refreshing). Releasing
a left click on that button without movement refreshes only that card's source,
under the 30-second cooldown. In the one-line band, the right-end slot holds one
button that refreshes every plan card's sources. Press `r` in Overview to reload
the roster and refresh both plan card sources. Attached, demo, and non-Unix
monitors show no refresh buttons; their Codex card shows reported limits and age
text.

Drag text in usage cards, the one-line band (excluding its right-end slot), the
`Detail` drawer, Session detail, Request detail, or Usage account and provider
panes to select it; release sends it to the terminal clipboard. This includes
visible profile emails. A drag never opens Usage, changes the selected profile,
changes a filter chip, or refreshes a provider. A click without movement keeps
its usual action; clicking the Connections card body, the `Detail` drawer, or
non-plan text in the one-line band does nothing.

Selection stays within one pane and freezes that pane until cleared. Full cards
show the frozen mark on their bottom border, and the one-line band shows it in
the right-end slot in place of the button. Press `Esc`, scroll, or change views
to clear it. Only displayed text is copied; wrapped rows become separate lines.
`Copy sent to terminal` means an OSC 52 request was sent, so terminal clipboard
settings must permit it. Selections larger than 64 KiB are not sent.

Usage shows each account's five hour and weekly limits as bars with their reset
times, the speed of each model over the recent requests, and the tokens each
session used. A limit that was not reported is `Unknown`, and the ChatGPT report
is marked `Stale` after 15 minutes.

In the local Unix monitor, the Claude profiles form a table with the columns of
`duolane accounts list`: account email, plan, both limit windows, the time left
on the login, status, and the age of the usage. The local monitor asks Anthropic
and OpenAI for the current usage when it starts, on `r`, on a card's refresh
button, when Usage opens, and every 5 minutes, without spending tokens; a row
shows `refreshing` meanwhile. Overview keeps the Claude card's profile and
ChatGPT current; Usage checks every Claude profile too. A value older than 15
minutes or past its reset reads `stale` and shows no number. A login under 3
days is yellow. `●` marks the profile saved for the next launch and `★` the
available profile with the most room; duolane never switches on its own. The
bottom border of the pane gives the total over the accounts with fresh usage.

The local monitor's `ChatGPT accounts` table has one row per login. Its
`STATUS`, or `5H` for an account never read, tells the next step:

| State                              | Next step                                                                           |
| ---------------------------------- | ----------------------------------------------------------------------------------- |
| `available`                        | None                                                                                |
| `near limit`, `limited`            | Run `duolane codex accounts use <name>` for an account with room, or wait for reset |
| `signed in (idle)`                 | None; its login refreshes when a request uses it, so `use` it to see its usage      |
| `not signed in`, `expired`         | Run `duolane codex accounts login <name>`; for `default`, run `codex login`         |
| `login rejected`                   | The same as `not signed in`                                                         |
| `file error`                       | Run `duolane codex accounts list` for the path and the fix                          |
| `unknown`, `not checked`, or stale | Press `r`                                                                           |

A white `┃` in a bar marks how much of the window has passed. `!` means 80% or
more is used, and `▲` that a weekly window is used faster than it passes.

On macOS and Linux, Claude usage normally comes from a direct HTTP request,
limited to 10 seconds. Claude Code still verifies the profile identity. When the
saved login needs renewal or its storage is unsupported, one Claude Code
`/usage` command may run instead, with a 60-second child limit. These limits
exclude the account checks. An exhausted Claude usage window shows 100% used (0%
left). If the usage service throttles the check without identifying an exhausted
window, Usage shows `Unknown`. duolane never refreshes or writes Claude tokens.

Select a Claude profile with the arrow keys or a click, then press Enter to
review and confirm the next-launch choice. Press `r` in Usage to reload the
profile list, the limits, and all account details, or `r` in Overview (or the
Claude card's refresh button) to reload the roster and check the card's profile.
The details come from `claude auth status`, checked in the background for the
card profile on startup and for all profiles when Usage opens, and kept for 5
minutes. The pane shows when they were last checked.

Press `n` in either view to pick another profile for the next launch without
moving focus: it proposes the suggested profile first, `n` cycles, `Enter`
saves, `Esc` cancels, and clicking the header chip does the same. Press `%` to
toggle percent used and left (saved in `monitor-usage-display` in state dir).

Below the table, a line of buttons shows every action for the focused profile.
Click a button or press its key. The line under the buttons shows the result.

| Key | Action on the focused profile                                                  |
| --- | ------------------------------------------------------------------------------ |
| `a` | Add a profile: type a name, then sign in                                       |
| `l` | Sign in again                                                                  |
| `d` | Sign out and delete the profile                                                |
| `s` | Select it and resume the latest session in the directory where `serve` started |

Each action asks for confirmation first and runs the matching `duolane accounts`
command. Sign-in and switch take over the terminal until they end, then return
to the dashboard; the proxy keeps serving. `default` cannot be removed here.

In Overview, `s` on a selected session row switches that running session to
another profile in place; it is a different action from `s` in this table. After
the saved profile changes, if switchable sessions remain on the previous
profile, press `o` in either view to list them (`S` switches one in place, `D`
dismisses the reminder, `Esc` or `q` closes). See
[Claude Accounts](Claude-Accounts.md#switch-a-running-session).

An attached monitor stays read-only. It does not show local profile names,
account emails, or Claude limits, and it runs no action.

## Antigravity collaboration

Install [Antigravity CLI](https://antigravity.google/docs/cli/acp/) on macOS or
Linux and sign in with `agy acp --login`. Run one bridge, from any directory. It
needs no proxy and no port, and it serves every project:

```bash
duolane agy serve
```

Install the `duolane` Claude Code plugin once, then open Claude Code in any
project. The plugin needs duolane 0.15.0 or later, for this command and for the
running bridge: after upgrading, restart `duolane agy serve`. In Claude Code,
install for you (user scope) so every project has it:

```text
/plugin marketplace add dannyota/duolane
/plugin install duolane@duolane
```

The plugin adds the `agy` MCP tools, the `agy-review` skill
(`/duolane:agy-review`), the `agy-reviewer` subagent, which runs a review in
Antigravity and returns a short summary, and a task-end hook. After each send,
the hook runs `duolane agy notify`, which wakes the main conversation with the
task ID, status, and result size, never the result text, when the task ends;
Claude reads the result with `agy_get_status`. Sends from `agy-reviewer` are
skipped. The hook needs duolane 0.25.0 or later on Claude Code's `PATH` and does
nothing with an older one. If settings disable hooks (`disableAllHooks` or
`allowManagedHooksOnly`), run `duolane agy wait` instead. If you registered
`agy` by hand before, find its scope with `claude mcp get agy` in the same
profile, remove it from that scope, for example
`claude mcp remove agy --scope user`, and start a new session; `/mcp` then lists
`plugin:duolane:agy`. A named Claude profile has its own plugins, so install the
plugin once per profile. Without the plugin, register the server by hand with
`claude mcp add --scope user --transport stdio agy -- duolane agy mcp`.

In the `duolane agy serve` terminal, a band of usage cards sits above Projects
from 120 by 36: one card per fresh Antigravity plan group (showing `5h` and
`week` bars) or one `Antigravity plan` state card before a fresh value arrives,
plus a `Bridge` card with task counts, process slots, and open projects. Below
120 by 36 the band collapses to one line, and below 60 by 16 it hides. Plan
usage refreshes when the screen starts, every 5 minutes while fewer than 40 of
50 process slots are reserved, on `r` on the dashboard or in usage details, on a
card's refresh button, and when usage details open. Press `u` or click a plan
card body to open full Antigravity plan usage details, and `Esc` to return;
closing details leaves any running refresh alive. The bridge reads the saved `%`
display choice at startup and when usage details open. The Tasks title carries
`All`, `Running`, and `Failed` filter chips with row counts within any project
filter (`Failed` includes timed out and unconfirmed cancellation); press `f`,
click the `f` footer hint, or click a chip (releasing without movement) to
filter tasks, while `f` in task details keeps following newest events. On the
dashboard, `Esc` resets the chip to `All` before clearing the project filter.

Each Claude Code session works with the Antigravity sessions of the directory it
was launched in, and the server tells its agents which project that is. Sessions
and tasks of other projects stay out of reach. Every `duolane agy` command works
the same way from the current directory; pass `--workspace PATH` to name another
directory. The directory must match exactly; a subdirectory is its own project.
The bridge is separate from `duolane serve`; run either one without the other.

Use `duolane agy list` to find a session whose workspace matches the bridge. Use
`duolane agy create` to start a new session. To reopen a saved session, use
`duolane agy resume SESSION_ID` or `duolane agy load SESSION_ID` to ask
Antigravity to replay its history. Close any terminal or IDE using that
Antigravity session first. ACP does not attach to the running interface.

```bash
duolane agy send SESSION_ID --wait
```

The CLI reads the message from standard input. Without `--wait`, `send` returns
a task ID immediately. `duolane agy status TASK_ID` retrieves updates and the
stop reason, and once the task finishes, its `result`: the agent's whole reply,
up to 64 KiB. Pass `--cursor` to fetch updates from the previous `next_cursor`,
and `--wait-secs N` to wait up to 60 seconds for the next update instead of
asking again. `duolane agy wait TASK_ID [--timeout-secs N] [--workspace PATH]`
waits silently until the task ends, printing nothing while it runs. When the
task ends, it prints the final reply once as JSON without `events`,
`next_cursor`, and `truncated`, keeping `status`, `stop_reason`, `result`, and
`result_truncated`; run `duolane agy status TASK_ID` without `--cursor` to read
the events. `--timeout-secs` accepts 1 to 86400; without it, `wait` runs until
the task finishes. An interrupt exits without cancelling the task.
`duolane agy notify [--timeout-secs N] [--workspace PATH]` is the plugin hook's
command: it reads one Claude Code `PostToolUse` hook input from standard input,
waits like `wait`, and writes one line to standard error. It exits 2 with that
line when the task ends, when the deadline passes, when the task cannot be
watched, or when the input names no task, and 0 with no output for a hook input
it does not handle. Its workspace is `--workspace`, else `CLAUDE_PROJECT_DIR`,
else the current directory. Turns also run without a deadline by default. Use
`duolane agy serve --turn-timeout-secs N` for a default,
`--max-turn-timeout-secs N` for a ceiling, or `duolane agy send --timeout N` for
one turn. A ceiling alone also sets the default timeout. The two `serve` flags
accept 0 to 86400 seconds, and 0 means no limit. Without the flags,
`DUOLANE_AGY_TURN_TIMEOUT_SECS` and `DUOLANE_AGY_MAX_TURN_TIMEOUT_SECS` set
them, and a flag wins over its variable. `duolane agy cancel TASK_ID` requests
cancellation. Use `send --model MODEL_ID` to select a model that `create` or
`resume` shows in `model_options`. Pass the option on each turn where you want
that model. Without it, Antigravity chooses which model to use when it opens the
session. Use `send --effort LEVEL` with a requested reasoning level.
`effort_options` describes the session's current model. After selecting the
turn's model, the bridge uses the exact level if available or the highest
available level no greater than it in `low < medium < high < xhigh < max`. For
example, `xhigh` becomes `high` on Carbon. Unknown unoffered levels and requests
below every available level fail. Status reports actual `effort` and adds
`requested_effort` when lowered. Without `--effort`, the session keeps its
current level.

A recognized standalone Antigravity quota notice ends as `failed` with
`stop_reason: quota_exhausted`; `wait` exits 1. The result retains the notice.
The bridge does not retry or switch models automatically.

| `wait` exit code | Meaning                                                                                                                                                                                                              |
| ---------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `0`              | The task completed.                                                                                                                                                                                                  |
| `1`              | The task ended as `cancelled`, `timed_out`, `failed`, or `cancellation_unconfirmed`. Standard error stays empty.                                                                                                     |
| `2`              | The command failed: an argument, the workspace, the state directory, the bridge, an unknown task, an invalid reply, a deadline before the task was confirmed, or writing the output. Standard error names the cause. |
| `124`            | The `--timeout-secs` deadline passed after the task was confirmed running. Standard error says so.                                                                                                                   |

If a client (`duolane agy` or the MCP adapter) sends a request the running
bridge does not understand, the client reports which side to restart:

| Bridge and client versions | Message                                                                                                              |
| -------------------------- | -------------------------------------------------------------------------------------------------------------------- |
| Bridge `X` older than `Y`  | `the running bridge is version X and this client is Y; restart duolane agy serve`                                    |
| Bridge `X` newer than `Y`  | `this client is version Y and the running bridge is X; restart this client, or run /mcp in Claude Code to reconnect` |
| Equal or not ordered       | `the running bridge and this client are different builds; restart duolane agy serve and this client`                 |
| Older bridge without `X`   | `the running bridge does not understand this request; restart duolane agy serve`                                     |

In Claude Code, call `agy_list_sessions` or `agy_create_session`, then
`agy_send_message` or `agy_send_review` with the exact Antigravity session ID.
The optional `model` field takes an exact ID from `model_options`, and the
optional `effort` field requests a level negotiated as described above. Get the
current model's options from `agy_create_session` for a new session or
`agy_get_session` for a saved one. Continue other work while the task runs.
`agy_get_status` returns updates and a cursor for the next read; pass
`wait_secs` to wait for progress, and read `result` when the task finishes.
`agy_cancel` takes the task ID returned by `agy_send_message`.
`agy_send_review`, and `duolane agy send --review-turn` in a terminal, send a
review turn. It cannot change files or run commands through a permission
request, whatever approval mode you use. It is not a sandbox: a tool Antigravity
runs without asking, such as a web search, can run before the bridge ends the
review. Switching Claude Code models keeps the same tools and session ID.

### Working with Antigravity from Claude Code

Ask in plain words; the agent picks the tools. Some requests that work well:

- Review: "Ask Antigravity with gemini-4-carbon to review docs/design for gaps.
  Tell it not to change any file." The agent creates a session, sends the
  request, and waits on `agy_get_status` until `result` arrives.
- Parallel work: "Start two Antigravity tasks, one to write tests for
  src/parser.rs and one to update the README, and report when both finish." Each
  task needs its own session, because a session runs one task at a time.
- A second opinion with another model: "Send the same question to
  claude-sonnet-5-5 in a new Antigravity session and compare the answers."
- Continuing earlier work: "List the Antigravity sessions of this project and
  continue the one about the checkout form." Titles come from each session's
  first message, so a clear first message makes the session easy to find later.

Pass the same model on every turn that needs it; a turn without one uses the
model Antigravity picks when it opens the session. To work on another directory,
open Claude Code there, or use `duolane agy` with `--workspace PATH` from a
terminal.

By default the bridge does not ask before Antigravity acts: Antigravity runs
shell commands and edits files in a project without a permission request.
Requests to leave Antigravity's terminal sandbox are always rejected. Run the
bridge only for projects and content you trust, because text in a repository, a
web page, or a tool result can steer those actions. Start it with
`duolane agy serve --review` to review each permission request that Antigravity
sends on the bridge's screen instead: type the four-character code it shows and
press `Enter` to allow once, or `Esc` to reject. In that mode unreviewed
requests are denied, and a bridge without a terminal denies every request. The
bridge runs up to 50 `agy` processes at once across all projects. Press `q` to
stop the bridge. If tasks are running it asks for `y` first, then cancels them.
The screen also takes the mouse: click a task to open its details, click a
project to filter by it, click a Tasks filter chip (releasing without movement)
to filter by status, click an action hint in the footer to use its key, and drag
the top border of the live drawer to resize it. Drag text inside Live or the
metadata, Outcome, and Events sections of Task details to select and copy it,
using the same clipboard controls as the monitor. Permission dialogs do not
allow selection; a permission request is answered only from the keyboard.
Antigravity applies its own permission rules, sandbox availability, and
[plan limits](https://antigravity.google/docs/plans/).
[Gemini 4 Neon](https://antigravity.google/docs/models/#gemini-4-neon) is
available on Google AI Ultra, eligible Google AI Pro plans and trials, and
Gemini Enterprise; Claude models need a paid Google AI Pro, Ultra, or Enterprise
plan. Gemini Helium (`gemini-helium`) is available on every plan. Model
availability, rate limits, and overage credits follow the Antigravity account
and CLI settings. The bridge reuses Antigravity's cached login and passes Google
ADC settings for configured enterprise accounts. API keys in the parent
environment are excluded. Google documents ACP for editors and
[limits third-party service access](https://antigravity.google/terms/). Use
DuoLane only where your account terms permit this integration. Enterprise
accounts follow their administrator's terms. Windows does not include the
bridge.

## Codex API key

`duolane codex auth key set` and `remove` manage a stored OpenAI API key. See
[Codex API key](Configuration.md#codex-api-key).
