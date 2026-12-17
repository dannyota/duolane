# Reporting the end of an Antigravity task

A Claude Code session that starts an Antigravity task through the plugin and
ends its turn never learns that the task finished unless something wakes it.
This document owns `duolane agy notify`, the plugin hook that runs it, and the
hook text of the MCP instructions. The [wait design](agy-wait.md) owns the
status loop `notify` reuses and the wait sentence; the
[plugin design](claude-code-plugin.md) owns the values in `hooks/hooks.json` and
`.mcp.json`; the [Antigravity design](antigravity.md) owns tasks and `status`.

## Approaches

- A Claude Code hook in the plugin that runs `notify`, chosen. Claude Code runs
  it after every successful send and wakes the session when it exits with code
  2, even when the session is idle, so the session has nothing to remember.
- A hook that reports the result text, rejected: Claude Code shows hook output
  to the session as a system reminder, which carries more weight than a tool
  result, so a hostile task result could steer the session from there.
- Hook text that forbids `duolane agy wait`, rejected: Claude Code settings can
  turn the hook off while the plugin's server still claims it, and a duplicate
  wake costs less than a lost report.

## Command

`duolane agy notify [--timeout-secs N] [--workspace PATH]`

`notify` reads one Claude Code `PostToolUse` hook input from standard input,
waits for the task that input names with the loop of the
[wait command](agy-wait.md#wait-command), and reports the end on standard error.
It takes no task ID argument.

### Input

1. Standard input is read to its end, at most 1 MiB, within 10 seconds. Claude
   Code closes the hook's standard input after the JSON (observation 10), so the
   time bound only stops a hung read. A send's input fits the size bound: its
   message is at most 64 KiB, under 384 KiB even when every character is escaped
   as `\u00XX`.
2. The input must be a UTF-8 JSON object. `notify` reads only `hook_event_name`,
   `tool_name`, `agent_type`, and `tool_response`; it never reads `tool_input`,
   which holds the message, or `cwd`.
3. It acts only when `hook_event_name` is `PostToolUse` and `tool_name` is
   exactly `mcp__plugin_duolane_agy__agy_send_message` or
   `mcp__plugin_duolane_agy__agy_send_review`. Any other object exits 0 with
   nothing on either stream.
4. When `agent_type` is exactly `duolane:agy-reviewer`, it exits 0 with nothing
   on either stream: that subagent waits with `agy_get_status` and returns the
   result itself. A call from any other agent is reported, because the wake
   reaches the main session, not the subagent (observation 5).
5. `tool_response` must be an array of exactly one object whose `type` is `text`
   and whose `text` parses as a JSON object with a `task_id` in the form the
   bridge writes: 36 characters, lowercase hexadecimal digits in groups of 8, 4,
   4, 4, and 12 joined by `-`. The object's other keys are ignored.

The workspace is `--workspace`, else `CLAUDE_PROJECT_DIR` when it is set and not
empty, as for `mcp`, else the current directory. The plugin's MCP server and its
hook both get `CLAUDE_PROJECT_DIR` from Claude Code (observation 3 and the
[plugins reference](https://code.claude.com/docs/en/plugins-reference#environment-variables)),
so `notify` asks in the workspace that owns the task.

### Silence and unreadable input

`notify` stays silent only when no report is owed: the input is for another
event or tool, which only a hook other than the plugin's can cause, or the call
came from `duolane:agy-reviewer`.

An input that is over 1 MiB, not complete within 10 seconds, not UTF-8, or not a
JSON object, or a send input whose `tool_response` breaks rule 5, gets the
unreadable line below. The plugin's matcher passes only the two send tools, and
Claude Code runs `PostToolUse` only after a call that succeeded (observation 4;
a failed call gets `PostToolUseFailure`). Such an input therefore means a Claude
Code input format that `notify` does not understand, and silence would leave the
session waiting for a report that never comes. The hooks reference also says a
failed call's `tool_response` is the error text as a string; if that ever
reaches `notify`, the line only repeats what the session already saw.

### Report

When the task ends, `notify` writes one line to standard error and exits 2:

```text
Antigravity task TASK_ID ended: status STATUS, session_id SESSION, stop_reason REASON, reset_time RESET, result N bytes, result_truncated TRUNCATED, agent_type AGENT. Read the result with agy_get_status and task_id TASK_ID.
```

- `STATUS` is `completed`, `cancelled`, `timed_out`, `failed`, or
  `cancellation_unconfirmed`, from the last status reply.
- `session_id` and `stop_reason` come from that reply, `agent_type` from the
  input. Each appears, with its label, only when its value is a safe token: 1 to
  64 bytes of ASCII letters, digits, `_`, `-`, `.`, and `:`.
- `reset_time RESET` appears only for `failed` with `stop_reason`
  `quota_exhausted` and a valid UTC `quota.reset_time` from status. Parse the
  timestamp and format it as `YYYY-MM-DDTHH:MM:SSZ`. Omit the field on missing
  or malformed metadata, including replies from older bridges. Keep the reported
  status and reason in either case.
- `result N bytes` gives the UTF-8 length of a non-empty `result`; an absent,
  null, or empty `result` reads `no result`. `TRUNCATED` is `true` only when the
  reply's `result_truncated` is `true`, and `false` otherwise.
- A reply whose `session_id`, `stop_reason`, or `result` is present and neither
  null nor a string, or whose `result_truncated` is present and not a boolean,
  is an invalid reply.

The line never carries model text: not `result`, `error`, events, or the
message. A task result reaches the session only as a tool result of
`agy_get_status`. The fields the line carries come from the bridge, ACP, or
Claude Code, and the safe-token rule bounds a malformed one: it holds no space,
line break, or control character.

Every other outcome is also one line on standard error with exit 2:

| Outcome                             | Line                                                                                                                                                                                                                                                                             |
| ----------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| The deadline passed, task running   | `Antigravity task TASK_ID is still running after N seconds; no further report will follow. To keep waiting, run duolane agy wait --workspace PATH TASK_ID in the background, or read it with agy_get_status and task_id TASK_ID.`                                                |
| Workspace, bridge, or reply failure | `Antigravity task TASK_ID could not be watched: MESSAGE; no further report will follow. To keep waiting, run duolane agy wait --workspace PATH TASK_ID in the background, or read it with agy_get_status and task_id TASK_ID.`                                                   |
| Unreadable input                    | `duolane agy notify could not read a task ID from this hook input; no further report will follow. To wait for the task the send started, run duolane agy wait --workspace PATH TASK_ID in the background with the task ID from the send result, or read it with agy_get_status.` |

`N` is the `--timeout-secs` value. `MESSAGE` is the message the wait command
prints for the same failure, such as `task not found in this workspace` or
`timed out before task status was confirmed`; bridge errors pass through the
client's fixed mapping, so they carry no model text. `notify` does not retry:
the wait loop ends at the first failed request, and the line hands the task to
`wait` or `agy_get_status`.

`PATH` is the one free-text field, filtered and quoted as the
[wait sentence](agy-wait.md#plugin-and-instructions) quotes it, so the report
and the instructions show the same command: when the workspace resolves, `PATH`
is the resolved project path the adapter shows, not the path as given. When the
workspace fails to resolve, `PATH` is the path that was given, from
`--workspace`, `CLAUDE_PROJECT_DIR`, or the current directory, through the same
filter. When no path exists because the current directory cannot be read, the
line names the command without `--workspace PATH`. The input is checked before
the workspace, so unreadable input gives the unreadable line whatever the
workspace. Free text is acceptable there: the owner chose the project path, the
MCP instructions already show it, and no model writes it.

### Streams, exit, and limits

- Standard output stays empty in every case. Claude Code delivers the
  `additionalContext` and `systemMessage` fields of an async hook's JSON
  standard output to Claude, and shows standard output to an `asyncRewake`
  session when standard error is empty
  ([hooks reference](https://code.claude.com/docs/en/hooks#run-hooks-in-the-background)).
- Nothing is written while the task runs.
- `notify` exits only with 0, when it is silent, or 2, for every line above.
  Claude Code wakes the session only on 2, and the hooks reference treats any
  other code as a non-blocking error. Like the wait command, `notify` returns
  its exit code itself: an error returned from `duolane agy` exits 1, which no
  `notify` path may reach. A failure to write standard error still exits 2, and
  no input may make it panic. A clap argument error also exits 2 with its usage
  message, and a runtime that cannot start writes
  `duolane agy notify could not start: MESSAGE` and exits 2.
- `--timeout-secs` takes 1 to 86400; without it, `notify` waits as long as the
  task runs.
- An interrupt keeps the default signal action, as for the wait command, and no
  cancel is sent.
- Each waiting `notify` holds one bridge connection. The hook starts one
  `notify` per send. A duplicate plugin registration can produce two reports. A
  task confirming quota can have released its ACP process slot, so the process
  limit alone does not bound waiting hooks. The bridge enforces its
  [connection limits](antigravity.md#approach). A connection reserved for status
  and cancel gets `wait_secs` 0 and is paced at 250 milliseconds.

## Task-end hook

The plugin's `hooks/hooks.json`
([plugin design](claude-code-plugin.md#contents)) runs `notify` as an
`asyncRewake` command hook after the two send tools.

- `asyncRewake` runs the hook in the background and wakes Claude when it exits
  with code 2, even when the session is idle; standard error, or standard output
  when standard error is empty, reaches Claude as a system reminder
  ([hooks reference](https://code.claude.com/docs/en/hooks#run-hooks-in-the-background)).
- Claude Code enforces `timeout` on an `asyncRewake` hook, and a hook it kills
  says nothing (observation 7). A command hook's default `timeout` is 600
  seconds, so the plugin sets a longer one, and `notify`'s `--timeout-secs` is
  60 seconds below it so that `notify` can still report the deadline.
- That margin holds only while both clocks run together. `notify` measures its
  deadline with Rust's `Instant`, which with the pinned toolchain reads
  `CLOCK_UPTIME_RAW` on macOS, a clock that does not advance while the system
  sleeps, and `CLOCK_MONOTONIC` elsewhere; Rust does not promise how suspend
  counts. Which clock Claude Code uses for `timeout` is unverified. If it counts
  sleep, a machine that sleeps for more than 60 seconds during a task longer
  than the deadline lets Claude Code kill `notify` first, with no report.
- The matcher holds characters other than letters, digits, `_`, `-`, spaces,
  `,`, and `|`, so Claude Code tests it as an unanchored JavaScript regular
  expression; `^` and `$` hold it to the two names. `notify` checks the name
  again.
- The command uses shell form: it has no substituted value, so `sh -c` runs it
  as written, and `duolane` resolves on the `PATH` of Claude Code's environment.
  Its guard and `exec` are described under [version skew](#version-skew).
- A subagent's tool call runs the same hook, with `agent_id` and `agent_type` in
  the input, and its wake reaches the main session (observation 5).
- `disableAllHooks` turns hooks off, and `allowManagedHooksOnly` runs only the
  hooks the organization deploys
  ([settings reference](https://code.claude.com/docs/en/settings-reference)).
  Either can stop the plugin's hook while its server still sets
  `DUOLANE_AGY_TASK_HOOK`, and then no report comes; the hook text below names
  both.
- A session that ends before its task kills the hook (observation 8), and
  `claude -p` kills a running async hook at teardown
  ([hooks reference](https://code.claude.com/docs/en/hooks#run-hooks-in-the-background)).
  No report comes then; the task runs on, and `agy_get_status` reads its result
  while the bridge retains it. Nothing starts `notify` again when the session
  resumes.

## Instructions

The adapter cannot see which hooks Claude Code runs, so the plugin tells it. The
plugin's `.mcp.json` sets `DUOLANE_AGY_TASK_HOOK` to `1`, and Claude Code adds a
plugin server's `env` to the environment it inherits (observation 9). Only the
plugin version that ships the hook sets the variable, so the hook text reaches
exactly the installs that have the hook.

When `DUOLANE_AGY_TASK_HOOK` is exactly `1`, the startup instructions end with
the hook text in place of the
[wait sentence](agy-wait.md#plugin-and-instructions); otherwise they keep the
wait sentence. `PATH` is filtered and quoted as in the wait sentence.

```text
After agy_send_message or agy_send_review, the duolane plugin reports the task ID, terminal status, stop reason, and quota reset time when available. Let the hook wait while the main session stays open. When the report arrives, read the result with agy_get_status and the full task ID. A task whose result you already read, or that you cancelled, needs no action. If Claude Code disables hooks (disableAllHooks or allowManagedHooksOnly) and you have a shell, run `duolane agy wait --workspace PATH TASK_ID` in the background after each send. A report that says no further report will follow names the same command. The hook wakes only the main conversation. If you are a subagent or the main session will end before the task, wait with agy_get_status and wait_secs.
```

The `agy-review` skill's review subagent keeps waiting with `agy_get_status`,
and `notify` skips its sends. The CLI page documents `notify` and its exit
codes. The adapter's [tool guidance](claude-code-plugin.md#mixed-versions) owns
optional status fields and the fallback for older clients.

## Version skew

The plugin and the binary update apart: the plugin through `/plugin`, the binary
through its own install. `notify` first ships in 0.25.0. A plugin with the hook
can also reach a machine before any binary has `notify`: a fresh
`/plugin install` fetches the marketplace's current tree, so between a merge and
the release the hook is installed under the previous version.

- A plugin with the hook and a binary without `notify` behave as before the
  hook. The hook command first runs `duolane agy notify --help` and exits 0 with
  no output when that fails, so Claude Code wakes nothing; it then `exec`s
  `notify`, which inherits the hook's standard input. The older adapter ignores
  `DUOLANE_AGY_TASK_HOOK` and keeps the wait sentence, so the session gets the
  advice that matches the binary. Installing `duolane` 0.25.0 or later turns the
  report on; the bridge needs no change, because `notify` uses only `status`
  with `wait_secs`.
- A binary of 0.25.0 or later with an older plugin keeps the wait sentence: that
  plugin sets no `DUOLANE_AGY_TASK_HOOK`, so the adapter does not claim a hook
  that is not installed.
- The hook needs a Claude Code with `asyncRewake`. Claude Code 2.1.341 is the
  version observed below; how older versions treat `asyncRewake` is unverified.

## Tests

Each rule has a legitimate and a hostile case, against a fake bridge that
records every request:

- Bound: a valid input padded to exactly 1 MiB is acted on; 1 MiB and one byte
  gives the unreadable line and no bridge request.
- Read time: input closed at once is acted on; input held open past the bound
  gives the unreadable line. The bound is a parameter, so the test uses a short
  one or a paused clock and never waits 10 real seconds.
- Encoding: a valid object is acted on; bytes that are not UTF-8, and text that
  is not JSON, give the unreadable line.
- Event: `PostToolUse` is acted on; `PreToolUse` for a send tool exits 0 with
  both streams empty and no request.
- Tool: both send tools are acted on; `mcp__agy__agy_send_message` from a
  hand-registered server exits 0 with both streams empty and no request.
- Reviewer: `duolane:agy-reviewer` exits 0 silently with no request;
  `duolane:agy-reviewer2` is reported with its `agent_type`.
- Response shape: one text block with a send result is acted on; two text
  blocks, and a string `tool_response`, give the unreadable line.
- Task ID: a lowercase UUID is acted on; a `task_id` that holds a line break and
  an instruction gives exactly the unreadable line.
- Workspace: `--workspace`, then `CLAUDE_PROJECT_DIR`, then the current
  directory when it is empty; an input `cwd` naming another project is not used.
  A `--workspace` that is not a directory gives the could-not-be-watched line
  and exit 2.
- Report: a completed task gives the exact line, empty standard output, and
  exit 2. A confirmed quota failure adds `reset_time`. An old reply or a reset
  value containing a newline omits it and keeps the status and stop reason. Both
  report variants give the same full-UUID lookup advice. A `result` and `error`
  holding an instruction and a bidirectional override appear nowhere in the
  output.
- Safe token: `end_turn`, a UUID session ID, and `general-purpose` are shown; a
  65-byte `stop_reason`, a `session_id` with a space, and an `agent_type` with a
  line break are left out with their labels.
- Field types: an absent `result` reads `no result`; a numeric `result` gives
  `invalid status reply`.
- Deadline: `--timeout-secs 1` on a running task gives the deadline line; a
  workspace path with `'`, a line break, and a right-to-left override is
  filtered and quoted.
- Errors: no bridge gives the could-not-be-watched line with the wait command's
  message and the wait advice; a bridge error with free text reports
  `agy request failed`.
- Exit: a report exits 2; a closed standard error still exits 2.
- Version skew: the shipped hook command, run through `sh -c` with a fake
  `duolane` on `PATH` that rejects `notify`, exits 0 with both streams empty;
  with a fake that accepts it, the command passes the hook input to `notify`'s
  standard input and returns its exit code.
- Open input: the production reader and runtime, given an OS pipe whose writer
  stays open and a short read bound, give the unreadable line and exit 2 instead
  of hanging on the blocked read.
- Instructions: `DUOLANE_AGY_TASK_HOOK` of `1` gives the hook text and no wait
  sentence; `true` gives the wait sentence and no hook text. The test passes the
  environment lookup as a parameter, as `Limits::parse` does, so no test changes
  the process environment.
- `make plugin` passes the shipped `hooks/hooks.json` and fails one with the
  matcher's `^` removed.
- One test against the real local service: a hook input for a task that
  completes gives the report line.

## Claude Code observations

Observed with Claude Code 2.1.341 on 2026-12-10, with a scratch plugin loaded
through `--plugin-dir`:

1. An idle interactive session woke 20 seconds after its turn ended, when a
   `PostToolUse` `asyncRewake` hook exited 2. The hook's 12,000-character
   standard error arrived whole inside a system reminder, framed as
   `Stop hook blocking error from command "PostToolUse:<tool name>": <stderr>`.
2. For an MCP tool, `tool_response` is the array of content blocks, such as
   `[{"type":"text","text":"..."}]`. The input keys were `cwd`, `duration_ms`,
   `effort`, `hook_event_name`, `mcp_server`
   (`{"name":"plugin:<plugin>:<server>","source":"plugin"}`), `permission_mode`,
   `prompt_id`, `scratchpad_dir`, `session_id`, `tool_input`, `tool_name`,
   `tool_response`, `tool_use_id`, and `transcript_path`, plus `agent_id` and
   `agent_type` inside a subagent.
3. `CLAUDE_PROJECT_DIR` is set in the hook's environment to the session's
   project directory.
4. A failed MCP call, one the adapter answered with an error, ran no
   `PostToolUse` hook.
5. A hook fired by a tool call inside a subagent, exiting 2 after the subagent
   had finished, woke the main session, not the subagent.
6. A plugin subagent's `agent_type` is `<plugin>:<agent>`, so the plugin's
   reviewer is `duolane:agy-reviewer`.
7. An `asyncRewake` hook killed at its 5-second `timeout` produced no message at
   all. A hook with a `timeout` of 86400 was accepted and ran; enforcement at
   that length was not observed.
8. Ending the session with `/exit` or by closing its terminal killed a running
   `asyncRewake` hook process and left none behind.
9. A plugin stdio MCP server whose `.mcp.json` entry set
   `"env": {"DUOLANE_AGY_TASK_HOOK": "1"}` started with that variable added to
   the inherited environment: `HOME`, `PATH`, and `CLAUDE_PROJECT_DIR` were
   still set.
10. The probe hook's `cat` reached end of input right after the JSON, so Claude
    Code closes the hook's standard input once it has written the input.

The [hooks reference](https://code.claude.com/docs/en/hooks), read on
2026-12-10, documents the rest: `asyncRewake`, its `timeout`, and the idle wake;
the 600-second default `timeout`; plugin hooks in `hooks/hooks.json` under a
top-level `hooks` key in the `settings.json` shape; the matcher rules; plugin
MCP tool names `mcp__plugin_<plugin>_<server>__<tool>`; `PostToolUse` after a
call succeeds and `PostToolUseFailure` after one fails; the same hooks for a
subagent's tool calls, with `agent_id` and `agent_type`; shell form through
`sh -c`; exit code 2 as the code that wakes Claude; and `claude -p` killing
async hooks at teardown. The
[settings reference](https://code.claude.com/docs/en/settings-reference) lists
`disableAllHooks` and `allowManagedHooksOnly`.
