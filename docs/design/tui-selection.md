# TUI text selection

A left-button drag selects text in one pane; release requests a system clipboard
copy through OSC 52 and holds the highlight. Usage emails are included (owner,
2026-12-05). Both screens keep mouse capture, resizing, and click actions. This
document owns [monitor](monitor.md#mouse) and
[Antigravity screen](agy-screen.md#mouse) selection.

## Selectable panes

Only these visible regions register text targets:

| Screen              | Selectable region                                        | Boundary                                                                         |
| ------------------- | -------------------------------------------------------- | -------------------------------------------------------------------------------- |
| Both dashboards     | Usage cards                                              | Each card's inner rectangle                                                      |
| Both dashboards     | One-line usage band                                      | The line without its right-end slot                                              |
| Monitor Overview    | Session detail, Request detail                           | Each detail panel's inner rectangle                                              |
| Monitor Overview    | Drawer, titled `Detail`                                  | The drawer's text rectangle                                                      |
| Monitor Usage       | Claude profiles and account text, including emails       | Visible profile rows as one region; read-only Claude text in its inner rectangle |
| Monitor Usage       | Profile/account message line                             | Its visible row, separate from profile rows and buttons                          |
| Monitor Usage       | ChatGPT accounts, including emails                       | Visible table rows as one region                                                 |
| Monitor Usage       | ChatGPT accounts message line                            | Its visible row, separate from table rows and buttons                            |
| Monitor Usage       | ChatGPT subscription pane, where no accounts table shows | The pane's inner rectangle                                                       |
| Bridge Usage        | Antigravity plan                                         | The pane's inner rectangle                                                       |
| Bridge dashboard    | Live drawer, titled `Live`                               | The drawer's text rectangle                                                      |
| Bridge Task details | Project, Model, Started, Task ID, Session metadata       | The five metadata rows as one rectangle                                          |
| Bridge Task details | Outcome, Events                                          | Each panel's inner rectangle                                                     |

Each region is separate. Padding inside it is selectable; dragging never crosses
into another region. Missing regions have no target. Usage text includes plan,
quota, login, status, and shared-account text; meter glyphs copy as displayed.

| Screen  | Not selectable                                                                            | Reason                                |
| ------- | ----------------------------------------------------------------------------------------- | ------------------------------------- |
| Monitor | Sessions, Recent requests                                                                 | Rows open detail                      |
| Monitor | Active requests                                                                           | Tabular status with a resize border   |
| Monitor | Speed by model, Tokens by session                                                         | Request statistics                    |
| Bridge  | Projects, Tasks                                                                           | Rows filter a project or open details |
| Bridge  | Collapsed Projects, empty-table and small-terminal messages                               | Status outside a text pane            |
| Both    | Headers, refresh buttons, filter chips, buttons, footer hints, global notices, borders    | Controls and decoration               |
| Both    | Panel and card titles                                                                     | Controls and decoration               |
| Both    | Help, setup, profile switcher, confirmations, name entry, shutdown and permission dialogs | Modal input owns the screen           |

`src/tui/detail.rs`, `src/tui/accounts.rs`, and the bridge renderers register
regions. Monitor Recent requests is a clickable table; bridge Events is text. A
plan card's body and a plan segment of the one-line band are both text and a
target that opens the usage details. Selection changes neither layout nor
keyboard focus.

## Gesture and click

Only a left press in selectable text enters the selection state machine. Other
cells keep their current click timing. Where a cell is both text and a click
target, defer only that activation until release without movement.

1. On left-button down, clear held selection. Resize borders take precedence. A
   text press captures the last flushed viewport, anchor cell, and any click
   action with its target identity: profile name plus roster identity for a row,
   provider pane ID for focus/refresh, or the card for opening the usage
   details. Never capture only a row index.
2. A drag or release in another cell starts selection and cancels the click,
   even if it returns. Include endpoint graphemes, intervening rows, and spaces
   in reading order. Selecting Usage text never focuses a row, refreshes a
   provider, opens a confirmation, or runs an account action.
3. Clamp movement and release outside the pane to its nearest inner cell. Never
   switch targets or scroll automatically while held past an edge.
4. Release after movement copies once and holds the highlight, even on error.
   Without movement, release performs a valid captured action, otherwise only
   clears selection. Repeated release, non-left events, and button-free motion
   never copy.

Before a deferred action, revalidate current layer, view, size, and freshness.
The same action and identity must still be visible, enabled, and hit at the
release cell in the latest layout. A moved, clipped, hidden, disabled, removed,
or recreated target cancels activation. Frozen text is not authority to act;
never substitute the current row or focus. Existing account checks still apply.

A new press replaces an unfinished gesture. A non-left press or button-free
motion cancels it without copying; pointer motion keeps a held selection. Resize
drags and the monitor's OSC 22 pointer keep their behavior.

### Armed presses

The [refresh buttons](tui-layout.md#refresh-button) and
[filter chips](tui-layout.md#filter-chips) are not text, yet they act on
release, not on press:

1. A left press on one arms it. The armed press records the target, the cell,
   and the frame's layer and size, and on the bridge the permission generation
   that frame was drawn with.
2. A left release on the same cell with no movement between acts once, when the
   current layer, size, and permission generation still equal the recorded ones
   and the same target is still drawn there.
3. Movement, any key, `Event::FocusLost`, a resize, a layer or view change, a
   new press, or a permission request that becomes pending cancels the armed
   press for good: no later release completes it.

An armed press never selects text and never starts a resize.

## Copied text

Copy rendered graphemes from the pinned viewport before highlighting, not source
fields. Use a linear range with partial endpoint rows and full intervening rows.

- Join rows with LF, including wraps. Keep labels, timestamps, hanging/leading
  indents, and inter-span spaces; trim trailing ASCII spaces, with no final LF.
- Either cell of a wide grapheme selects the whole grapheme once; combining
  marks stay attached. Continuation cells add no spaces.
- Styling adds no bytes. Ellipses, `~`, abbreviated IDs, meter glyphs, and
  dropped-events markers copy as displayed.
- Never recover clipped suffixes, elided paths, hidden emails, scrolled-off
  lines, dropped events, hidden JSON fields, or capture-file contents.
- Blank-only or empty text sends nothing and leaves the clipboard unchanged.

Use renderer text sanitization and widths, including `src/tui/agy_text.rs`.
Allow no terminal controls except introduced LF separators. Highlight with `BG`
text on `TEAL`, and restore original styles on clear.

## Selection lifetime

Pin the pressed region until unmoved release or clear. Keep captured text and
styles through updates; mark its panel `SELECTING · frozen` or
`SELECTED · frozen`. Metadata uses the Task details border; Usage text uses the
Claude profiles border; a card uses its bottom border, and the one-line band
uses its right-end slot, which is never text and exists with or without a
button. Other panes, polling, retention, and permissions run.

Live stops following visually; Events keeps its follow mode or paused anchor.
Clear renders the newest snapshot at that mode/anchor. Event pruning continues;
only captured viewport text persists, and refreshes never copy.

Clear the pinned viewport and cancel an unfinished copy or deferred action when:

- A wheel event or scroll, follow, wrap, view, filter, or focus action runs.
  Clear first, then apply the existing action.
- A terminal resize, moved/resized/hidden region, or changed/missing bound
  identity. Other snapshot updates do not clear.
- Help, setup, a profile overlay, name entry, confirmation, shutdown layer, or
  bridge permission request opens or becomes pending, even before drawing.
- The app yields or restores the terminal, or receives `Event::FocusLost`.
- A key press arrives. Unmodified `Esc` clears an armed, active, or held
  selection and consumes that press; other keys clear, then act normally.

A new left press clears selection before hit testing. Clear never changes the
clipboard. Cancelled gestures cannot complete on a later release. Apply layer,
size, and frame freshness guards on press, drag, and release. Recheck the bridge
permission queue immediately before copying; a new request cancels the copy.

Enable `EnableFocusChange` with mouse capture on entry and reentry, as
[crossterm requires](https://docs.rs/crossterm/latest/crossterm/event/index.html).
`Event::FocusLost` clears without copying; `FocusGained` never resumes a
gesture. Send `DisableFocusChange` on every handoff and restore path, including
partial setup failure and the bridge watchdog. Focus reporting cancels gestures
whose release may happen outside the terminal.

## OSC 52 and terminal ownership

Encode UTF-8 with standard padded Base64 in `ESC ] 52 ; c ; <base64> ST` without
spaces. `ST` is `ESC \`; `c` means system clipboard, not primary selection, per
the [Ghostty OSC 52 protocol](https://ghostty.org/docs/vt/osc/52).

Cap extracted UTF-8, including LF, at 65,536 bytes before encoding. Above it,
send nothing, keep selection, and show
`Copy not sent: selection exceeds 64 KiB`. Never truncate or split a copy. Bound
extraction at the cap plus one byte and viewport storage by the pane.

After write and flush succeed, show `Copy sent to terminal` for two seconds.
Writes have no acknowledgment; a terminal may ignore or block them. Ghostty
exposes a
[`clipboard-write` policy](https://ghostty.org/docs/config/reference#clipboard-write).
Never claim the clipboard changed, query or read it, retry automatically, invoke
a shell clipboard tool, or add multiplexer passthrough. Terminal and multiplexer
policy determines whether a write works.

Only the terminal owner writes OSC through ratatui's writer outside
`Terminal::draw`, after a frame. Serialize write/flush with frames, pointer
output, handoffs, and restore, including the watchdog. Check ownership while
serialized; discard copies on loss. Never place OSC in widgets or logs.

On write or flush failure, show `Copy request failed`. Attempt `ST` to close a
partial sequence, invalidate the frame, and redraw without retrying the payload.
A clipboard error alone stops neither service. Copy notices replace footer hints
and their targets; permission, shutdown, connection-error, and action-error
messages take priority. Suppress a lower-priority notice rather than delay it
past two seconds.

## Security

Only a deliberate text drag and release requests a copy. Polling, model/tool
text, clicks, and permission codes cannot trigger one.

Selectable text exposes no stored credential fields. Monitor details contain
metadata and a capture path; `codex_source` is a label and token metrics are
counts. Bridge `Screen` contains metadata and events, not its login. Usage
emails, profile names, plans, and login expiry may be copied deliberately; raw
tokens remain excluded. Sign-in handoffs and permission dialogs are not targets.

Copy only eligible cells. Never read credential files, Keychain, environment
secrets, raw headers/bodies, capture files, or hidden fields for copying or
filtering. Keep redaction markers. Never log or persist selection text or OSC;
account details stay out of monitor snapshots. These rules preserve the
[credential boundary](security.md#credentials).

Errors and agent/tool text can echo secrets supplied as text. Sanitizers remove
controls, not credentials; this design cannot detect those secrets. Deliberately
selecting such visible text can copy it.

## Keyboard

Add no whole-pane copy key: keyboard focus belongs to tables, so its target
would be ambiguous and could include text the user did not select.

## Tests

Use `TestBackend`, synthetic events, fake snapshots/clock, and an in-memory
writer. No real terminal, clipboard, credentials, or provider processes. Keep
one test per rule with a legitimate and a hostile or boundary case.

- Assert region bounds, border priority, reverse ranges, Unicode, wrapping,
  padding, and visible-only extraction, including a toy Usage email.
- Cover text-only, overlapping, and control-only presses. A drag never acts; an
  unmoved overlap acts once only while its captured target stays eligible.
- Refresh while held; check frozen text and live other panes. Move, hide,
  disable, remove, or recreate a target before release; never activate another.
- Clear on view/retention changes and permission arrival. Inject `FocusLost`
  while armed, dragging, and held; late releases after `FocusGained` never act.
- Assert exact OSC for UTF-8, empty and oversized text. Fail a partial payload
  write; assert `ST`, full redraw, no retry, and honest notices.
- Keep toy secrets in excluded layers/hidden fields out of copies. Check focus
  entry/exit and handoff/watchdog restore ordering with a fake writer.
