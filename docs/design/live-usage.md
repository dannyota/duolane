# Live plan usage

The in-process monitor's usage cards and Usage view ask each provider for the
current plan usage (owner, 2026-12-01). Re-reading only what the proxy had seen
on past requests would keep showing old numbers for an idle account, so the
proxy's record is only the [fallback](claude-proxy-reading.md) of a failed
Claude check, and is marked as such (owner, 2026-12-27).

## Approaches

- Fetch live usage, chosen. The Claude usage reader reads the access token under
  the [security exception](security.md#claude-usage-access). Claude Code owns
  login, refresh, and the fallback command.
- Hide old numbers, rejected: no new calls, but an idle account would show no
  number most of the time.
- Probe with a minimal message, rejected: always fresh, but every refresh spends
  quota on every account.

In the in-process monitor on Unix, the Claude and Codex
[usage cards](monitor.md#usage-cards), the Claude profile rows, and the ChatGPT
pane show live results. The proxy's record shows only after a failed Claude
check, whole and marked, as [proxy reading](claude-proxy-reading.md) defines,
and is never merged with a live result, so a value has one source and one
observation time. The proxy keeps recording `claude-usage.json` and the
[reported limits](monitor.md#reported-limits). `accounts list`, the `use` menu,
and the other monitors read those. The in-process monitor also reads the proxy's
in-memory [use times](claude-accounts.md#plan-usage), to choose which profile
its Claude card names.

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
  cancel the HTTP future when its attempt is cancelled, as
  [when it runs](#when-it-runs) defines. Inject a `hickory-resolver` resolver
  only into this client: its asynchronous DNS avoids an uninterruptible
  `getaddrinfo` task holding the per-attempt runtime open. Keep other clients'
  resolver behavior unchanged. Cancelling or timing out DNS must also finish
  runtime teardown; never detach a blocking lookup.
- Parse only HTTP 200 with a body that ends within 64 KiB and is a JSON object;
  another 2xx status or a body that is not an object fails as `not available`.
  `five_hour` and `seven_day` have finite `utilization` from 0 to 100, floored
  without scaling, and RFC 3339 `resets_at` or null. Allow null for zero use or
  an exhausted window; other resets must be after observation within five hours
  or seven days. Invalid or missing fields leave a window unknown. Ignore
  unknown fields and reject duplicate recognized keys. The answer is:
  - usage, when at least one window is valid;
  - [no limits reported](#no-limits-reported), when the object has no `error`
    key, its `type` is not `error`, and `five_hour` and `seven_day` are both
    present and `null`;
  - the [usage command](claude-usage-command.md), once in the same attempt, when
    no window is valid and each of `five_hour` and `seven_day` is absent or
    `null`, with at least one absent;
  - a failure, `not available`, otherwise, so a recognized key that is present
    but invalid never reads as no limits.
- On HTTP 429, a rejected `anthropic-ratelimit-unified-5h-status` or
  `anthropic-ratelimit-unified-7d-status` identifies an exhausted window. The
  unified status `rejected` with a `five_hour` or `seven_day` representative
  claim also identifies the window. Show 100% used for each confirmed window. A
  429 that identifies no window limits the usage endpoint, not the account: it
  fails as `check throttled`, with the seconds of a single valid `retry-after`,
  at most one hour, and runs no fallback, because the command asks the same
  endpoint. A fresh 100% reading marks the profile `limited` and excludes it
  from the switch suggestion even if Claude supplies no reset time.
- An absent, unsupported, inaccessible, expired, or expiry-unknown credential,
  missing scope, HTTP 401, or an answer whose window keys are missing as above
  runs the [usage command](claude-usage-command.md) once for the same profile.
  Claude Code may refresh its own login. Never retry HTTP in that attempt. HTTP
  403 fails as `access disabled` without fallback, as one organization refused
  Claude Code subscription requests on 2026-12-08 (owner, 2026-12-09). duolane
  reads no 403 body, so the label also covers a 403 from anything else on the
  way. Before it reports `access disabled`, the attempt re-reads the credential
  and checks the account again as a value would; if either changed, it fails as
  `not available` instead. Cancellation, unsafe paths, changed identity,
  redirects, other HTTP errors, malformed output, and oversized bodies fail
  without fallback. Errors and bodies never reach logs, captures, or terminal
  output.

The [usage command](claude-usage-command.md) owns the fallback: the command, its
child process, the cleanup of the project folder it leaves, and how its output
is read.

- A failed refresh has one fixed reason: `signed out` when the account details
  check for the same refresh reports the profile signed out, `timed out`,
  `access disabled` for HTTP 403, `check throttled` for a 429 that identifies no
  window, or `not available` for every other failure, including malformed
  output, a recognized field that is present but invalid, and other HTTP errors.

### No limits reported

Some plans report no limit window (owner, 2026-12-08). Only the HTTP answer
above and the command answer the
[usage command](claude-usage-command.md#reading-the-result) defines read as
`no limits reported`. Every other answer without a valid window fails, apart
from the HTTP answer with missing window keys, which runs the command. A no
limits answer is a result, not a failure. It is bound to its account like any
value, its observation time is when HTTP or the command returned, and it goes
stale by the 15 minute rule. The views show it as
[what the view shows](#what-the-view-shows) defines. An HTTP answer of no limits
ends the attempt without the command.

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
  after the last step. A window whose reset has passed by then is dropped, and
  an answer left with no window fails as `not available`, never
  `no limits reported`. A login changed outside duolane, such as `/login` inside
  Claude Code, and changed back between the two checks is not detected.
- When the first check reports the profile signed out, the refresh ends at once
  as `signed out`. Its cooldown is kept per profile, because no account is
  known. So is that of a refresh that fails before the account's attempt starts.
- When newer account details report a profile signed out, its value and account
  are dropped and it reads `unknown · signed out`, as after its own check. When
  they report a login for a signed-out profile, or another account, it is
  checked again. Details that arrive while its refresh waits or runs are
  compared when that refresh ends, so one request makes one check.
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
holds, the way the Codex CLI does. The monitor asks for each ChatGPT account
with this call; [Monitor Codex accounts](monitor-codex-accounts.md#live-usage)
then owns which login a call uses, when, and which row shows the value.

- It calls only when the `chatgpt` Codex source is enabled and the Codex base
  URL is on `https://chatgpt.com/backend-api` (port 443); both are checked
  before any credential is read, and a custom base URL has no live usage. For
  the login in use it then reads the Codex login through the auth manager, so
  the first refresh works before any Codex request. The live call never changes
  the proxy's account binding, its generation, or its reported limits. The
  request is `GET https://chatgpt.com/backend-api/wham/usage`, a fixed URL, with
  the same `Authorization`, `ChatGPT-Account-Id`, and `User-Agent` headers as a
  Codex request, through the proxy's HTTP client with redirects off. It has 10
  seconds. Only a successful status is parsed, and the body must end within 64
  KiB; a larger body fails the refresh. An OpenAI API key is never used.
- `rate_limit.primary_window` and `rate_limit.secondary_window` each give
  `used_percent` (0 to 100), `limit_window_seconds`, and `reset_at` in Unix
  seconds. Invalid or missing fields leave that window unknown, as for a
  [reported limit](monitor.md#reported-limits).
- The value keeps the account of the login used for the call. The pane shows it
  only while the proxy's current Codex account, read without changing it, is the
  same account or not yet known; otherwise the pane and the Codex card show no
  value until the next refresh. A response that returns after shutdown started
  is discarded. The value lives in the in-process monitor only and never enters
  the monitor snapshot.

The field names and the Unix-seconds conversion come from the open-source Codex
CLI: `codex-rs/codex-backend-openapi-models` (`rate_limit_window_snapshot.rs`,
`rate_limit_status_details.rs`), the path rule in
`codex-rs/backend-client/src/client/rate_limit_resets.rs`, and the conversion in
`codex-rs/backend-client/src/client.rs`. OpenAI does not document the endpoint.

## Antigravity plan

One bridge-wide coordinator runs `agy usage --json` for the
[bridge screen](agy-screen.md#plan-usage), the
[quota tool](agy-compatibility.md#quota-tool), and task confirmation. The
command reports quota without starting a model turn. Headless bridges never
poll. They run only on demand for the quota tool and task confirmation. Proxy
monitors never run this check.

- Extend the existing runner. Launch the bridge's trusted `agy` from an empty
  private directory with standard input and error closed, its own process group,
  and the allowlisted `agy` environment. Antigravity owns login. DuoLane never
  reads its credentials. At most one quota child runs across all consumers.
  Acquire one shared bridge process slot or return `process limit reached`. Hold
  it until the child group is reaped. The child has 10 seconds and at most 64
  KiB of stdout through EOF. Kill and reap its group on expiry, at byte 65,537,
  or on bridge shutdown. Never log child output or add it to the proxy monitor
  snapshot.
- Require exit 0, one JSON object with `status` `SUCCESS`, integer `num_turns`
  0, and an array at `command.data.groups`. If `command.name` is present, it
  must be `usage`. Read only the first eight groups and the first four buckets
  per group. Keep names of 1 to 64 UTF-8 bytes without control or format
  characters, skipping invalid names and excluding duplicate names. If no group
  remains, fail as `invalid output`. Preserve informational groups with no
  buckets. Accept window names of 1 to 32 ASCII letters, digits, `_` or `-`;
  skip invalid or duplicate windows. Store a numeric `remaining_fraction` from 0
  to 1 and an RFC 3339 `reset_time` in UTC independently. Missing or invalid
  values and the Unix epoch reset become null. Ignore descriptions, response
  text, and unrelated fields.
- Consumers join an in-flight refresh and receive its outcome. The bridge fixes
  its `agy` path at startup, and Antigravity has one login, so the quota belongs
  to the account and not to a binary version. The bridge observes no
  authentication rebind, and the usage JSON names no account, so a reply cannot
  be matched to the account of an ACP turn. A re-login can show the previous
  account's quota for at most one 15-second cache period. Task confirmation
  never uses a read that started before its `end_turn` receipt: it waits for
  such a read to finish and then starts or joins a later one. Explicit MCP quota
  reads may reuse a successful snapshot for 15 seconds after receipt, or until
  the first future reset, whichever comes first. The coordinator keeps the start
  and the result of the last attempt in one record. The screen applies the two
  limits of [when it runs](#when-it-runs) to that record, whichever consumer
  started the attempt, and keeps its own display age and 5 minute schedule. A
  failed attempt never returns an older quota value as its result. A caller that
  stops waiting detaches without cancelling other consumers. A request must
  await reaping before another quota process can start. Keep snapshots only in
  bridge memory.
- Expose fixed failures to the screen and as MCP tool errors: `timed out`,
  `failed` (start or nonzero exit), `output too large`, `invalid output`, and
  `process limit reached`. No error contains child output. Task confirmation
  maps reader failures to `quota_unconfirmed` as its design specifies.

The pane, titled `Antigravity plan` (`Stale Antigravity plan` while stale),
starts with the state line used by the ChatGPT pane, then each group: its name,
then its `5h` and `weekly` windows in that order, each as percent used,
`100 × (1 − remaining_fraction)`, or percent left when
[`%`](monitor-accounts.md) chose it, with the bar and reset time of the other
panes. It uses the ChatGPT pane's compact lines when it lacks room. When groups
do not fit, the last line says how many were left out. Filter names through the
shared terminal text filter and cut them to 32 cells with an ellipsis. A missing
reset shows `-` and never makes the value stale. The display stays fresh for 15
minutes from receipt or until a shown window resets, whichever comes first.
After that the pane shows its age without numbers. These display rules do not
alter the quota data returned to MCP or used for confirmation.

Antigravity CLI 1.5.22 returned groups `Gemini Models` (Gemini 4 Neon, Carbon,
Hydrogen, and the orchestrators) and `Claude and GPT models`, each with a
`weekly` and a `5h` bucket, the `weekly` one first; an unused `5h` bucket had
`remaining_fraction` 1 and `reset_time` `1970-01-01T00:00:00Z`.

Test a TUI refresh, quota call, and candidate confirmation overlapping one fake
child. Verify one process slot and one result, and that the turn has freed its
ACP slot. Test an exhausted process pool, invalid `SUCCESS` or `num_turns`, a
hung or oversized child, and a headless bridge that only fetches on demand.

## When it runs

Each screen keeps its [usage cards](tui-layout.md#usage-cards) current while it
is up, and asks for more only while its usage details are open.

- A refresh starts when the screen starts, on `r`, on a card's
  [refresh button](tui-layout.md#refresh-button), and when the usage details
  open. It runs on background threads, and a source already being refreshed is
  not started again.
- Each source keeps its own next-due time, 5 minutes after the start of its own
  last attempt, and is refreshed when that time comes while it is a source. A
  refresh of one source never moves another's due time.
- On the proxy monitor the card sources are the Claude profile the Claude card
  names and the ChatGPT subscription. While the details are open every Claude
  profile is a source too: opening them and `r` in them ask every profile and
  the ChatGPT subscription. `r` on Overview asks both card sources; the Claude
  card's button asks its profile and the Codex card's button the ChatGPT
  subscription. When the profile the Claude card names changes, a refresh of the
  new profile starts at once.
- On the bridge the one source is the Antigravity plan. Its timed refresh is
  skipped while 40 or more of the 50 process slots are reserved, and it is due
  again 5 minutes later. The other triggers still run, and fail as
  `process limit reached` when no slot is free.
- A left click on the proxy monitor's plain ChatGPT pane in Usage focuses it and
  refreshes only that source. `Up` and `Down` move the focus through the Claude
  rows, then that pane. Profile actions (`Enter`, `l`, `d`, `s`) do nothing and
  their buttons are dim while the pane has the focus. With the ChatGPT accounts
  table, a click refreshes nothing, and
  [layout and focus](monitor-codex-accounts.md#layout-and-focus) owns focus and
  keys. Clicks are ignored while a confirmation or other overlay is open.
- A refresh the user asks for makes a new provider call for each source it
  covers: `r`, every [refresh button](tui-layout.md#refresh-button), a click on
  the plain ChatGPT pane, and opening the usage details. If the source's last
  attempt started less than 5 seconds ago, or is still running, the request
  joins it: it shows that attempt's result and starts no second call, so a held
  key cannot flood a provider. An older result never answers a request. Profiles
  on one account share one call for one request. A failed or signed out source
  is asked again under the same rule. The same limit replaces the
  [wait after an unread login](monitor-codex-accounts.md#live-usage) for a
  request (owner, 2026-12-26).
- A request is never dropped without an effect. One that cannot run yet is kept
  and runs once: for a profile that an account action or a session switch holds,
  when the profile is free; for an attempt that a terminal handoff cut off, when
  the monitor owns the terminal again; for one that a replaced profile directory
  cut off, at once; and for a ChatGPT call beyond the two-call limit, when a
  slot frees (owner, 2026-12-26). It shares the call its own request already
  made for the same account. It ends without a call only when its source is
  removed, can no longer be asked, or is no longer shown.
- A sign-in that completes, `l` or `a` of either provider, is a user's request
  for that one account. It runs when the monitor owns the terminal again, waits
  for neither limit, and never joins an attempt from before the sign-in, because
  the login may differ. One sign-in makes one call. A failed or cancelled
  sign-in is no request (owner, 2026-12-26).
- An automatic refresh does not ask a source (a Claude account, the ChatGPT
  subscription, or the Antigravity plan) again within 30 seconds of its last
  attempt's start, failed or not. It is one that starts from a due time, a
  screen start, a changed card profile, a roster change, or the end of a
  terminal handoff. A source without a result, because it is new, its attempt
  gave none, or its result was cut off or discarded, is due as soon as this
  limit allows.
- After `check throttled` with a `retry-after`, no automatic refresh asks that
  Claude account before that time has passed since the attempt started. A
  refresh the user asks for always asks (owner, 2026-12-27).
- Both times are measured on the monotonic clock. An attempt cancelled when the
  details closed does not count.
- At most two Claude attempts cover lookup, HTTP, and fallback, separate from
  account checks. Poll cancellation within 50 ms, with no detached blocking HTTP
  or Keychain work.
- Closing the proxy monitor's details cancels the queued and running attempts
  for Claude accounts other than the one the Claude card shows, cancels their
  HTTP, kills and reaps their child groups, and discards their results. Attempts
  for the card's profile and account and for the ChatGPT login in use go on, and
  their results reach the cards. Closing the bridge's details cancels nothing.
- Before an [account action](monitor-accounts.md#account-actions) (`login`,
  `remove`, or `switch`) or a
  [session switch](monitor-accounts.md#switch-a-session-in-place) takes a
  profile's lock, the monitor cancels any live usage attempt on that profile,
  kills and reaps its child group, and joins it, so a shared lock held for usage
  never delays the exclusive one.
- During a terminal handoff every live usage worker is cancelled and every due
  time pauses. When the monitor owns the terminal again, the due times resume
  and a refresh of the open view's sources starts: the card sources on Overview,
  and every source Usage shows while it is open.
- Shutdown cancels every attempt, kills and reaps every child group, and joins
  the workers; a [forced quit](dashboard-exit.md) does not wait. A result that
  arrives after shutdown started is discarded.

## What the view shows

- A row or pane in the usage details that is being refreshed, or whose request
  waits to run, shows `refreshing` in place of its numbers. It does not keep its
  previous numbers, dimmed or otherwise, because they may no longer be current.
- A usage card is the exception, as its own rule: while its source refreshes or
  waits, a card whose value is still fresh keeps its numbers and shows `[↻ …]`
  on its button. A card without a fresh value shows `refreshing`. Every other
  state shows on a card as below.
- A value shows its numbers and bars while it is fresh: observed less than 15
  minutes ago and with no reset passed. A value checked each frame that is no
  longer fresh shows `stale` with its age in yellow, and no percent or bar.
- A fresh [no limits reported](#no-limits-reported) result shows
  `no limits reported` in dim text, with no percent or bar, and its age where
  the age of a value shows.
- A failed refresh shows `unknown` and the reason in dim text, and no older live
  number. A Claude profile with a [proxy reading](claude-proxy-reading.md) shows
  that instead, marked `proxy <age>`.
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
- The [usage command](claude-usage-command.md#evidence) records what the command
  printed, including the `team` and `max` observations of 2026-12-08.
- On 2026-12-09 the in-process monitor showed both windows for two `team`
  accounts and for a `max` account whose five hour window was not open, and
  `unknown · not available` for three other `team` accounts. For those three,
  Claude Code 2.1.339 `/usage` printed the subscription line with no window
  line. The HTTP status behind `not available` was not read, because duolane
  never logs it; the organization of one of them had rejected Claude Code
  subscription requests with HTTP 403 the day before.
- The HTTP body of a `team` account without windows is unverified. The HTTP
  [no limits](#no-limits-reported) rule therefore needs both window keys present
  and `null`; a response that dropped or renamed them reaches the command
  instead of reading as no limits.
