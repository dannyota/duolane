# Monitor controls

A left click on a visible row in Sessions, Recent requests, or Events opens its
detail. Events opens the same request detail as Recent requests. The selected
detail follows the clicked identity if new activity reorders rows; if it leaves
the snapshot, show that it is no longer available.

A session's provider, model, and effort come from its request with the largest
known input token count, including active requests, with ties resolved by latest
start time; if all counts are unknown, use the latest request with a model, or
the latest request if none has a model.

## Mouse

[TUI text selection](tui-selection.md) owns pane selection and clipboard copy.

Use the existing detail panes and add mouse input to the dashboard. Keeping
clicks separate from keyboard navigation would duplicate selection logic. Single
click opens detail; `Esc` closes it. Existing keyboard shortcuts keep working.
Ignore clicks on table headers, empty space, and while help, setup, or shutdown
overlays are visible. Clicking an Active requests row does nothing; only its
bottom border responds, to resize it.

Read hit targets from the visible table rows of the last rendered frame,
including the scroll offset and the Events filter. Enable mouse capture only
while the monitor owns the terminal, and restore the terminal on setup failure
and exit. Mouse input does not change the snapshot protocol.

## Events

The Events table shows the latest 12 abnormal completions, excluding expected
thread retries. Its title shows `Retry requested: N` when the current recent
request snapshot contains such retries. They remain clickable in Recent requests
with their original HTTP 400 and detail message. The count reports requests to
retry, not completed retries. Failure totals do not change.

Mark a retry only where the proxy generates the `message-threads` capability
rejection on the Codex route. Do not classify retries by matching upstream error
text. Carry the marker as a default-false field on completed monitor snapshots
so older snapshots still render, and keep the monitor protocol version, HTTP
response, and request routing unchanged.

## Column sizing

In expanded and wide request tables, Model and Endpoint fit the table values,
with caps of 36 and 12 cells. Expanded and wide Sessions use the same Model cap.
Project can grow to 40 cells while preserving the flexible column's minimum
space. Active requests leave spare space after the metrics; Recent requests give
it to Details when present. Widths stay stable while scrolling. Long model and
project values are ellipsized.

## Views

