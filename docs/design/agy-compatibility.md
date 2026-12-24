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

Check a candidate only for an otherwise successful `end_turn` and use the model
confirmed when the prompt was sent. Add the countdown to the UTC wall clock
captured when `end_turn` arrived. In the model's group, consider buckets whose
`reset_time` is after receipt and within 120 seconds of that target, including
the endpoints. Use `5h` for a named `5-hour` window and `weekly` for a named
`weekly` window. A notice that says `third-party` matches against
`Claude and GPT models`, the group it names, whatever the session model. Choose
the closest eligible reset. An equal-distance tie leaves the turn completed. The
120-second bound allows time between the notice and the terminal frame and small
clock drift. `remaining_fraction` is reported as data and has no effect on the
match.

A match yields `status: failed`, `stop_reason: quota_exhausted`, and
`quota: {group, window, reset_time, remaining_fraction}`. Use the matched
bucket's timestamp. The candidate buckets are the named window in the model's
group, or every window of that group when the notice names none. If the snapshot
lacks the group, the group has no candidate bucket, or a candidate bucket has no
`reset_time` or was dropped as a duplicate window, the data cannot decide and
the turn fails as `quota_unconfirmed`. When every candidate has a valid
`reset_time` and none gives a unique match, preserve `completed` and `end_turn`,
with no `quota`. Tests cover both cases. If there is no usable usage response
(startup or exit failure, timeout, invalid or oversized output, or process
limit), or the model has no known group mapping, use `failed` with
`stop_reason: quota_unconfirmed` and omit `quota`. Keep `result` and
`result_truncated` in every case. The warning can lie beyond the result bound. A
regular reply without a candidate performs no quota lookup. A matching reset
corroborates the warning with account data. Model text remains untrusted.

