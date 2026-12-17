# Antigravity compatibility

These observations and compatibility rules supplement the
[bridge design](antigravity.md).

## Quota notices

Antigravity 1.5.32 sent `end_turn` after a warning line beginning
`⚠ Individual quota reached` for Gemini 4 Neon, sometimes after hundreds of tool
updates and earlier agent text. A Claude Opus 5.5 warning began
`⚠ 5-hour third-party usage limit reached`. Both included a reset countdown.
DuoLane 0.26.0 reported both as completed in the observed run.

For each ACP prompt, retain a separate 1 KiB UTF-8 tail of agent message text
across chunks. Consider only the final complete nonblank line after trimming
horizontal whitespace. The line must start with `⚠` (optional variation
selector), contain `quota` or `usage limit` followed by `reached` or
`exhausted`, and end in a `Resets in` clause. Accept one or more of hours,
minutes and seconds in order, each as ASCII digits and its `h`, `m` or `s`
suffix, with an optional final period. Match words case-insensitively. A partial
line, a quote prefix, a tool title, and a warning followed by another agent text
line do not qualify. Earlier text, non-text updates and tool activity leave the
tail usable. Ignore the wording of the upgrade or model advice. Keep this tail
independent of the 64 KiB result bound and reset it for each review
continuation.

Check a candidate only for an otherwise successful `end_turn`, using the model
confirmed when the prompt was sent. Share a live quota refresh as described
below. Consider buckets in that model's group with an exact zero
`remaining_fraction` and a `reset_time` still in the future. Match a named
window (`5-hour` to `5h`, `weekly` to `weekly`) and require the third-party
group when the warning says `third-party`. If several buckets match, choose the
reset nearest the countdown added to the wall clock at receipt of `end_turn`.
Ties leave the window unconfirmed. The countdown never supplies a reset
timestamp.

On confirmation publish terminal `status: failed`,
`stop_reason: quota_exhausted`, and `quota: {group, window, reset_time}`. If
usage fails, times out, is incomplete, or disagrees, publish `failed` with
`stop_reason: quota_unconfirmed` and omit `quota`. Preserve the bounded result
and `result_truncated`. The warning can lie beyond the result bound. Both
outcomes mean the review is incomplete. A regular reply without a candidate
performs no quota lookup, even on an exhausted account. The warning is untrusted
text and a zero bucket corroborates account exhaustion without authenticating
who wrote the warning. Existing cancellation, timeout, ACP, setup, and cleanup
outcomes take precedence. While confirming, keep status `running`. A five-second
lookup deadline yields `quota_unconfirmed`. If the turn deadline wins, publish
`timed_out`. If cancellation or shutdown wins, publish `cancelled` once the ACP
child has been reaped. A failed quota outcome never triggers a retry, a review
continuation, or a model switch.

### Quota tool

