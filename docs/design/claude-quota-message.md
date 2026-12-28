# Claude quota message

Anthropic's usage endpoint can refuse to answer while the account works. When
that happens to a refresh the user asked for, duolane sends one very small
message from that account through its own proxy, because the answer to a message
carries the current limits (owner, 2026-12-28).

[Live usage](live-usage.md) owns the refresh, its account binding, and its
limits. [Claude proxy reading](claude-proxy-reading.md) owns how the numbers
show.

## Approaches

- Send the message only after the endpoint refused, chosen. It costs about 650
  Haiku tokens, and nothing on an account that has reached its limit.
- Send it on every refresh, rejected: opening Usage and the 5 minute timer would
  spend quota on every account.
- Wait until the endpoint answers again, rejected: it refused for up to an hour,
  and the user asked for the number now.
- Send the message from duolane with the access token, rejected: the
  [security exception](security.md#claude-usage-access) covers reading usage
  only, and a message must come from Claude Code itself.

## Short refusals

The endpoint sometimes refuses for a moment only. An HTTP 429 that identifies no
exhausted window is asked again once in the same attempt, on every trigger, when
it has no `retry-after` or a single valid one of at most 5 seconds. The wait is
the `retry-after`, and at least 1 second. It ends within 50 ms of a
cancellation. The second answer is read like a first one, with its own
`retry-after`, but is never asked again. A longer, repeated, or malformed
`retry-after` is not asked again.

## Permission

A request carries permission to send a message for each account it covers when
it comes from `r`, a `Refresh` button or footer hint, or a Claude card's refresh
button, also the shared one of the one line band. Opening the usage details, a
sign-in, the 5 minute timer, and every automatic refresh carry none.

- The attempt decides once whether to send, and uses up its permission by
  deciding, whatever the decision. So a request that an account action, another
  profile's end, or a terminal handoff makes run again after that sends no
  second message, for any profile it covers. Until a new permitted request comes
  at least 5 seconds after the decision, the rerun counts as an attempt that had
  a permission.
- A permitted request that joins a running attempt gives it its permission. An
  attempt that decided with a permission absorbs every later one. When an
  attempt that decided without one gets it too late and ends as
  `check throttled`, the account is asked again at once with it, one time.
- A permitted request does not join a finished attempt that ended as
  `check throttled` and never had a permission, even within 5 seconds. So `r`
  right after opening Usage works, and a held `r` still joins.
- A sign-in, another account, a replaced profile directory, or a terminal
  handoff drops the permission. The request itself still runs again as
  [live usage](live-usage.md#when-it-runs) defines.

## When a message is sent

An attempt that ended as `check throttled`, after the retry above, and has
permission sends one message when all of these hold. Otherwise it ends as
`check throttled`.

- This process serves the [intercept listener](intercept.md#listener). Without
  it the proxy cannot see the answer.
- The [routing setting](architecture.md#routing) sends Claude names to Claude.
- The account has no proxy reading from the last 60 seconds, under any profile
  known to hold it. A newer one already shows, with its age.
- The wrapper's [check of settings](shared-claude-config.md#wrapper-environment)
  other than the user's finds nothing that could route the message elsewhere.

The [account check](live-usage.md#account-binding) then runs again, and ends the
attempt with its own failure if the login changed. The attempt keeps its place
among the two Claude attempts and the profile's shared lock until the message
ends. Profiles on one account share the attempt.

A message starts the account's five hour window when none is open, and its seven
day window when the last one has reset. The owner accepted this.

## The message

```bash
claude -p "Reply with: ok" --model haiku --safe-mode --effort low --tools "" \
  --system-prompt "Reply with: ok" --output-format json \
  --no-session-persistence --strict-mcp-config --setting-sources "" \
  --settings '{"disableAllHooks":true}'
```

It runs in the private directory, process group, time limit of 60 seconds, and
project folder cleanup of the
[usage command](claude-usage-command.md#child-process). Its output is discarded,
and its exit code decides nothing. User settings do not load, so they cannot
name another login, model, or proxy. The environment holds only:

- `HOME`, `USER`, `LOGNAME`, `PATH`, and `TMPDIR` from duolane, and
  `CLAUDE_CONFIG_DIR` for a named profile. `CLAUDE_CODE_PLUGIN_CACHE_DIR`
  follows the [plugin folder](shared-claude-config.md#plugins) rule, where an
  inherited value wins.
- `HTTPS_PROXY` and `https_proxy`, which name this process's listener with the
  profile tag, `default` included, and a message id. The port and the password
  come from the running listener.
- `NODE_EXTRA_CA_CERTS`, `CLAUDE_CODE_GZIP_REQUEST_BODIES`, `NO_PROXY`, and
  `no_proxy` with the values of the
  [intercept environment](intercept.md#environment).
- `CLAUDE_CODE_MAX_RETRIES` and `MAX_THINKING_TOKENS` as `0`, and
  `CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC` as `1`.

## How the proxy recognizes it

- The message id is a random id in the `<launch-id>` form of the listener's user
  names. The process keeps it in memory with the profile from before the child
  starts until the child is reaped. No file holds it.
- For each known id the proxy forwards one `POST /v1/messages`, over all its
  connections, and only for that id's profile. It refuses the request with HTTP
  400 when it would take another route than Claude's, and refuses every further
  Messages or token counting request the same way, whatever Claude Code retries.
  Other paths are relayed as usual.
- The proxy records the limits of the answer like those of any response, and
  keeps its upstream status and whether it had a window. It does not count the
  message as a [use](claude-accounts.md#plan-usage), so the Claude card never
  moves to a profile because of it. The session recorder skips it.
- The request shows in the monitor's request list like any other, so what
  duolane spends is visible.

## Result

- Upstream answered HTTP 403: the attempt fails as `access disabled`, after the
  checks [live usage](live-usage.md#claude-profiles) runs for its own 403.
- Any other answer with a window: the attempt ends as `check throttled`, and the
  profile shows the new proxy reading. An account at its limit answers HTTP 429
  with its windows, which is a reading too.
- Anything else, including no answer in time: `check throttled`, with the
  earlier reading if there is one.

`access disabled` says more than a refused check. It belongs to the account: a
later attempt that ends as `check throttled` leaves it in place, whichever
profile led either attempt. A profile that signs in, changes its account, or has
its directory replaced loses it, and the account keeps it while another profile
that holds the account was last told it, even if a check of that profile is
running or was cut off. A proxy reading of the account that is newer than the
`access disabled` result shows in its place as soon as it is recorded, as after
`check throttled`. An attempt that is cut off changes nothing. Any other result
replaces it. The `retry-after` still holds automatic refreshes back.

## Evidence

Claude Code 2.1.358, 2026-12-28, on the owner's `team` profiles and one
`max_20x` profile:

- `/usage` on one profile got HTTP 429 at 13:30:29 UTC, and its debug log said
  `not asking again for 1s`. At 13:30:55 the same command got HTTP 200 with both
  windows. The header behind the 1 second was not read. Four other profiles got
  HTTP 429 with about 3600 seconds, counting down over four tries in a minute.
- The command above, with the environment above except `LOGNAME`, `TMPDIR`, and
  the plugin folder, cost 646 input and 4 output tokens, reported as $0.00013,
  and took 1 second. Without `--safe-mode` and `--setting-sources ""` it cost
  3416 input tokens. The proxy recorded both windows from the answer, and the
  five hour window of the idle account opened.
- An account at its weekly limit answered HTTP 429, cost 0 tokens, and the proxy
  recorded 100% for the week.
- A profile shown as `limited` from an old reading answered HTTP 403
  `oauth_not_allowed_for_organization`.
- One run of this implementation at 16:01 UTC, over nine profiles. Opening Usage
  sent nothing. One `r` then sent five messages, all on the Claude route.
  Anthropic answered each with HTTP 403
  `OAuth authentication is currently not allowed for this organization` and 0
  tokens. Six rows read `access disabled`; two of them already did from the
  usage check alone, before any message. The log does not name the profile of a
  message. No account got an answer with limits in this run, so that case rests
  on the measurements above.
- With a toy key and local listeners, a proxy in the user settings `env`
  replaced the one of the process, and with `--setting-sources ""` it did not.
  The [CLI reference](https://code.claude.com/docs/en/cli-reference) lists the
  flag, but its empty value was only observed.
