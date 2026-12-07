# Live plan usage

The in-process monitor's Usage view asks each provider for the current plan
usage and never shows a number that is no longer current (owner, 2026-12-01).
Before this, Usage only re-read what the proxy had seen on past requests, so an
idle account kept showing old numbers.

## Approaches

- Fetch live usage, chosen. The Claude usage reader reads the access token under
  the [security exception](security.md#claude-usage-access). Claude Code owns
  login, refresh, and the fallback command.
- Hide old numbers, rejected: no new calls, but an idle account would show no
  number most of the time.
- Probe with a minimal message, rejected: always fresh, but every refresh spends
  quota on every account.

In the proxy Usage view, the Claude profile rows and the ChatGPT pane show only
live results. They no longer merge the proxy's record, so a value has one
source, one observation time, and one account. The proxy keeps recording
`claude-usage.json` and the [reported limits](monitor.md#reported-limits);
`accounts list`, the `use` menu, the Overview lane cells, and the attached and
demo monitors keep reading those as before.

## Claude profiles

Each refresh first checks the profile's account, then tries
`GET https://api.anthropic.com/api/oauth/usage`, with no query or body. Send
`Authorization: Bearer <accessToken>`, `anthropic-beta: oauth-2025-04-20`,
`Content-Type: application/json`, `Accept: application/json`, and duolane's
`User-Agent`, plus normal HTTP transport headers such as `Host`. Never forward
inbound or inherited authentication headers. The access token must have
`user:profile` scope. No model runs.

- Use a dedicated `tls::client_builder` client with redirects, retries, cookies,
  decompression, and environment proxies disabled; ignore provider URL settings.
  Mark authorization sensitive. Connect within 5 seconds, finish within 10;
  cancel the HTTP future when Usage closes or shutdown starts. Inject a
  `hickory-resolver` resolver only into this client: its asynchronous DNS avoids
  an uninterruptible `getaddrinfo` task holding the per-attempt runtime open.
  Keep other clients' resolver behavior unchanged. Cancelling or timing out DNS
  must also finish runtime teardown; never detach a blocking lookup.
- Parse only a successful response ending within 64 KiB. `five_hour` and
  `seven_day` have finite `utilization` from 0 to 100, floored without scaling,
  and RFC 3339 `resets_at` or null. Allow null for zero use or an exhausted
  window; other resets must be after observation within five hours or seven
  days. Invalid or missing fields leave a window unknown. Fail when neither
  window is valid; ignore unknown fields and reject duplicate recognized keys.
- On HTTP 429, a rejected `anthropic-ratelimit-unified-5h-status` or
  `anthropic-ratelimit-unified-7d-status` identifies an exhausted window. The
  unified status `rejected` with a `five_hour` or `seven_day` representative
  claim also identifies the window. Show 100% used for each confirmed window. A
  generic 429 leaves usage unknown. A fresh 100% reading marks the profile
  `limited` and excludes it from the switch suggestion even if Claude supplies
  no reset time.
- An absent, unsupported, inaccessible, expired, or expiry-unknown credential,
  missing scope, or HTTP 401 runs the command below once for the same profile.
  Claude Code may refresh its own login. Never retry HTTP in that attempt.
  Cancellation, unsafe paths, changed identity, redirects, other HTTP errors,
  malformed output, and oversized bodies fail without fallback. Errors and
  bodies never reach logs, captures, or terminal output.

The fallback runs Claude Code's own `/usage` command in print mode:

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
  without the authentication override variables, without
  `DUOLANE_OPENAI_API_KEY`, and without `CLAUDE_CODE_PROJECT_DIR_NAME`, its own
  process group, and a cancel flag instead of a signal handler. For `default`
  the runner removes an inherited `CLAUDE_CONFIG_DIR`, so it reads `~/.claude`.
  The child runs from a fresh, canonicalized empty private directory
  (`duolane-usage-<uuid>`) and has 60 seconds for its whole life. Its standard
  output must reach end of file within 64 KiB; byte 65,537 fails the refresh and
  discards everything read. Its output is never logged.
- Even with `--no-session-persistence`, Claude Code leaves an empty
  `<config>/projects/<temp-dir-name>/memory/` directory on every run. After the
  child exits or is killed and reaped (on success, failure, timeout, or
  cancellation), the probe removes the exact project folder it created when it
  holds nothing but an empty `memory/` directory:
  - Derive `<temp-dir-name>` from the canonical temporary working directory
    using
    [Claude Code's project folder rule](https://code.claude.com/docs/en/sessions#where-transcripts-are-stored)
    (replace non-alphanumeric ASCII characters with `-`). Skip cleanup when the
    canonical path is non-ASCII or longer than 200 bytes.
  - Locate the `projects/` directory without following arbitrary symlinks: for
    `default`, open checked `<canonical-home>/.claude/projects` (using the path
    terms in [shared session data](shared-session-data.md#shared-items)) with
    `O_NOFOLLOW`; for a named profile, inspect `<profile>/projects` with
    `O_NOFOLLOW` and use it if it is a real checked directory, or if it is an
    owner-owned symlink whose literal target equals
    `<canonical-home>/.claude/projects`, open
    `<canonical-home>/.claude/projects` independently through checked traversal
    with `O_NOFOLLOW`. Any other symlink target, missing directory, or unsafe
    path skips cleanup.
  - Under that checked `projects/` handle, open `<temp-dir-name>` with
    `O_NOFOLLOW | O_DIRECTORY`, check owner,
    [safe mode](security.md#local-paths), and ACLs, and confirm it holds nothing
    except one entry named `memory`. Open `memory` with
    `O_NOFOLLOW | O_DIRECTORY`, run the same checks, confirm it has zero
    entries, and remove `memory` then `<temp-dir-name>` with
    `unlinkat(..., REMOVEDIR)`. Never follow links inside `projects/` and never
    delete any file or non-empty directory.
  - Cleanup is best effort: failure never masks a usage result and never logs
    paths or output. One-time cleanup of historical `*-duolane-usage-<uuid>`
    folders from earlier versions is out of scope, so duolane never scans or
    deletes pre-existing directories under `~/.claude/projects/` that the
    current probe did not create.
  - Required hermetic tests (temp dirs, fake `claude`, never touching real
    `~/.claude`): strip `CLAUDE_CODE_PROJECT_DIR_NAME` from the probe child
    environment; remove the exact `<config>/projects/<temp-dir-name>/` when it
    holds only an empty `memory/` for both `default` and a named profile linked
    to `<canonical-home>/.claude/projects`; leave it untouched when `memory/` is
    non-empty, another entry exists beside `memory/`, either directory is a
    symlink, or `<profile>/projects` points elsewhere.
- The result counts only when the child exits 0 and its JSON has `is_error`
  false, `num_turns` 0, and a string `result`, so text from a model turn is
  never read as a usage report. In that text duolane reads whole lines of the
  forms below; nothing else is parsed.
  - `Current session: N% used · resets <time> (UTC)` or
    `Current session: N% used · resets <date> at <time> (UTC)` for the five hour
    window, or `Current session: N% used` when no window is open, which has no
    reset.
  - `Current week (all models): N% used · resets <date> at <time> (UTC)` for the
    seven day window, or `Current week (all models): 100% used` when the
    exhausted window has no reset time.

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
  refresh holds it through the
  [account details](claude-accounts.md#account-details) check, HTTP or fallback,
  and the check again. Recheck the full directory identity before and after;
  `default` has no lock. Direct mode requires status `authMethod` `claude.ai`,
  `apiProvider` `firstParty`, and `configDirectory` equal to the checked path.
  Missing metadata uses the command; mismatches fail. Re-read the same
  credential source after HTTP success; a changed access token discards the
  result. Recheck account/directory before fallback; only Claude Code refreshes
  tokens.
- The value is kept only if both checks report the same email and organization.
  Its observation time is when HTTP or the command returned; check resets again
  after the last step. A login changed outside duolane, such as `/login` inside
  Claude Code, and changed back between the two checks is not detected.
- When the first check reports the profile signed out, the refresh ends at once
  as `signed out`. Its cooldown is kept per profile, because no account is
  known.
- After the first check, the account is marked as refreshing before a child is
  scheduled, so profiles that hold the same account start one attempt and share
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
- The cooldown starts once per account before credential lookup or command
  spawn, measured on a monotonic clock. Fallback stays in that same attempt.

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

The interactive `duolane agy serve` dashboard shows Antigravity plan usage.
Press `u` to open Usage, `r` to refresh, and `Esc` to return to the dashboard.
The bridge runs `agy usage --json`, which reports quota without starting a model
turn or spending tokens. Headless bridges and proxy monitors never run this
check.

- The child runs from an empty private directory, with standard input and error
  closed, its own process group, and the environment the bridge gives its `agy`
  children ([Antigravity design](antigravity.md)); duolane never reads
  Antigravity credentials. At most one `agy usage` child runs at a time. It
  holds a bridge process slot until its group is reaped. It has 10 seconds for
  its whole life. Its standard output must reach end of file within 64 KiB; byte
  65,537 fails the refresh and discards everything read. The process group is
  killed and reaped at the deadline, on that byte, when Usage closes, and when
  the bridge exits. Its output is never logged and never enters the monitor
  snapshot.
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
  could not start or exited non-zero), `output too large`, `invalid output`, or
  `process limit reached` when the bridge has no free slot. Output text is never
  shown.
- Antigravity has one login, so the value carries no account binding. It lives
  in the bridge TUI only.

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
  of the sources shown in that TUI on background threads. A refresh already
  running is not started again.
- A left click on the proxy monitor's ChatGPT pane focuses it and refreshes only
  that source. Clicks are ignored while a confirmation or other overlay is open.
  `Up` and `Down` move the focus through the Claude rows, then the ChatGPT pane.
  Profile actions (`Enter`, `l`, `d`, `s`) do nothing and their buttons are dim
  while a pane has the focus.
- A source (a Claude account, the ChatGPT subscription, or the Antigravity plan)
  is not asked again within 30 seconds of the start of its last attempt,
  measured on the monotonic clock, failed or not; an attempt cancelled when
  Usage closed does not count. `r` or a click within that time leaves the source
  as it is. Opening Usage is the exception for Claude: it asks every Claude
  profile again, also within that time, and also a profile last found signed out
  (owner, 2026-12-04). A result that arrives after Usage closed is discarded.
- At most two Claude attempts cover lookup, HTTP, and fallback, separate from
  account checks. Closing Usage cancels queued work and HTTP, kills and reaps
  child groups; shutdown joins workers. Poll cancellation within 50 ms, with no
  detached blocking HTTP or Keychain work.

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

- Public Claude Code 2.1.337 binary `~/.local/share/claude/versions/2.1.337`,
  SHA-256 `75b51a9f6ec341865954479a8ea2096e4831222816712b51bb32ace1ee45657f`:
  `yt`/`bt` (byte 332695369), `tn` (`chunk-vzc8ps74.js`), and the `/usage`
  renderer (363189887) verify the endpoint, OAuth headers, windows, and reset
  strings. `n7o` (332691060) renders percent. The same binary reads the
  per-window status and reset headers at byte 332708933, and the unified status
  and claim at byte 332711612. This API is undocumented.
- Owner measurements put `/usage` at 20–42 seconds and auth status below one
  second. Direct HTTP latency and live cross-platform lookup remain unmeasured;
  this design promises no subsecond refresh.
- `claude -p /usage --output-format json` with `TZ=UTC` on Claude Code 2.1.333
  returned `Current week (all models): 94% used · resets Dec 1 at 1:59pm (UTC)`,
  `is_error` false, and `num_turns` 0. The program pairs `Current session` with
  `five_hour` and `Current week (all models)` with `seven_day`.
- With `--bare`, `/usage` showed only the session cost, because bare mode never
  reads the OAuth login.
- Local observation: running `claude -p /usage --no-session-persistence` from a
  temporary directory leaves an empty
  `<config>/projects/<temp-dir-name>/memory/` folder on each run; 227 such
  folders accumulated under `~/.claude/projects/` from the default login before
  cleanup was designed.
