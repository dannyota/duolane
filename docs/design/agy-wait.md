# Waiting for an Antigravity task

`duolane agy send` and the MCP send tools return a task ID at once, and nothing
tells the caller when the task ends. This document owns `duolane agy wait`, the
wait sentence of the MCP instructions, and the bridge version error. The
[Antigravity design](antigravity.md) owns tasks and `status`; the
[reporting design](agy-notify.md) owns `duolane agy notify` and the plugin hook
that reports the end of a task.

## Approaches

- A `wait` command that exits when the task ends, chosen. A caller runs it in
  the background, and Claude Code reports a finished background command on its
  own, so the session learns about the end without asking again.
- A plugin hook that reports the end, chosen for sessions that use the plugin;
  the [reporting design](agy-notify.md) owns it.
- A notification from the bridge, rejected: the MCP adapter has no channel that
  reaches the session between turns, and a push needs a listener per client.
- Keep the caller's own `status` loop, rejected: every caller writes the same
  cursor loop, and a loop that drops `next_cursor` stops at once.

## Wait command

`duolane agy wait TASK_ID [--timeout-secs N] [--workspace PATH]`

Wait uses the existing `status` fields. Full task IDs work with any bridge that
has `wait_secs`. Prefix lookup needs a bridge with
[task prefix support](antigravity.md#task-status-and-takeover).

1. The first request has no cursor and `wait_secs` 0. For a prefix, pin the full
   `task_id` from that reply for every later request. An absent or malformed
   full ID or one that does not match the prefix gives `invalid status reply`.
   Until a valid reply confirms the task, a missing task, an ambiguous prefix, a
   bridge error, or a deadline that passes first all exit with 2.
2. Every later request carries the previous `next_cursor` and `wait_secs` equal
   to the whole seconds left before the deadline, rounded up, from 1 to 60, or
   60 without `--timeout-secs`. The request races the deadline; when the
   deadline wins, the connection is dropped, which ends the bridge's wait.
3. Every reply must be an object whose `status` is a string and whose
   `next_cursor` is an unsigned integer. The cursor is always taken as given.
   `running` continues the loop; `completed`, `cancelled`, `timed_out`,
   `failed`, and `cancellation_unconfirmed` end it; anything else is an invalid
   reply.
4. A `running` reply that arrives less than 250 milliseconds after its request
   was sent is followed by a pause until 250 milliseconds have passed, or until
   the deadline. This covers a bridge that answers at once, for example on a
   connection reserved for status and cancel, where `wait_secs` becomes 0.

Output and exit:

- Nothing is written while the task runs, on standard output or standard error.
- When the task ends, standard output gets the last reply once as JSON, without
  `events`, `next_cursor`, and the event `truncated` flag, which describe only
  the last read. `status`, `stop_reason`, `quota` when present, `result`, and
  `result_truncated` stay. To read events, run `status` without `--cursor`. Text
  passes the same terminal filter as `status`.
- `--timeout-secs` takes 1 to 86400; without it the command waits as long as the
  task runs. A configured turn timeout can still end the task.
- An interrupt keeps the default signal action: the process ends, its connection
  closes, and no cancel is sent. Only `duolane agy cancel` cancels a task.
- `--workspace` names the project as for every `duolane agy` command. A caller
  whose shell may be in another directory passes the project path.

| Exit code | Meaning                                                                                                                                                                                                     |
| --------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| 0         | The task completed.                                                                                                                                                                                         |
| 1         | The task ended as `cancelled`, `timed_out`, `failed`, or `cancellation_unconfirmed`. Standard error stays empty.                                                                                            |
| 2         | The command failed: an argument, the workspace, the state directory, the bridge, an unknown task, an invalid reply, or writing the output. A message goes to standard error and nothing to standard output. |
| 124       | The deadline passed after the task was confirmed running. Standard error says so.                                                                                                                           |

The command returns its exit code itself, so no error that other `duolane agy`
commands report with exit 1 can be read as a task outcome.

## Bridge version error

A bridge answers a request it cannot use with one error string, and a client
newer or older than the running bridge could only report `agy request failed`.

- A new bridge sends `{"error":"unsupported request; bridge X"}`, where `X` is
  its crate version, only when the frame was valid JSON that does not parse as a
  request, and only after the same-user peer check. End of input, a read
  timeout, and invalid JSON still get `invalid request`. The reply keeps the one
  key that every client requires, so an old client shows `agy request failed`.
- A new client accepts `X` only when it is 1 to 32 bytes of ASCII digits,
  letters, `.`, `+`, and `-`; anything else counts as `agy request failed`.
- A new client sees `invalid request` after a frame it sent whole only from a
  bridge older than this version, and reports
  `the running bridge does not understand this request; restart duolane agy serve`.

With `X` and its own version `Y`, a client, the CLI or the MCP adapter, reports
as below. Two versions are ordered only when both are plain `MAJOR.MINOR.PATCH`
and are compared as integers, so `0.9.0` is older than `0.15.0`; a version with
a suffix or another shape is not ordered.

| Case                 | Message                                                                                                              |
| -------------------- | -------------------------------------------------------------------------------------------------------------------- |
| `X` older than `Y`   | `the running bridge is version X and this client is Y; restart duolane agy serve`                                    |
| `X` newer than `Y`   | `this client is version Y and the running bridge is X; restart this client, or run /mcp in Claude Code to reconnect` |
| equal or not ordered | `the running bridge and this client are different builds; restart duolane agy serve and this client`                 |

## Plugin and instructions

When `DUOLANE_AGY_TASK_HOOK` is not exactly `1`, including when it is unset or
empty, the MCP adapter's startup instructions end with the wait sentence below.
When it is `1`, they end with the hook text that the
[reporting design](agy-notify.md#instructions) owns. `PATH` is the project path
with every control character, line breaks and the line and paragraph separators
U+2028 and U+2029 included, and every invisible or bidirectional formatting
character that `safe_text` in `src/agy/printable.rs` removes taken out, then
single-quoted with each `'` written as `'\''`. The opening sentence of the
instructions names the project path through the same filter, unquoted.

```text
If you have a shell, you can run `duolane agy wait --workspace PATH TASK_ID` in the background after agy_send_message or agy_send_review and read the printed JSON when it exits.
```

- The CLI page documents the command, its exit codes, and the version messages.
- The `agy-review` skill keeps its review subagent, which has no shell and keeps
  using `agy_get_status` with `wait_secs`; its limits name the restart message.

## Tests

- A fake bridge on a temporary socket: each exit code; nothing on either stream
  while running; exit 1 with JSON and empty standard error; the cursor carried;
  a reply without `next_cursor`, with a non-integer one, or with an unknown
  status; a bridge that answers at once, paced at 250 milliseconds; a timeout
  before and after the task is confirmed; `--timeout-secs` 0 and 86401 refused;
  a missing `--workspace` directory exits 2; `wait_secs` lowered near the
  deadline; an interrupt sends no cancel.
- One test against the real local service for a task that completes.
- The wait sentence quotes a path with `'`, a line break, and a right-to-left
  override after the filter, and the opening sentence shows the same path
  without the line break and the override.
- Bridge tests: `unsupported request; bridge X` only for valid JSON that is not
  a request, `invalid request` for end of input and invalid JSON, and no reply
  to a peer that fails the check.
- Client tests: each version message, `0.9.0` against `0.15.0`, a suffixed
  version, an invalid `X`, `invalid request` from an old bridge, and an
  old-style client still getting `agy request failed`.