`agy_get_quota` takes an empty object. It returns `checked_at` (UTC timestamp)
and `groups`, each with `group`, `models`, `model_families`, and `buckets`.
`models` contains the sorted, unique exact model IDs observed in validated
session metadata for the calling project, and may be empty before a session is
opened. The 1.5.32 usage JSON does not enumerate models. Use the documented
families for the two known groups and publish their lowercase ID prefixes in
`model_families` (`gemini-` for `Gemini Models`, and `claude-`, `gpt-` for
`Claude and GPT models`). Use the same family mapping to confirm a task's model.
Other groups have empty model arrays and cannot confirm a task. Scope exact
model IDs to the project even though the quota snapshot belongs to the account.
The upstream `agy usage` command serves direct CLI use.
[Antigravity model quotas](https://antigravity.google/docs/cli/commands/usage/)

Each bucket has `window`, `remaining_fraction` (number from 0 to 1 or null), and
`reset_time` (RFC 3339 normalized to UTC or null). Parse a single successful
`agy usage --json` reply with `command.name` equal to `usage` and a
`command.data.groups` array. Allow up to 32 groups and 16 buckets per group.
Group names must be unique and 1 to 64 bytes without control or format
characters. Within a group, windows must be unique and 1 to 32 ASCII letters,
digits, `_` or `-`. Missing or null fraction or reset fields mean unknown. Allow
informational groups with no buckets. Reject out-of-range or malformed fields,
missing required structure, duplicate keys in the parsed structure, and output
above 64 KiB. Ignore unused fields, including descriptions and `response`. An
invalid snapshot fails the whole request as
`invalid Antigravity quota response`, without exposing raw stdout or stderr.

Use the bridge's trusted `agy` executable and allowlisted login environment from
a private, non-project directory. It delegates login to Antigravity. Run at most
one quota process bridge-wide, under the shared process limit and shutdown
cleanup. Give acquisition and collection five seconds together, then terminate
and reap the process group. A turn releases its reaped ACP process slot before
waiting for quota, keeping its session busy until terminal status. Discard
stderr. Report `Antigravity quota request timed out` on expiry and
`Antigravity quota unavailable` on startup or nonzero exit. Status confirmation
uses the same launch identity as the turn. Invalidate the cache if that identity
changes or the bridge observes an authentication rebind.

Cache only successful snapshots in memory for 15 seconds from receipt
(`checked_at`). Expire sooner when a future bucket reset is reached. Explicit
quota reads may use that cache. A candidate requires a live query, joining an
in-flight refresh or starting one even if the cache is fresh. Concurrent
requests share the refresh outcome, and an expired or failed query never falls
back to stale data. A cancelling caller detaches without cancelling another
caller's refresh. Drop account snapshots on bridge restart. Cap returned exact
model IDs at 128 per group, using the sorted IDs, and keep bounded model
metadata in the project session cache.

## Antigravity 1.5.23 to 1.5.32 release notes

Source: `agy changelog` from Antigravity CLI 1.5.32. The releases establish
upstream changes. See
[review limits and live checks](security.md#antigravity-review-limits) for what
remains unverified.

| Version | Bridge-relevant changes                                                                                                                                                                                                             |
| ------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| 1.5.23  | ACP advertises `session/fork` for an editable branch without replay. `session/prompt`, `session/set_model`, `session/set_mode`, and `session/set_config_option` return `-32002` for unknown session IDs.                            |
| 1.5.24  | Non-strict CLI modes respect sensitive workspace paths, explicit ask rules and force-ask hooks.                                                                                                                                     |
| 1.5.25  | ACP auto modes advertise `autoReview` metadata. User and workspace `PreToolUse` hooks fail open on errors. Neither is a review permission boundary.                                                                                 |
| 1.5.26  | ACP adds single-process HTTP MCP support, lazy MCP tool loading and stops persisting client MCP secrets in conversations. DuoLane supplies no ACP MCP servers.                                                                      |
| 1.5.27  | ACP adds audio, video and PDF prompts. Quota collection handles absent reset timestamps or account clients. DuoLane sends text only.                                                                                                |
| 1.5.28  | ACP supports per-turn forks keyed by message ID and stops resuming unrelated interrupted conversations on startup. Usage JSON omits an unknown remaining fraction.                                                                  |
| 1.5.29  | File rules fail closed on malformed paths and symlink loops. Permission-rule saves report write failures.                                                                                                                           |
| 1.5.30  | ACP applies saved `permissions` (`allow`, `deny`, `ask`), even when an unrelated field is malformed. Usage supports informational groups without metered buckets.                                                                   |
| 1.5.31  | ACP advertises `/usage`. A model switch honors server-configured default effort or a saved per-family choice. Auth rebind and shutdown stop orphaning pending ACP prompts.                                                          |
| 1.5.32  | `session/list` honors `cwd` and rejects malformed or relative paths with `-32602`. It decodes workspace file URIs. Settings reads preserve valid files. MDM governance can add policy where enterprise cloud controls do not apply. |

On builds with the `cwd` fix, list no longer needs to work around an upstream
inventory full of other workspaces. Keep sending `cwd`, filtering and verifying
locally, following cursors and remembering empty sessions. Keep typed `-32002`
for missing sessions in the documented methods and the existing load mapping.
`-32602` stays an invalid-parameters error. Remove any assumption that a model
switch defaults to `medium`. Keep checking returned configuration, the early
cancel retry, and the review rejection continuation until their own live
regressions show those workarounds are obsolete. The trailing warning and live
usage check replace the whole-reply exact-string quota matcher.

## Antigravity 1.5.22 observations

A new session advertised a `thought_level` select option with category
`thought_level` and current value `high`, beside the `model` and `mode` options.
Setting the model to Gemini 4 Carbon narrowed its options to `low`, `medium`,
and `high`; setting `xhigh` then failed with JSON-RPC `-32602`
(`Thinking level "xhigh" is not offered for model "Gemini 4 Carbon"`). The CLI
`--effort` flag also offers `max`, but ACP does not.

## Antigravity 1.5.19 observations

On macOS, `agy acp --sandbox` negotiated ACP v1 and advertised list, load,
resume, and close. List returned ID, title, `cwd`, and `updatedAt`, and returned
other workspaces despite the `cwd` filter. Two processes ran separate file-read
turns concurrently. Saved resume preserved the earlier turn without replay. Load
replayed agent text. A cancel after the first turn activity returned
`cancelled`. A cancel sent immediately after the prompt was ignored.

The installed account reported Gemini 4 Hydrogen and omitted Gemini 4 Neon.
`session/set_config_option` accepted the model selector's current value. A shell
action produced an `allow_once` permission request. After the native sandbox
rejected the action, Antigravity requested a separate bypass, which DuoLane
rejected. With `--dangerously-skip-permissions`, with and without `--sandbox`,
Antigravity sent no permission request and completed a shell write and a
file-tool write in the workspace.

In a live DuoLane run, one `duolane agy serve` bridge, started outside any
project, served two project directories, and a second bridge was refused. Each
MCP adapter named its project in its instructions and listed and created
sessions only in that project. A task ID and a session ID from the other project
were not found. In the default mode a shell command wrote a file in the project
with no permission request, while a turn in the other project was cancelled, and
the next turn kept the session's history. Claude Code 2.1.332 sent a turn
through `claude-haiku-5-5`, which named the project from the server
instructions, and read the same task through `gpt-6.2-sol` after reopening the
same Claude Code conversation. With `--review`, the bridge screen showed a
permission request with its project, and `A` then `Enter` resolved it. `q` and a
terminate signal each stopped a bridge with exit status 0, removed its socket,
and left no `agy` process; an adapter then reported that no bridge was running.

Claude Code 2.1.332 started a stdio MCP server with `CLAUDE_PROJECT_DIR` and the
working directory both set to the directory Claude Code was launched in.
Launched from a subdirectory of a Git repository, both were that subdirectory,
not the repository root. On macOS, `realpath` returned the on-disk letter case
of a path typed in another case, so a bridge and a client agree on the canonical
path.
