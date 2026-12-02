# Antigravity bridge screen

The interactive screen of `duolane agy serve` shows what every Antigravity task
of every project is doing and, in review mode, asks for permission decisions. A
bridge without a terminal keeps its plain output. The
[Antigravity design](antigravity.md) owns the bridge, its limits, and the
approval rules; this document owns what the screen shows and which keys act.

## Approaches

The owner chose a dashboard with a live event drawer (owner, 2026-11-30).

- Dashboard, chosen: a projects table above one table of all tasks, task details
  on `Enter`, and a drawer that follows the selected task. Every project stays
  visible at a glance, and the layout narrows cleanly.
- Split view, rejected: a project list beside the selected project's tasks and a
  live log. It hides the other projects' running and failed tasks and leaves too
  little width below about 100 columns.
- Status lines, replaced: counts only, with no task, model, or failure detail.

## Look

The screen follows the proxy monitor: its dark palette, a header and a footer
row on the panel color, rounded panel borders, teal for titles, keys, and the
focused panel, blue for running, green for done, red for failed, grey for
cancelled, yellow for warnings, and purple for model names. Every status also
has a symbol and a word, so no state depends on color alone.

## Dashboard

- Header: `duolane agy`, the permission mode as a badge (`BYPASS` black on
  yellow, `REVIEW` black on green), and on the right the time since the bridge
  started and `agy N/50`, where N counts reserved process slots, including
  management operations. N is yellow from 40 and red at 50. In review mode a
  pending count badge appears beside the mode while requests wait; bypass mode
  shows no pending count.
- Projects: one row per open project with the path, the running, done, failed,
  and cancelled counts of the tasks the bridge retains for it, and the time
  since its last activity, the latest start or end of one of its tasks. Paths
  start with `~` for the home directory and lose their middle, not their last
  component, when too long. Counts are right aligned, a zero shows as a dim `·`,
  and a failure count shows as `!N` in bold red. `failed` includes the timed out
  and unconfirmed-cancellation outcomes. Rows sort by running count, then failed
  count, then most recent activity, then path. At most five rows show; the panel
  title shows `a–b of N` when more exist, and the list scrolls to keep the
  selected project visible.
- Tasks: every retained task, running tasks first by newest start, then finished
  tasks by newest end, then by task ID. Columns: status, project (last path
  component), session, model, elapsed time right aligned, and the last event.
  The session column shows the title the bridge last read for that session from
  a list, create, or resume result, and
  `(untitled · <first 8 characters of the ID>)` otherwise, dimmed. The model
  shows `…` until the session reports one. The last event shows its kind and
  text; a finished task shows its outcome instead, with a failure's
  client-facing message in red. The selected row has a teal marker and the
  selection background, and its secondary text is brightened to keep contrast.
- Live drawer: the newest events of the selected task. It always follows new
  events; scrolling happens only in task details. `l` toggles it, and it is on
  by default when the terminal has at least 30 rows. A resolved permission shows
  its outcome and reason in words, such as
  `permission · rejected · too large to review`, in red when rejected.
- Footer: the keys for the current view.

The selection, the details view, and any prompt are bound to a task ID, not to a
row, so a task that moves keeps its selection. When the selected task is no
longer retained, the dashboard selection moves to the first row. Open task
details keep their task ID; they say that the task is no longer retained, and
`Esc` goes back.

## Task details

`Enter` on a task replaces the dashboard with its details: the session title and
status in the border title, then the project, model, start time and elapsed
time, task ID, and session ID. A failed, timed out, unconfirmed, or cancelled
task shows its outcome and client-facing message in a block above the events.
The events are the task's retained events, each with the time it was received:
agent text, tool calls with their title and status, and permission events. A
tool call and its completion share one line. Agent text wraps with a hanging
indent, and `w` toggles wrapping. When older events were dropped to stay within
the bound, the first line says so, and an update whose start was dropped shows
on its own. `↑` `↓` scroll; the title shows `FOLLOWING` while the view stays at
the newest event and `PAUSED · a–b/n` otherwise, and `f` follows again. `Esc`
goes back.

## Keys

| Key      | Dashboard                                      | Task details          |
| -------- | ---------------------------------------------- | --------------------- |
| `↑` `↓`  | Select a row in the focused table              | Scroll events         |
| `Tab`    | Move focus between the visible tables          |                       |
| `Enter`  | Tasks: open details; Projects: filter by it    |                       |
| `p`      | Filter by the selected row's project, or clear |                       |
| `l`      | Toggle the live drawer                         |                       |
| `f`      |                                                | Follow newest events  |
| `w`      |                                                | Toggle wrapping       |
| `c`      | Cancel the selected running task               | Cancel this task      |
| `?`      | Show all keys                                  | Show all keys         |
| `Esc`    | Clear a filter                                 | Back to the dashboard |
| `q` `^C` | Stop the bridge                                | Stop the bridge       |

