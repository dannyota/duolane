# Monitor controls

A left click on a visible row in Sessions or Recent requests, or `Enter` on the
selected row, opens its detail in place of Sessions. The detail stays bound to
the identity of its session or request when new activity reorders rows or `f`
changes the chip; if it leaves the snapshot, show that it is no longer
available. [TUI layout](tui-layout.md) owns the bands, usage cards, refresh
buttons, filter chips, drawer, and collapse rule this screen shares with the
bridge.

A session's provider, model, and effort come from its request with the largest
known input token count, including active requests, with ties resolved by latest
start time; if all counts are unknown, use the latest request with a model, or
the latest request if none has a model.

## Mouse

[TUI text selection](tui-selection.md) owns pane selection and clipboard copy.

Use the existing detail panes and add mouse input to the dashboard. Keeping
clicks separate from keyboard navigation would duplicate selection logic. Single
click opens detail; `Esc` closes it. Existing keyboard shortcuts keep working.
Ignore clicks on table headers, empty space, the drawer, and while help, setup,
or shutdown overlays are visible. Clicking an Active requests row does nothing;
only its bottom border responds, to resize it. Cards, refresh buttons, and chips
follow [TUI layout](tui-layout.md#mouse-and-safety).

Read hit targets from the visible table rows of the last rendered frame,
including the scroll offset and the chip in force. Enable mouse capture only
while the monitor owns the terminal, and restore the terminal on setup failure
and exit. Mouse input does not change the snapshot protocol.

## Request filters

The Recent requests title carries the [filter chips](tui-layout.md#filter-chips)
`All`, `Claude`, `Codex`, and `Errors`. `Claude` and `Codex` show the requests
of that provider; `Codex` includes requests sent with an OpenAI API key.
`Errors` shows the abnormal completions: requests that failed, ended with HTTP
400 or above, or carry an error message, excluding expected thread retries. Its
chip counts them.

The title shows `Retry requested: N` under every chip when the current recent
request snapshot contains such retries. They stay in `All` and `Codex` with
their original HTTP 400 and detail message. The count reports requests to retry,
not completed retries. Failure totals do not change.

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

The monitor has two views, Overview and [Usage](#usage), and no tabs. The header
shows the title, `Usage` while Usage is open, the
[profile chip](monitor-accounts.md#quick-switch) in the in-process monitor, and
the server information. `u`, its footer hint, or a click on the body of the
Claude or Codex card opens Usage, and `Esc` returns to Overview, as
[bands](tui-layout.md#bands) defines.

When the terminal closes, the dashboard ends, also when no signal arrives.
`duolane monitor` and `duolane demo` exit. `duolane serve` shuts down as on
`SIGHUP`, gives open requests at most 30 seconds, then forces the quit with exit
status 130, as a second `Ctrl-C` does. With or without a dashboard, a second
`SIGTERM`, `SIGINT`, or `SIGHUP` during its shutdown does so at once. A terminal
error after a hang-up is that hang-up, never a failure of its own. A `SIGHUP`
within 1 second of another counts as the same one, because a shell and the
kernel can both report one closed terminal. crossterm 0.29 never returns from a
read of a closed terminal
([source](https://github.com/crossterm-rs/crossterm/blob/0.29/src/event/source/unix/mio.rs)),
so a separate thread reads, checks for a hang-up before each read, and is never
waited for without a limit. It can spin only until the process exits.

The footer shows the hints that apply to the open view:

- Overview: `q`, `?`, `b`, `Tab`, `Enter`, `u`, `f`, and `l`.
- Usage: `q`, `?`, `b`, `Enter`, `r`, and `Esc`.
- Both views add `n` in the in-process monitor.

The hints for `q`, `?`, `b`, `Tab`, `u`, `f`, `l`, `r`, `n`, and `Esc` are click
targets that act as their keys. `Enter` and navigation hints are not targets,
because they act on a selection. `r` in Overview refreshes the
[plan cards](tui-layout.md#refresh-button) and has no hint, because the cards
carry its button. `l` toggles the [drawer](#drawer) in Overview and starts a
sign in in Usage.

In the in-process Unix monitor, `s` asks to
[switch the selected session](monitor-accounts.md#switch-a-session-in-place)
only when Overview has Sessions focus, a session row is selected, no overlay is
open, and no account action is active. Show its hint only under those conditions
and when `CLAUDE_CONFIG_DIR` does not disable profile controls. The `s` hint is
not clickable. In the same monitor, `o` opens the
[previous-profile session reminder](monitor-notices.md#sessions-on-the-previous-profile)
overlay while that reminder is active, and `Esc` on Overview dismisses a visible
[limit notice or session reminder](monitor-notices.md#placement-and-priority)
footer banner when nothing on top takes it first. The attached and demo monitors
never show or handle these shortcuts or notices.

A click on a hint, card, refresh button, or chip is ignored while help, setup,
shutdown, profile confirmation, the profile switcher, or the session reminder
overlay is visible, and when the terminal size differs from the frame the
targets came from. A hint click is also ignored while a banner covers the
footer. Only a table row opens a detail.

Dim text uses a color with a contrast of at least 4.5 to 1 on the background.

## Overview

From the top: the [usage cards](#usage-cards), Sessions, Active requests, Recent
requests, and the [drawer](#drawer).

- Sessions is as tall as its rows, up to 30% of the height. Active requests has
  a fixed height, 10 lines with borders at start, so it does not move as
  requests come and go. Recent requests takes the rest and keeps at least 4
  lines with borders; when rows run short, Active requests shrinks first, down
  to 3 lines.
- A session or request detail opens in place of Sessions and hides the drawer.
  Its height `D` with borders is 15 rows for a session and 19 for a request,
  plus one each for an error message and a capture path. With a detail open the
  cards keep their full height while the terminal has `D + 15` rows and the
  [full band size](tui-layout.md#collapse), become one line from `D + 10` rows,
  and hide below that. Below `D + 9` rows the detail takes the rows left after
  the header, the footer, and the minimums of Active requests and Recent
  requests.
- Dragging the bottom border of Active requests with the left mouse button sets
  its height for the rest of the monitor's run. Active requests keeps at least 3
  lines and leaves Recent requests at least 4; a smaller terminal shrinks it to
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
- Below the expanded width the tables omit Queue, the timeline, Wait, First, and
  the bars, and the cards become one line, as [collapse](tui-layout.md#collapse)
  defines.

A pooled rate is the output tokens counted during generation, summed over the
requests that report both tokens and a generation time, divided by the sum of
those times.

### Usage cards

Claude and Codex are [plan cards](tui-layout.md#usage-cards), each with its `5h`
and `week` window lines, a traffic line, and one more line. Connections is the
other card.

- The traffic line counts the lane's requests by provider, so the Codex card
  includes requests sent with an OpenAI API key. It shows the active and
  [queued](#request-phases) request counts, and the median Wait and the pooled
  rate of the lane's recent requests.
- The in-process monitor on Unix titles the Claude card `Claude · <profile>`. It
  names the registered profile, or `default`, with the newest
  [use time](claude-accounts.md#plan-usage) in the proxy's in-memory map, so a
  profile whose plan reports no limits is named too. When neither `default` nor
  any registered profile has a use time, it names the profile saved for the next
  launch. The card shows that profile's [live usage](live-usage.md) by the rules
  of its row in Usage, and never takes numbers from the record. Overview keeps
  the roster and that profile's
  [account details](monitor-accounts.md#account-details) current. When the named
  profile changes, the card refreshes the new one at once, within the 30 second
  floor of [when it runs](live-usage.md#when-it-runs). When there is neither a
  use time nor a saved profile, such as when the roster cannot be read, the
  title names none and the card shows `not checked` with no refresh button.
- The Claude card's last line reads
  `N more profiles · fullest week P% <profile>`. N counts the other profiles.
  The named profile is the other profile with the highest fresh `WEEK` percent
  used, an earlier row winning a tie, leaving out profiles known to hold the
  card profile's account. P follows the `%` display. With no such fresh value
  the line reads `N more profiles · none fresh`, and with no other profile it is
  empty.
- The Codex card shows the windows of the ChatGPT subscription. A window is
  labeled `5h` or `week` only when its length is 300 or 10,080 minutes, and
  `Primary` or `Secondary` otherwise. The in-process monitor on Unix shows the
  same live value as the ChatGPT pane in Usage, and `Unknown` with no refresh
  button when it cannot ask for live ChatGPT usage.
- The in-process [Codex card](monitor-codex-accounts.md#codex-card) also names
  the ChatGPT account and summarizes the other accounts.
- With no other account, the Codex card's last line reads
  `API key requests N · outside the plan`. N counts the active and recent
  requests in the snapshot whose `codex_source` label is `api key` or starts
  with `api key (from`, the label the proxy writes when a request goes out with
  an OpenAI API key. Every snapshot already carries that label, so no field is
  added; a request without it is not counted.
- The attached and demo monitors, and the in-process monitor off Unix, title the
  Claude card `Claude` and show `Unknown` with no last line. Their Codex card
  shows the [reported limits](#reported-limits) and their stale rule, with the
  age as text. Neither card has a refresh button, because these monitors cannot
  ask a provider.
- Connections shows the [connections](#connections) counters. In the one-line
  band its short form is `queue Q reuse R%`, with `fallback N` and `403 N` only
  when they are not zero.

### Drawer

The monitor's [drawer](tui-layout.md#drawer), titled `Detail`, previews the
session or request selected by keyboard in the focused table. It shows the
fields of the detail that row opens, in the same order, as `label value` pairs
two spaces apart, wrapped between pairs and cut at its last line, or
`No session selected` and `No request selected`. A pair wider than a line is cut
with `…`. It is 5 rows tall with its borders and on by default. It hides below
the [full band size](tui-layout.md#collapse), while a full detail is open, and
when `l` turned it off. A single click on a row still opens the full detail.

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

Usage is the monitor's usage details, opened from Overview as [views](#views)
defines. It shows the Claude profiles and the ChatGPT subscription with their
limits, then Speed by model and Tokens by session. The in-process monitor adds
the [profile state](monitor-accounts.md#profile-state), the
[account details](monitor-accounts.md#account-details), and the
[account actions](monitor-accounts.md#account-actions). On macOS and Linux with
the `chatgpt` source enabled, it shows a table of
[ChatGPT accounts](monitor-codex-accounts.md) in place of the ChatGPT pane; that
page owns the table, its layout, and its focus.

[TUI text selection](tui-selection.md#selectable-panes) covers visible
profile/account text and emails, the message line, and text in the Claude and
ChatGPT subscription panes. Buttons remain separate controls; Speed by model and
Tokens by session remain outside selection.

- A limit window is a bar with its percent used and reset time. The bar is
  yellow from 50% and red from 80%, and shows the
  [pace tick and marks](tui-layout.md#pace-tick-and-marks).
- The in-process monitor shows [live usage](live-usage.md) for the Claude
  profiles and the ChatGPT subscription, asked as
  [when it runs](live-usage.md#when-it-runs) defines. It shows a number only
  while it is fresh. The attached and demo monitors show `Unknown` for Claude
  profiles, keep the [reported limits](#reported-limits) and their stale rule
  for the ChatGPT subscription, and no profile name or plan usage crosses the
  snapshot.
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
confirms it and `Esc` cancels. With no confirmation open, `Esc` returns to
Overview. Display both the focused row and the profile selected for the next
launch. Keep the existing shutdown and help controls in both views. The
in-process monitor stacks the Claude profiles above the ChatGPT accounts or pane
at every width, as
[layout and focus](monitor-codex-accounts.md#layout-and-focus) defines. The
read-only monitors stack them below 90 cells and put them side by side from
there.

Only the in-process monitor on Unix can change the profile. It reuses the
checked selector and locks from [`accounts use`](claude-accounts.md#commands)
and rejects a confirmation if the selection changed since it was displayed. It
changes only the next launch's selection through those controls. A running
session uses the separate
[session switch](monitor-accounts.md#switch-a-session-in-place). Neither path
bypasses `CLAUDE_CONFIG_DIR`, rotates accounts automatically, or changes Codex
source order. Disable the choice if that variable is set in the monitor's
environment and explain the override. The attached and demo monitors do not read
or modify the local account store. They do not receive profile names, launch
identifiers, or selection state over HTTP.

`r` in Usage reloads the local names and saved choice. Entering Usage also reads
the local roster. These reads make no provider request. A registered profile is
not evidence that its login is still valid;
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
