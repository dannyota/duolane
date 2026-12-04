# Live plan usage

The in-process monitor's Usage view asks each provider for the current plan
usage and never shows a number that is no longer current (owner, 2026-12-01).
Before this, Usage only re-read what the proxy had seen on past requests, so an
idle account kept showing old numbers.

## Approaches

- Fetch live usage, chosen. Each refresh asks the provider through a login that
  already exists. Claude Code reads its own login; duolane still never reads a
  Claude credential.
- Hide old numbers, rejected: no new calls, but an idle account would show no
  number most of the time.
- Probe with a minimal message, rejected: always fresh, but every refresh spends
  quota on every account.

In Usage, the Claude profile rows, the ChatGPT pane, and the Antigravity pane
show only live results. They no longer merge the proxy's record, so a value has
one source, one observation time, and one account. The proxy keeps recording
`claude-usage.json` and the [reported limits](monitor.md#reported-limits);
`accounts list`, the `use` menu, the Overview lane cells, and the attached and
demo monitors keep reading those as before.

## Claude profiles

For each profile, the monitor runs Claude Code's own `/usage` command in print
mode:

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

- The child uses the runner of the
  [account details](claude-accounts.md#account-details) check: the environment
  without the authentication override variables and without
  `DUOLANE_OPENAI_API_KEY`, its own process group, and a cancel flag instead of
  a signal handler. For `default` the runner removes an inherited
  `CLAUDE_CONFIG_DIR`, so it reads `~/.claude`. The child runs from an empty
  private directory and has 20 seconds for its whole life. Its standard output
  must reach end of file within 64 KiB; byte 65,537 fails the refresh and
  discards everything read. Its output is never logged.
- The result counts only when the child exits 0 and its JSON has `is_error`
  false, `num_turns` 0, and a string `result`, so text from a model turn is
  never read as a usage report. In that text duolane reads whole lines of the
  forms below; nothing else is parsed.
  - `Current session: N% used · resets <time> (UTC)` or
    `Current session: N% used · resets <date> at <time> (UTC)` for the five hour
    window, or `Current session: N% used` when no window is open, which has no
    reset.
  - `Current week (all models): N% used · resets <date> at <time> (UTC)` for the
    seven day window.

  `N` is a whole number from 0 to 100. `<time>` is `H` or `H:MM` followed by
  `am` or `pm`; `<date>` is an English month abbreviation and a day. The reset
  is the first matching instant after the observation and within one window
  length of it. A line with any other form leaves its window unknown. These
  lines were observed on Claude Code 2.1.333; an idle five hour window printed
  `Current session: 0% used` with no reset. On 2026-12-02 the same version
  printed the five hour reset with a date, as `resets Dec 2 at 10:19am (UTC)`.
  They are not documented.

- A failed refresh has one fixed reason: `signed out` when the account details
  check for the same refresh reports the profile signed out, `timed out`, or
  `not available` for every other failure.

### Account binding

A live value belongs to the account, not the profile name.

- A named profile refresh, and the account check when the view opens, take that
  profile's lock shared, as [Claude accounts](claude-accounts.md) defines. The
  refresh holds it through three steps: the
  [account details](claude-accounts.md#account-details) check, `/usage`, and the
  check again. It also checks that the profile directory is the same directory
  before and after. A `default` refresh takes no lock.
- The value is kept only if both checks report the same email and organization.
  Its observation time is when `/usage` returned, and its reset is checked again
  after the last step. A login changed outside duolane, such as `/login` inside
  Claude Code, and changed back between the two checks is not detected.
- When the first check reports the profile signed out, the refresh ends at once
  as `signed out`. Its cooldown is kept per profile, because no account is
  known.
- After the first check, the account is marked as refreshing before a child is
  scheduled, so profiles that hold the same account start one `/usage` and share
  its value. A profile that joins the result is checked again before it shows
  it.
- Each value keeps the account it was verified for and the identity of the
  profile directory it was read from. A row shows the value only while the
  latest successful account details for the profile's current directory report
  that same account. Missing details, details for a replaced directory, another
  account, or a signed-out profile show no value until a refresh verifies one; a
  failed details check keeps the last successful one. A value whose directory
  was replaced is discarded, so a profile removed and created again never shows
  the old account's numbers. Profiles known to hold the same account stay linked
  for `★` and the quick switch even while their usage is refreshing or stale.
  The row, the total, the `★` suggestion, and the confirmations all use this
  verified account, never an account matched by name.
- The cooldown is per account and starts when the `/usage` child starts,
  measured on a monotonic clock.

## ChatGPT subscription

The monitor reads the ChatGPT plan usage with the Codex login the proxy already
holds, the way the Codex CLI does.

- It calls only when the `chatgpt` Codex source is enabled and the Codex base
  URL is on `https://chatgpt.com/backend-api` (port 443); both are checked
  before any credential is read, and a custom base URL has no live usage. It
  then reads the Codex login once through the auth manager, so the first Usage
  refresh works before any Codex request. The live call never changes the
  proxy's account binding, its generation, or its reported limits. The request
  is `GET https://chatgpt.com/backend-api/wham/usage`, a fixed URL, with the
  same `Authorization`, `ChatGPT-Account-Id`, and `User-Agent` headers as a
  Codex request, through the proxy's HTTP client with redirects off. It has 10
  seconds. Only a successful status is parsed, and the body must end within 64
  KiB; a larger body fails the refresh. An OpenAI API key is never used.
- `rate_limit.primary_window` and `rate_limit.secondary_window` each give
  `used_percent` (0 to 100), `limit_window_seconds`, and `reset_at` in Unix
  seconds. Invalid or missing fields leave that window unknown, as for a
  [reported limit](monitor.md#reported-limits).
- The value keeps the account of the login used for the call. The pane shows it
  only while the proxy's current Codex account, read without changing it, is the
  same account or not yet known; otherwise the pane shows no value until the
  next refresh. A response that returns after Usage closed is discarded, even if
  Usage opened again. The value lives in the in-process monitor only and never
  enters the monitor snapshot.

The field names and the Unix-seconds conversion come from the open-source Codex
CLI: `codex-rs/codex-backend-openapi-models` (`rate_limit_window_snapshot.rs`,
`rate_limit_status_details.rs`), the path rule in
`codex-rs/backend-client/src/client/rate_limit_resets.rs`, and the conversion in
`codex-rs/backend-client/src/client.rs`. OpenAI does not document the endpoint.

## Antigravity plan

The in-process monitor on Unix reads the Antigravity plan usage with
`agy usage --json`, which reports quota without starting a model turn or
spending tokens. The attached and demo monitors and other platforms have no
Antigravity pane.

- `agy` is looked up only in the absolute entries of `PATH` when Usage opens.
  When it is not found, the pane is not shown and nothing runs.
- The child runs from an empty private directory, with standard input and error
  closed, its own process group, and the environment the bridge gives its `agy`
  children ([Antigravity design](antigravity.md)); duolane never reads
  Antigravity credentials. At most one `agy usage` child runs at a time. It has
  10 seconds for its whole life. Its standard output must reach end of file
  within 64 KiB; byte 65,537 fails the refresh and discards everything read. The
  process group is killed and reaped at the deadline, on that byte, when Usage
  closes, and when the monitor exits. Its output is never logged and never
  enters the monitor snapshot.
- The result counts only when the child exits 0 and its JSON has `status`
  `SUCCESS` and `num_turns` 0. `command.data.groups` must be an array; the first
  8 entries are read. A group needs a string `name` that is not empty after the
  terminal text filter below; its first 4 `buckets` are read. A bucket with
  `window` `5h` or `weekly`, a `remaining_fraction` from 0 to 1, and a
  `reset_time` in RFC 3339 gives that window; a second bucket for the same
  window makes that window unknown. Other fields are ignored. With no group
  left, the refresh fails as `invalid output`.
- Names pass through the shared terminal text filter, which removes control,
  escape, bidirectional, and invisible format characters, and are cut to 32
  cells with an ellipsis.
- A failed refresh shows one fixed reason: `timed out`, `failed` (the child
  could not start or exited non-zero), `output too large`, or `invalid output`.
  Output text is never shown.
- Antigravity has one login, so the value carries no account binding. It lives
  in the in-process monitor only.

The pane, titled `Antigravity plan` (`Stale Antigravity plan` while stale),
starts with the state line used by the ChatGPT pane, then each group: its name,
then its `5h` and `weekly` windows in that order, each as percent used,
`100 × (1 − remaining_fraction)`, or percent left when
[`%`](monitor-accounts.md) chose it, with the bar and reset time of the other
panes. It uses the ChatGPT pane's compact lines when it lacks room. When groups
do not fit, the last line says how many were left out. A window whose
`reset_time` is the Unix epoch has no reset: it shows `-` for the reset and
never makes the value stale. The value is fresh while it was observed less than
15 minutes ago and no other window's reset has passed; otherwise the whole pane
is stale and shows no numbers.

Antigravity CLI 1.5.22 returned groups `Gemini Models` (Gemini 4 Neon, Carbon,
Hydrogen, and the orchestrators) and `Claude and GPT models`, each with a
`weekly` and a `5h` bucket, the `weekly` one first; an unused `5h` bucket had
`remaining_fraction` 1 and `reset_time` `1970-01-01T00:00:00Z`.

## When it runs

- Opening Usage, `r`, and every 5 minutes while Usage stays open start a refresh
  of every Claude profile, the ChatGPT subscription, and the Antigravity plan,
  on background threads. A refresh already running is not started again.
- A left click on the ChatGPT pane or the Antigravity pane focuses it and
  refreshes only that source. Clicks are ignored while a confirmation or other
  overlay is open. `Up` and `Down` move the focus through the Claude rows, then
  the ChatGPT pane, then the Antigravity pane. Profile actions (`Enter`, `l`,
  `d`, `s`) do nothing and their buttons are dim while a pane has the focus.
- A source (a Claude account, the ChatGPT subscription, or the Antigravity plan)
  is not asked again within 30 seconds of the start of its last attempt,
  measured on the monotonic clock, failed or not; an attempt cancelled when
  Usage closed does not count. `r` or a click within that time leaves the source
  as it is. Opening Usage is the exception for Claude: it asks every Claude
  profile again, also within that time, and also a profile last found signed out
  (owner, 2026-12-04). A result that arrives after Usage closed is discarded.
- At most two `/usage` children run at once, separate from the account details
  checks. Closing Usage cancels queued refreshes and stops the running
  children's process groups. When the monitor exits, it cancels them as shutdown
  starts and waits for the workers to stop their children before it returns.

## What the view shows

- A row being refreshed shows `refreshing` in place of its numbers. It does not
  keep its previous numbers, dimmed or otherwise, because they may no longer be
  current.
- A value shows its numbers and bars while it is fresh: observed less than 15
  minutes ago and with no reset passed. A value checked each frame that is no
  longer fresh shows `stale` with its age in yellow, and no percent or bar.
- A failed refresh shows `unknown` and the reason in dim text, and no older
  number.
- The status, `limited`, the `★` suggestion, the pane's total, and the
  confirmations for a profile change use the same fresh values and count each
  account once. Without a fresh value a profile is `unknown`.

## Evidence

- `claude -p /usage --output-format json` with `TZ=UTC` on Claude Code 2.1.333
  returned `Current week (all models): 94% used · resets Dec 1 at 1:59pm (UTC)`,
  `is_error` false, and `num_turns` 0. The program pairs `Current session` with
  `five_hour` and `Current week (all models)` with `seven_day`.
- With `--bare`, `/usage` showed only the session cost, because bare mode never
  reads the OAuth login.