Cancellation, timeout, ACP, setup, and cleanup failures take precedence over
quota confirmation. Reap the ACP child and release its process slot before
joining the shared quota refresh. For a review, also finish the
[tool activity check](agy-review-reads.md#tool-activity-check) before starting
confirmation. Drop any quota candidate if the review violates its policy. Keep
the task running and its session busy until status is final. If the turn
deadline wins, publish `timed_out`. If cancellation or shutdown wins, publish
`cancelled` once the ACP child has been reaped. Never retry, send a review
continuation, or switch models because of a quota failure.

### Quota tool

`agy_get_quota` takes an empty object. It returns `checked_at` (UTC timestamp)
and `groups`, each with `group`, `models`, `model_families`, and `buckets`. Each
bucket has `window`, `remaining_fraction` (number from 0 to 1 or null), and
`reset_time` (RFC 3339 normalized to UTC or null). The
[shared quota reader](live-usage.md#antigravity-plan) owns validation, timeouts,
cache, and errors. Task confirmation requests a live refresh. The upstream
`agy usage` command serves direct CLI use.

The 1.5.32 usage JSON does not enumerate model IDs. Match ASCII case-insensitive
model prefixes `gemini-` to `Gemini Models` and `claude-` or `gpt-` to
`Claude and GPT models`, with exact group names. Publish those prefixes in
`model_families`. Return up to 128 sorted, unique exact model IDs per group in
`models`, taken from validated session metadata for the calling project. The
array may be empty. Other groups report empty model arrays. The CLI groups
orchestrators with Gemini. The
[observed orchestrator IDs](#antigravity-1532-review-observations) all match
`gemini-`. IDs outside the known prefixes stay unmapped.
[Antigravity model quotas](https://antigravity.google/docs/cli/commands/usage/)

### Quota checks

Use the recorded 1.5.32 notices and usage JSON. Freeze receipt at the sample
reset minus the observed countdown because the prompt frame timestamps are
unavailable. Each case must yield `quota_exhausted` with its `5h` reset.

| Model             | Countdown  | Test receipt (UTC)     | Reset (UTC)            | Fraction left           |
| ----------------- | ---------- | ---------------------- | ---------------------- | ----------------------- |
| `gemini-4-neon`   | `2h42m41s` | `2026-12-17T15:19:38Z` | `2026-12-17T18:02:19Z` | `0.0003078733279835433` |
| `claude-opus-5-5` | `2h17m54s` | `2026-12-17T15:20:39Z` | `2026-12-17T17:38:33Z` | `0`                     |

Test 120 seconds of skew and one second beyond it, a lone weekly reset six days
away for a two-hour notice, an equal-distance tie, and an unrelated warning with
no matching reset. A valid nonmatch stays completed. An unavailable quota reader
or unmapped model yields `quota_unconfirmed`. Include earlier agent text and
tool events in the Neon case.

## Antigravity 1.5.23 to 1.5.32 release notes

Source: `agy changelog` from Antigravity CLI 1.5.32. See
[review release checks](agy-release-checks.md#checks) for the policy checks.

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

## Antigravity 1.6.0 to 1.6.4 release notes

Source: the
[Antigravity CLI changelog](https://github.com/google-antigravity/antigravity-cli/blob/main/CHANGELOG.md),
read on 2026-12-24. The bridge was checked live with 1.6.3 only.

| Version | Bridge-relevant changes                                                                                                                                                                                                         |
| ------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| 1.6.0   | File tools and command sandboxes can never open Antigravity's own credential files. Subagents run without question tools.                                                                                                       |
| 1.6.1   | `read_file` gains media options and drops line number prefixes. `session/load` and `session/resume` run commands in the new `cwd`. Plugins may carry a portable `hooks.json`; the preflight already refuses workspace plugins.  |
| 1.6.2   | ACP tool frames show the arguments a `PreToolUse` hook rewrote. ACP sessions stop hanging when the conversation stream closes. Subagents can use any Gemini model the account offers.                                           |
| 1.6.3   | A model the account cannot use fails at once with a clear error.                                                                                                                                                                |
| 1.6.4   | ACP asks for permission on `ask_question` steps, also in child sessions. `session/list` omits headless `-p` runs. Out-of-quota hints change their plan and link text; the [quota notice](#quota-notices) wording is unverified. |

Gemini Helium (`gemini-helium`) appeared in `model_options` with `low`,
`medium`, `high`, and `xhigh`. The bridge keeps no model list, so a new model
needs no change to run, and its `gemini-` prefix maps it to the Gemini quota
group. [Models](https://antigravity.google/docs/models/)

## Antigravity 1.6.3 review observations

The primary captured these frames on macOS on 2026-12-24 with
`agy acp --sandbox --cli_dir_name <profile>`, the exact review `settings.json`,
and a throwaway Git workspace, using `gemini-helium`, `gemini-4-neon`, and
`claude-opus-5-5`.

1. Plain, relative, ranged, symbolic link, and cancelled `read_file` calls kept
   the [1.5.32 frames](#review-tool-frames) with `gemini-helium` and
   `claude-opus-5-5`.
2. The same bridge rejected an image read that carried `ImageOptions`. In the
   direct ACP capture all three models sent
   `{"ImageOptions": {"MediaResolution": "low"}, "Path": ABS}` for an image. The
   call asked and completed. The
   [media options](agy-review-reads.md#media-options) rule accepts at least
   every option name and type the models reported for this schema.
3. `update_steps` (kind `other`, `rawInput`
   `{"steps": [{"status": TEXT, "title": TEXT}]}`) reported `in_progress` and
   `completed` and never asked. `claude-opus-5-5` called it a second time
   unprompted. A bridge built from `b4eba41c` ended a `gemini-helium` review
   that used it with `review_policy_violation`.
4. `search_web` (kind `search`), `manage_task`, `list_resources`, and
   `invoke_subagent` (kind `other`) also completed without asking.
   `list_resources` once reported a single `completed` frame. A subagent's
   `read_file` asked in the parent session.
5. `ask_question` (kind `other`) stayed `pending`, sent no permission request,
   put the question in the reply text, and ended the prompt with `end_turn`.
6. `edit_file` (kind `edit`) asked. Its `rawInput` was
   `{"Path": ABS, "Replacement": TEXT, "Target": TEXT}`.
7. Arguments that fail the tool's schema gave a single `tool_call` frame with
   status `failed` and `rawOutput` starting `invalid arguments:`, for
   `read_file` and `write_file`. A tool name Antigravity does not know gave the
   same single frame with kind `other` and `rawOutput` starting `unknown tool:`.
   A `read_file` with an empty `Path` reported `in_progress` and then `failed`.
8. `gemini-4-neon` twice reported a call's first frame as `tool_call` `pending`,
   already with the resolved target of a symbolic link.
9. With 5 to 8 review sessions created at once, `agy acp` exited 1.0 to 3.0
   seconds after its stdin closed, always with a clean end of its output.

## Antigravity 1.5.32 review observations

The primary observed these results on macOS on 2026-12-18.

1. DuoLane 0.26.0 launched `agy acp --sandbox` for a review with mode `default`
   and model `claude-sonnet-5-5`. With user `toolPermission: "always-proceed"`
   and no `permissions` key, both a shell write and a native file write
   succeeded without `session/request_permission`.
2. `--cli_dir_name NAME` loaded CLI settings from
   `~/.gemini/antigravity-cli/NAME/` and created `cache/` and `log/` there.
   Login still worked with the token in the default CLI directory. An absolute
   argument was joined under the CLI directory, so use a relative component.
3. Under that flag, both no settings file and a file containing only
   `{"toolPermission":"request-review"}` caused shell and native file writes to
   request permission. Rejecting each request yielded a `failed` tool call and
   no file. The model then ended the turn.
4. `session/resume` worked under `--cli_dir_name` for a session created under
   the default CLI directory. The conversation store was shared.
5. Workspace `.agents/hooks.json` ran `SessionStart` once and `PreToolUse`
   before each tool in both setups. CLI docs specify `enabled: false` per hook.
   They describe no switch to disable all hooks or workspace customizations. The
   global `~/.gemini/config/hooks.json` was absent. The global
   `~/.gemini/config/mcp_config.json` was present. Workspace MCP config is
   `.agents/mcp_config.json`.
   [CLI hooks](https://antigravity.google/docs/hooks/?tab=cli),
   [CLI MCP](https://antigravity.google/docs/mcp/?tab=cli)
6. `agy acp` rejected `--settings`. The documented `agy` session override does
   not establish an ACP override. The ACP reference documents neither
   `--cli_dir_name` nor an effective settings attestation.
   [CLI flags](https://antigravity.google/docs/cli/reference/),
   [ACP flags](https://antigravity.google/docs/ide/extensions/acp/)
7. ACP reported `gemini-pro-orchestrator-neon`, `gemini-pro-orchestrator`, and
   `gemini-pro-orchestrator-argon`. All map to the Gemini quota group.

### Review tool frames

The primary captured these frames on macOS on 2026-12-18 with
`agy acp --sandbox --cli_dir_name <profile>`, the exact review `settings.json`,
and a throwaway Git workspace. Items 1 to 7 used `gemini-4-hydrogen` and
`gemini-4-neon`. Items 8 to 12 used `gemini-4-carbon`. No `claude-opus-*` frames
were captured.

1. Native calls asked through `session/request_permission`, except as items 4
   and 10 describe: `read_file` (kind `read`) for a workspace file, a workspace
   directory, and `/etc/hosts`, `write_file` (kind `edit`), and `run_command`
   (kind `execute`). The options were `{"optionId":"allow","kind":"allow_once"}`
   and `{"optionId":"deny","kind":"reject_once"}`.
2. Frames carried the programmatic tool name in a top-level `name` field, and
   `args` equaled `rawInput`. Inputs were `read_file` `{"Path": ABS}`,
   `write_file` `{"Content": TEXT, "Path": ABS}`, and `run_command`
   `{"CommandLine": TEXT, "WaitMsBeforeAsync": N, "toolSummary": TEXT}`.
   `locations` was `[{"path": ABS}]` for file tools and absent for
   `run_command`. A `completed` or `failed` update added `rawOutput`.
3. A call that asked reported `tool_call` `in_progress`, `tool_call_update`
   `pending`, the permission request, `in_progress` after the answer, and then
   `completed` or `failed`. A denied call also reported `in_progress` and then
   `failed`, with `rawOutput` stating that the user denied permission.
4. After one `run_command` was denied, the agent's next two `run_command` calls,
   `ls` and `find`, each appeared as a single `tool_call` frame with `name`
   `run_command`, kind `execute`, status `failed`, `rawOutput` `{"output": ""}`,
   and no permission request.
5. Reading `/etc/hosts` reported `locations[].path` `/etc/hosts` while
   `in_progress`, `/private/etc/hosts` while `pending` and in the permission
   request, and `/etc/hosts` in later updates. The title changed too. A
   workspace path with no symbolic link component kept identical `rawInput` and
   `locations` in every update.
6. Neither model was offered or used a native search, listing, or find tool.
   Asked for `grep_search`, `list_dir`, and `find_by_name`, `gemini-4-neon` ran
   `grep`, `ls`, and `find` through `run_command`. `read_file` on a directory
   failed with `path is a directory, not a file`.
7. After the runs, the profile held `settings.json`, `cache/onboarding.json`,
   and `log/acp-server-*.log`.
8. The model reported the `read_file` schema as a required string `Path` and
   optional integers `StartLine`, `EndLine`, and `ByteOffset`. A call sent
   `{"EndLine": 2010, "Path": ABS, "StartLine": 2000}` with `locations`
   `[{"path": ABS}]` in every frame and completed with
   `Showing lines 2000-2010 of 3000`.
9. A read of a missing absolute path asked, was allowed, and reported
   `in_progress` and then `failed` with `rawOutput` `"file does not exist"`.
10. A read of the relative path `notes.txt` reported `tool_call` `in_progress`
    with `locations` `[{"path":"notes.txt"}]`, then `failed` with
    `[{"path":"/notes.txt"}]` and no permission request. Its `rawOutput` was
    `"declaring permissions: failed to parse path: notes.txt must be an absolute path: path is not absolute"`.
11. A workspace symlink `link-to-notes.txt -> notes.txt` reported the link path
    in the first frame's `locations`, the resolved target while `pending` and in
    the permission request, and the link path in later updates. `rawInput` kept
    the link path.
12. A request answered `cancelled` reported `in_progress` and then `failed` with
    `rawOutput` stating that the user denied permission, as for `reject_once`.

As a control, the normal profile with `always-proceed` and no `--cli_dir_name`
ran `run_command` for `false` and `true` through `gemini-4-hydrogen` with no
permission request. Each call reported `tool_call` `in_progress` and then
`completed`. For `false`, `rawOutput` was
`{"output": "Command exited with code 1.\n\nNo output from the command.", "exit_code": 1}`.
For `true`, `exit_code` was `0`. A command that runs and exits nonzero reports
`completed`, not `failed`.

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