The header shows two tabs, `1 Overview` and `2 Usage`, with the open one
highlighted, then the [profile chip](monitor-accounts.md#quick-switch) in the
in-process monitor. The key or a left click on a tab opens that view. The footer
shows the hints that apply to the open view: `Tab` in Overview, `r` in Usage,
and `n` in the in-process monitor. The hints for `q`, `?`, `b`, `Tab`, `r`, `n`,
`1`, and `2` are click targets that act as their keys. `Enter` and navigation
hints are not targets, because they act on a selection.

In the in-process Unix monitor, `s` asks to
[switch the selected session](monitor-accounts.md#switch-a-session-in-place)
only when Overview has Sessions focus, a session row is selected, no overlay is
open, and no account action is active. Show its hint only under those conditions
and when `CLAUDE_CONFIG_DIR` does not disable profile controls. The `s` hint is
not clickable. The attached and demo monitors never show or handle this
shortcut.

A click on a tab or hint is ignored while help, setup, shutdown, profile
confirmation, or the profile switcher overlay is visible, while a banner covers
the footer, and when the terminal size differs from the frame the targets came
from. Only a table row opens a detail.

Dim text uses a color with a contrast of at least 4.5 to 1 on the background.

## Overview

From the top: the lane summary, Sessions, Active requests, Recent requests, and
Events.

- The lane summary has one cell for Claude, one for Codex, and one for
  [connections](#connections). A lane cell counts requests by provider, so the
  Codex cell includes requests sent with an OpenAI API key. It shows the active
  and [queued](#request-phases) request counts, and the median Wait and the
  pooled rate of the lane's recent requests.
- The Codex cell shows the bars of the [reported limits](#reported-limits),
  which belong to the ChatGPT subscription alone. A bar is labeled `5h` or
  `week` only when its window length is 300 or 10,080 minutes, and `Primary` or
  `Secondary` otherwise. The Claude cell of the in-process monitor shows the
  bars of the profile with the newest [plan usage](#usage) observation and names
  it. The attached and demo monitors show no Claude bars.
- Sessions is as tall as its rows, up to 30% of the height. Events is one line
  while it has no rows, and up to 25% of the height otherwise. Active requests
  has a fixed height, 10 lines with borders at start, so it does not move as
  requests come and go. Recent requests takes the rest.
- Dragging the bottom border of Active requests with the left mouse button sets
  its height for the rest of the monitor's run. Active requests keeps at least 3
  lines and leaves Recent requests at least 3; a smaller terminal shrinks it to
  fit without forgetting the chosen height. Any other click on that border does
  nothing.
- In Ghostty, Kitty, and foot the pointer shows `ns-resize` while it is over
  that border or dragging it, through
  [OSC 22](https://ghostty.org/docs/vt/osc/22), and `default` otherwise. The
  monitor tracks the last mouse position and recomputes the shape after each
  frame, so an overlay, another view, or a moved border also restores it. It
  resets the shape when it stops drawing, on every exit path including a panic,
  before the terminal is restored. Writing the sequence is best effort: a failed
  write neither stops the monitor nor changes how it exits.
- The terminal is recognized from `TERM_PROGRAM` `ghostty` or `TERM`
  `xterm-ghostty`, `xterm-kitty`, `foot`, or `foot-extra`. Inside tmux or
  screen, seen from `TMUX`, `STY`, `TERM_PROGRAM` `tmux`, or a `TERM` starting
  with `tmux` or `screen`, and in any other terminal, no sequence is sent,
  because terminals disagree on shape names and some print what they do not
  parse. WezTerm does not handle OSC 22.
- Sessions shows a Queue count after the active count. The row for requests
  without a session counts them too.
- Below the expanded width the summary cells stack, each one full-width line
  without bars, and the tables omit Queue, the timeline, Wait, First, and the
  bars. A one-line lane cell shows `active A queued Q` and the pooled rate,
  without the profile name. A one-line Connections cell shows
  `queue Q reuse R%`, and appends `fallback N` and `403 N` only when they are
  not zero.

A pooled rate is the output tokens counted during generation, summed over the
requests that report both tokens and a generation time, divided by the sum of
those times.

### Request phases

The request status in the snapshot keeps its values. The dashboard derives a
phase for an active request from the status and the times below:

| Phase        | From                                     | Until                    |
| ------------ | ---------------------------------------- | ------------------------ |
| `queued #n`  | It needs a new WebSocket handshake       | Its handshake starts     |
| `connecting` | It is sent upstream, or leaves the queue | The first upstream event |
| `thinking`   | The first upstream event                 | The first output         |
| `streaming`  | The first output                         | The request ends         |

- The queue rule applies to each attempt. An attempt is queued from the moment
  it needs a new handshake, before it waits for one of the handshake slots,
  until its handshake starts or the request is cancelled. `n` is its place among
  the queued attempts in arrival order. An attempt over HTTP or on a reused
  socket is never queued.
- A request shows `queued #n` whenever its current attempt is queued, including
  a retry after the first upstream event.
- The first upstream event is recorded once for the request, where duolane
  receives it, on every transport, whether or not its output is held. A retry
  does not move it, so the timeline counts the time a retry takes, with any
  second wait in the queue, as `thinking`.
- The first output is the first content delivered to the client that has
  meaning, on every endpoint: a non-empty text or reasoning delta, or the start
  of a tool block. Framing alone is not output, so an empty completion and a
  buffered response have no first output.
- A status with no phase, such as compaction, shows as it does today.

Active requests shows the phase and a timeline of one cell per second: wait
cells for `queued` and `connecting`, then `thinking` cells, then `streaming`
cells, each in its own color. A timeline longer than its column is scaled to
fit. The table title carries the legend.

Recent requests shows three times from the arrival of the request: Wait, to the
first upstream event; First, to the first output; and Total. A time that was not
measured shows `-`. A bar repeats Wait and the remaining time at one cell per
second. Rate is unchanged: each request keeps its token rate over its generation
time, or its byte or event rate when it reports no tokens, so Rate excludes
Wait.

The queue place, the first upstream event, and the first output are optional
fields on active and completed requests in the snapshot. A snapshot without them
shows `-`, and the monitor protocol version does not change.

### Connections

The Codex transport reports counters for its
[WebSocket handshakes and pool](codex.md#transport-and-retries): queued
requests, handshakes in flight, the current start spacing, and, since the proxy
started, WebSocket requests sent on a reused socket and on a new one, HTTP
fallbacks, and origin 403 responses. The cell shows the queue length, handshakes
in flight, the most starts per second the spacing allows, the share of WebSocket
requests that reused a socket, and the last two counts under the labels
`HTTP fallbacks` and `origin 403`. Its border is yellow while the queue is not
empty.

The counters are an optional snapshot field. They hold numbers only: no URL,
header, account, or conversation value.

## Usage

`1` opens Overview and `2` opens Usage. The view shows the Claude profiles and
the ChatGPT subscription with their limits, then Speed by model and Tokens by
session. The in-process monitor adds the
[profile state](monitor-accounts.md#profile-state), the
[account details](monitor-accounts.md#account-details), and the
[account actions](monitor-accounts.md#account-actions).

[TUI text selection](tui-selection.md#selectable-panes) covers visible
profile/account text and emails, the message line, and text in the Claude,
ChatGPT subscription, and Antigravity plan panes. Buttons remain separate
controls; Speed by model and Tokens by session remain outside selection.

- A limit window is a bar with its percent used and reset time. The bar is
  yellow from 50% and red from 80%.
- The in-process monitor shows [live usage](live-usage.md) for the Claude
  profiles, the ChatGPT subscription, and on Unix the Antigravity plan: it asks
  the providers when Usage opens, on `r`, and every 5 minutes while Usage is
  open, and shows a number only while it is fresh. The attached and demo
  monitors show `Unknown` for Claude profiles, keep the
  [reported limits](#reported-limits) and their stale rule for the ChatGPT
  subscription, and no profile name or plan usage crosses the snapshot.
- Speed by model groups the recent requests in the snapshot by provider, model,
  and effort. Each row shows the request count, the median Wait, the median
  generation time, the median output tokens, the pooled rate, and a bar of the
  two medians at one cell per half second.
- Model and Project take the width of their longest value, up to 36 and 24 cells
  from a pane of 100 cells and 14 cells below it, so a header or a value is cut
  only at its cap.
- Tokens by session lists each session's input and output tokens and its share
  of all output tokens, as a number and a bar.
- The bars take the width the other columns leave. The two tables share the
  height below the limits by their row counts, and a table that does not fit
  shows the rows that fit and the number left out.
- The in-process monitor shows the Claude profiles as the
  [profile table](monitor-accounts.md#profile-table), one line per profile.
- The ChatGPT pane shows one line per window when it has room. Otherwise it uses
  compact lines. A compact line gives for each window a short label, the
  percent, and the time left until the reset, such as `5h 42% 1h54m`; then a
  bar, only when cells remain. A window with no reset time shows `-` there, and
  one whose reset has passed shows `passed`. The pane has its name in its title,
  so its compact lines start at the windows, on one line or one line per window.
  A non-standard ChatGPT window uses its length as the label, such as `120m`.
  The stale marker is never dropped while a value shows.
- The confirmation for a profile change is an overlay, so it fits a terminal of
  80 by 24. `Enter` saves only when the terminal still has the size of the frame
  that showed the confirmation. The Claude pane keeps showing the saved profile
  and the `CLAUDE_CONFIG_DIR` message.

Arrow keys or a row click move the focus without changing the selected profile.
On selectable text, an unmoved release completes the click; dragging only
selects text, as the [gesture contract](tui-selection.md#gesture-and-click)
defines. `Enter` opens a confirmation for a different Claude profile; `Enter`
confirms it and `Esc` cancels. Display both the focused row and the profile
selected for the next launch. Keep the existing shutdown and help controls in
both views. At narrow widths the Claude profiles and the ChatGPT subscription
stack; at wide widths they sit side by side. The read-only monitors sit side by
side from 90 cells. The in-process monitor does so from 180 cells, because its
table needs the width, and gives the ChatGPT pane 52 cells. When the in-process
monitor shows the [Antigravity pane](live-usage.md#antigravity-plan), it sits
below the ChatGPT pane in that 52-cell column, or below it in the stack at
narrow widths, and the two panes share the column's height by their line counts.

Only the in-process monitor on Unix can change the profile. It reuses the
checked selector and locks from [`accounts use`](claude-accounts.md#commands)
and rejects a confirmation if the selection changed since it was displayed. It
changes only the next launch's selection through those controls. A running
session uses the separate
[session switch](monitor-accounts.md#switch-a-session-in-place). Neither path
bypasses `CLAUDE_CONFIG_DIR`, rotates accounts automatically, or changes Codex
source order. Disable the choice if that variable is set in the monitor's
environment and explain the override. The attached and demo monitors do not read
or modify the local account store. They do not receive profile names or
selection state over HTTP.

`r` reloads the local names and saved choice. Entering Usage also reads the
local roster. These reads make no provider request. A registered profile is not
evidence that its login is still valid;
[account details](monitor-accounts.md#account-details) report the login
separately.

### Reported limits

Show the last usable ChatGPT subscription report that an authenticated streaming
Codex Messages attempt received from `codex.rate_limits` over HTTP or WebSocket.
Buffered requests do not update the view. Its windows report percent used,
window length, and reset time when present. Keep one report in memory and record
when it was observed. Bind it to the authenticated account using the existing
private account binding. Capture the generation when each attempt binds its
credentials, before reading events. Clear the report when a later bound attempt
changes the account; publish only if the captured generation is still current.
Do not show a report for an unbound attempt. An account change outside the proxy
is not known until the proxy observes it, so the view says last reported, not
live usage.

Expose only those bounded window values and the observation time as an optional
monitor snapshot field. Do not include account identifiers, account bindings,
raw headers/events, login state, or profile metadata in that field. Keep the
monitor protocol version and request responses unchanged. Older snapshots
without the field show `Unknown` for the ChatGPT subscription.

Show `Unknown` for missing or invalid percent/reset fields, including Claude
profiles with no verified attribution. A report with no usable window leaves the
previous usable report and observation time unchanged. Never copy one account's
numbers to another or infer a limit from tokens. Show a report as stale after 15
minutes or when a reported reset passes; a reset does not imply zero usage.
Quotas are observations, not reasons to automatically change accounts. OpenAI
API keys are not ChatGPT subscription windows and never contribute to this
report.
