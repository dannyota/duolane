# Waiting for an Antigravity task

`duolane agy send` returns a task ID at once, and nothing tells the caller when
the task ends. A Claude Code session that starts a task and goes on with other
work has to keep asking `status`. This document owns `duolane agy wait` and the
bridge version error; the [Antigravity design](antigravity.md) owns tasks and
`status`.

## Approaches

- A `wait` command that exits when the task ends, chosen. A caller runs it in
  the background, and Claude Code reports a finished background command on its
  own, so the session learns about the end without asking again.
- A notification from the bridge, rejected: the MCP adapter has no channel that
  reaches the session between turns, and a push needs a listener per client.
- Keep the caller's own `status` loop, rejected: every caller writes the same
  cursor loop, and a loop that drops `next_cursor` stops at once.

## Command

`duolane agy wait TASK_ID [--timeout-secs N]`

- It sends `status` requests with `wait_secs` 60, each from the previous
  `next_cursor`, until the status is one of `completed`, `cancelled`,
  `timed_out`, `failed`, or `cancellation_unconfirmed`. It uses only the
  existing `status` request, so it works with any bridge that has `wait_secs`.
- It prints nothing while the task runs. When the task ends, it prints the last
  status reply once as JSON on standard output, without `events`, so `result`,
  `stop_reason`, and the flags are there. Text passes the same terminal filter
  as `status`.
- `--timeout-secs` bounds the whole wait, from 1 to 86400 seconds; without it,
  the command waits as long as the task runs. The task's own deadline still ends
  it.
- An interrupt stops the command and leaves the task running; only
  `duolane agy cancel` cancels it.

| Exit code | Meaning                                                                                                                      |
| --------- | ---------------------------------------------------------------------------------------------------------------------------- |
| 0         | The task completed.                                                                                                          |
| 1         | The task ended as `cancelled`, `timed_out`, `failed`, or `cancellation_unconfirmed`.                                         |
| 2         | The command failed: the bridge is unreachable, the task is unknown, or a reply is invalid. A message goes to standard error. |
| 124       | `--timeout-secs` passed while the task still runs. Standard error says so.                                                   |

## Bridge version error

The bridge rejects a request frame it cannot parse, and a CLI newer than the
running bridge then reported only `agy request failed`. From this version on,
the bridge answers a frame that does not parse with the error
`unsupported request` and its own version. Every client of the local socket, the
CLI and the MCP adapter, turns that into
`the running bridge is version X and this CLI is Y; restart duolane agy serve`.
A bridge older than this version still answers `agy request failed`, so the
message helps from the next upgrade on. The version is the crate version, sent
only to a peer that passed the same-user check.

## Plugin

The `agy-review` skill and the CLI page tell a caller that can run commands in
the background to start `duolane agy wait TASK_ID` that way after
`agy_send_message` or `agy_send_review`, and to read the printed JSON when it
exits. The `agy-reviewer` subagent has no shell, so it keeps using
`agy_get_status` with `wait_secs`.

## Tests

A fake bridge on a temporary socket covers each exit code, a cursor carried
across replies, a reply without `next_cursor`, the timeout, and that an
interrupt sends no cancel. A bridge test covers the `unsupported request` reply,
and CLI and MCP tests cover the restart message.