`Enter` on a project applies its filter and moves focus to Tasks; the Tasks
title then names the filter. When Projects collapses on a small terminal, focus
moves to Tasks. `c` is dimmed for a finished task.

`c` and `q` ask first when they would stop work. The footer shows
`Cancel <session> · <project> · <task ID prefix>? y/N` or
`N tasks running. Stop the bridge? y/N`. Only `y` confirms; any other key
dismisses the prompt and does nothing else. `y` cancels the task only if that
task ID is still running; otherwise the footer says the task already finished.

Each key acts on one layer only, from the top: the permission dialog, then a
prompt, then help, then the view. While help is open, `?` or `Esc` closes it and
every other key is ignored.

## Permission requests

Review mode shows each request in a dialog over whatever view is open, including
task details and help. Every rule of the
[approval flow](antigravity.md#permissions-and-limits) holds: the queue, the
expiry, the discarded keys, the approval code, bracketed paste, and the check at
confirmation that the request, its content, and the terminal size are unchanged.

- The dialog takes all input while it is open. Opening it dismisses any `c` or
  `q` prompt, and keys queued before it was drawn are discarded; the input drain
  continues until no input is pending before the dialog accepts a key. `Ctrl+C`
  follows the existing stop flow, including its confirmation when tasks run, and
  clears what was typed; stopping rejects pending requests.
- The dialog shows the whole project path, the session, the tool, and the
  complete action, escaped the way the approval design requires, so two
  different actions never look the same. There is no scrolling and no line
  limit. The code and its input line are drawn only when one frame shows the
  path, the whole action, and them together. If they do not fit, the dialog says
  `Resize to review · Esc to reject`; `Esc` rejects at once, `Ctrl+C` follows
  the stop flow, and no other key acts.
- The title shows the queue position and the time left, measured from when the
  bridge received the request: `Permission request 1 of 2 · expires in 52s`, red
  below 10 seconds. The queue count and the request shown are read together. The
  next request is never shown beside the buttons.
- A working directory is shown in yellow with `differs from project` only when
  the action names one and it differs from the project path.
- `Esc Reject` is marked as the safe choice. Below the action the dialog shows
  `Type K7PM and press Enter to allow once` with the current code in black on
  yellow, and an input line with what was typed. Letters are accepted in either
  case and `Backspace` edits. `Enter` with the exact code allows the request
  once; `Enter` with anything else clears the input and shows a new code. Keys
  read before the frame with the code was written are discarded. A fifth
  character or any key outside the code alphabet, `Backspace`, `Enter`, `Esc`,
  and `Ctrl+C` clears the input and shows a new code. A key with `Alt` counts as
  `Esc`, because a terminal can merge `Esc` with the next key. A marked paste, a
  different request shown, a change to the shown request's content, or a resize
  cancels the code and clears the input; the next frame that shows the whole
  request draws a new one, and a frame that cannot show it has no code. A code
  is generated only for the frame that draws it and always differs from the last
  code shown.

## Small terminals

Below 100 columns or 30 rows the dashboard collapses: Projects becomes one
summary line (`Projects 3 · 2 running · !1 failed`), the model column and the
live drawer are hidden, the header drops the uptime, and the footer shortens its
labels. Below 60 columns or 16 rows the screen shows only the terminal size and
the size it needs; in review mode it also shows the number of waiting requests
and the time left on the oldest, so a request does not expire unseen; with one
row, the size and the request count share it when the columns allow. `Ctrl+C`
follows the stop flow at every size: its prompt shortens to `Stop? y/N`, and
where that does not fit a second `Ctrl+C` confirms. A request that does not fit
can only be rejected.

## Other states

- No tasks yet: the Tasks panel says that Claude Code sessions reach this bridge
  through `duolane agy mcp` and that no task has started.
- Process limit: `agy 50/50` in red and a footer note that new operations fail
  until a slot is free.
- Stopping: the screen restores the terminal right away; cleanup continues as
  the Antigravity design defines and draws nothing more.

## Data and safety

The screen reads a snapshot from the bridge on each frame. The bridge records
its start time; for each task its start and end times, the project, session ID,
model when known, status, and outcome; and for each event the time it was
received. It keeps the last verified title of each session in memory, bounded
per project like its tasks. The screen reads the retained events only of the
task it shows in details or the drawer. The permission queue entry carries the
request's session ID and its expiry deadline. Nothing here starts an `agy`
process or reads a credential.

All text from Antigravity and from clients, including titles, tool titles, agent
text, paths, IDs, and model names, is untrusted. Outside the permission dialog,
escape sequences, control characters, bidirectional controls, and invisible
format characters are removed, except a zero-width joiner inside an emoji
sequence, and text is cut or wrapped at grapheme cluster boundaries by terminal
cell width. Inside the dialog the approval design's escaping applies instead.

The screen cannot change the permission mode, and nothing but its own review
dialog can approve a request.
