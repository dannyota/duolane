# Claude usage command

When a Claude profile's plan usage cannot be read over HTTP,
[live usage](live-usage.md#claude-profiles) runs Claude Code's own `/usage`
command once in the same attempt. This document owns that command, its child
process, the cleanup of the project folder it leaves, and how its output is
read. Live usage owns when the command runs, the account binding, and how a
result shows.

## Command

```bash
TZ=UTC LC_ALL=en_US.UTF-8 CLAUDE_CONFIG_DIR=<profile> claude -p /usage \
  --output-format json --no-session-persistence --strict-mcp-config \
  --settings '{"disableAllHooks":true}'
```

The command answers from Anthropic's usage endpoint and sends no model request,
so it spends no tokens. On Claude Code 2.1.333 it returned `num_turns` 0 and a
cost of 0. The flags keep it out of the session history and stop the user's MCP
servers and hooks from starting. `--bare` is not used, because it never reads
the OAuth login.

## Child process

The child uses the runner of the
[account details](claude-accounts.md#account-details) check: the environment
without the authentication override variables, without `DUOLANE_OPENAI_API_KEY`,
and without `CLAUDE_CODE_PROJECT_DIR_NAME`, its own process group, and a cancel
flag instead of a signal handler. A named profile gets the
[shared plugin folder](shared-claude-config.md#plugins). For `default` the
runner removes an inherited `CLAUDE_CONFIG_DIR`, so it reads `~/.claude`. The
child runs from a fresh, canonicalized empty private directory
(`duolane-usage-<uuid>`) and has 60 seconds for its whole life. Its standard
output must reach end of file within 64 KiB; byte 65,537 fails the refresh and
discards everything read. Its output is never logged.

## Project folder cleanup

Even with `--no-session-persistence`, Claude Code leaves an empty
`<config>/projects/<temp-dir-name>/memory/` directory on every run. After the
child exits or is killed and reaped (on success, failure, timeout, or
cancellation), the probe removes the exact project folder it created when it
holds nothing but an empty `memory/` directory:

- Derive `<temp-dir-name>` from the canonical temporary working directory using
  [Claude Code's project folder rule](https://code.claude.com/docs/en/sessions#where-transcripts-are-stored)
  (replace non-alphanumeric ASCII characters with `-`). Skip cleanup when the
  canonical path is non-ASCII or longer than 200 bytes.
- Locate the `projects/` directory without following arbitrary symlinks: for
  `default`, open checked `<canonical-home>/.claude/projects` (using the path
  terms in [shared session data](shared-session-data.md#shared-items)) with
  `O_NOFOLLOW`; for a named profile, inspect `<profile>/projects` with
  `O_NOFOLLOW` and use it if it is a real checked directory, or if it is an
  owner-owned symlink whose literal target equals
  `<canonical-home>/.claude/projects`, open `<canonical-home>/.claude/projects`
  independently through checked traversal with `O_NOFOLLOW`. Any other symlink
  target, missing directory, or unsafe path skips cleanup.
- Under that checked `projects/` handle, open `<temp-dir-name>` with
  `O_NOFOLLOW | O_DIRECTORY`, check owner, [safe mode](security.md#local-paths),
  and ACLs, and confirm it holds nothing except one entry named `memory`. Open
  `memory` with `O_NOFOLLOW | O_DIRECTORY`, run the same checks, confirm it has
  zero entries, and remove `memory` then `<temp-dir-name>` with
  `unlinkat(..., REMOVEDIR)`. Never follow links inside `projects/` and never
  delete any file or non-empty directory.
- Cleanup is best effort: failure never masks a usage result and never logs
  paths or output. One-time cleanup of historical `*-duolane-usage-<uuid>`
  folders from earlier versions is out of scope, so duolane never scans or
  deletes pre-existing directories under `~/.claude/projects/` that the current
  probe did not create.
- Required hermetic tests (temp dirs, fake `claude`, never touching real
  `~/.claude`): strip `CLAUDE_CODE_PROJECT_DIR_NAME` from the probe child
  environment; remove the exact `<config>/projects/<temp-dir-name>/` when it
  holds only an empty `memory/` for both `default` and a named profile linked to
  `<canonical-home>/.claude/projects`; leave it untouched when `memory/` is
  non-empty, another entry exists beside `memory/`, either directory is a
  symlink, or `<profile>/projects` points elsewhere.

## Reading the result

The result counts only when the child exits 0 and its JSON has `is_error` false,
`num_turns` 0, and a string `result`, so text from a model turn is never read as
a usage report. In that text duolane reads whole lines of these forms; no other
text gives a value:

- `Current session: N% used · resets <time> (UTC)` or
  `Current session: N% used · resets <date> at <time> (UTC)` for the five hour
  window, or `Current session: N% used` when no window is open, which has no
  reset.
- `Current week (all models): N% used · resets <date> at <time> (UTC)` for the
  seven day window, or `Current week (all models): 100% used` when the exhausted
  window has no reset time.

`N` is a whole number from 0 to 100. `<time>` is `H` or `H:MM` followed by `am`
or `pm`; `<date>` is an English month abbreviation and a day. The reset is the
first matching instant after the observation and within one window length of it.
A line with any other form leaves its window unknown. These lines are not
documented.

The answer is:

- Usage, when at least one window is valid.
- [No limits reported](live-usage.md#no-limits-reported), only when the first
  non-empty line of `result` is exactly
  `You are currently using your subscription to power your Claude Code usage`
  and no line contains `Current session` or `Current week`. Matching anywhere in
  a line, not only at its start, keeps an indented or reworded window line from
  reading as no limits.
- A failure, `not available`, otherwise: an empty `result`, any other first
  line, or a line that names either window but has none of the forms above while
  no window is valid.

## Evidence

- `claude -p /usage --output-format json` with `TZ=UTC` on Claude Code 2.1.333
  returned `Current week (all models): 94% used · resets Dec 1 at 1:59pm (UTC)`,
  `is_error` false, and `num_turns` 0. The program pairs `Current session` with
  `five_hour` and `Current week (all models)` with `seven_day`. An idle five
  hour window printed `Current session: 0% used` with no reset. On 2026-12-02
  the same version printed the five hour reset with a date, as
  `resets Dec 2 at 10:19am (UTC)`.
- With `--bare`, `/usage` showed only the session cost, because bare mode never
  reads the OAuth login.
- Owner observation on Claude Code 2.1.339, 2026-12-08: for both a `team` and a
  `max` account the command exited 0 with `is_error` false and `num_turns` 0,
  and its first line was
  `You are currently using your subscription to power your Claude Code usage`.
  The `team` account printed no `Current session` or `Current week` line; the
  `max` account printed only the `Current week (all models)` line.
- Local observation: running `claude -p /usage --no-session-persistence` from a
  temporary directory leaves an empty
  `<config>/projects/<temp-dir-name>/memory/` folder on each run; 227 such
  folders accumulated under `~/.claude/projects/` from the default login before
  cleanup was designed.
