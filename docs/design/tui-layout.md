# TUI layout

The proxy monitor (`duolane`) and the Antigravity bridge screen
(`duolane agy serve`) share one layout with plan usage always on screen (owner,
2026-12-08). This document owns what both screens share: the bands, the usage
cards, the refresh button, the pace tick, the filter chips, the drawer, and the
collapse rule. [Monitor controls](monitor.md) and the
[bridge screen](agy-screen.md) own what each screen puts in them, and
[live usage](live-usage.md) owns how a value is read, when, and which state it
is in.

## Bands

A dashboard draws five bands, from the top:

1. Header: one row on the panel color.
2. Usage cards: one row of [cards](#usage-cards).
3. Tables: the screen's tables.
4. Drawer: a [preview](#drawer) of the selected row.
5. Footer: one row of key hints.

Both screens keep the palette and chrome the [bridge look](agy-screen.md#look)
describes: the dark background, header and footer on the panel color, rounded
borders, and teal titles, keys, and focused panels.

Neither screen has tabs. `u`, its footer hint, or a click on the body of a plan
card opens the usage details, and `Esc` returns to the dashboard. The usage
details are the monitor's [Usage view](monitor.md#usage) and the bridge's
[Antigravity plan pane](live-usage.md#antigravity-plan); this layout changes
neither their content, account actions, message line, nor their focus and
selection rules. `Esc` returns only when nothing on top takes it first: a held
text selection, help, setup, an overlay, a confirmation, name entry, or a
prompt, each as its own design defines. While the details are open the header
shows `Usage` after the screen's name, as text, not a click target.

The usage details and the bridge's task details take every row between the
header and the footer, so the cards, tables, and drawer are hidden while either
is open.

## Usage cards

A card is a rounded panel in the band. Plan cards come first, one per plan the
screen shows. The screen's other card, Connections on the monitor and Bridge on
the bridge, comes last.

- Width: the other card takes 34 cells. The plan cards share the rest equally,
  each at least 40 cells. Plan cards that do not fit are left out from the end,
  and the bottom border of the last plan card shown says `+N more`.
- Height: the band is as tall as the screen's tallest card: 6 rows with borders
  on the monitor and 4 on the bridge. A card with fewer lines leaves the rest
  empty.
- Title: the card's name, cut with `…` to leave room for a plan card's
  [refresh button](#refresh-button) at its end.
- Body of a plan card: one line per limit window, in the order the screen names,
  then the screen's own lines. Text that does not fit a line is cut with `…`.

A window line reads `<label> <bar> <percent> <marks>  reset <time>`:

- The label is `5h` for a five hour window, `week` for a seven day window, and
  the screen's label otherwise, padded to 5 cells.
- The bar is a [pace bar](#pace-tick-and-marks) of 16 cells. Below 50% used it
  is purple on the Claude card and teal on the Codex and Antigravity cards, the
  colors their panes already use; it is yellow from 50% and red from 80%.
- The percent follows the `%` display the
  [profile table](monitor-accounts.md#profile-table) defines, with the decimals
  each screen already shows, and carries the word `left` in percent left.
- The [marks](#pace-tick-and-marks) follow the percent.
- The time is the time left until the reset in its short form, such as `<1m`,
  `1h54m`, or `3d4h`, `passed` once the reset has passed, and `-` when the
  window has no reset.

When a window line does not fit, the bar shrinks to 8 cells, then the word
`reset` goes, then the bar goes. The label, the percent, and the marks always
show.

A plan card shows numbers only for a value its screen may show as fresh, as
[live usage](live-usage.md#what-the-view-shows) defines, or for the reported
limits a screen shows instead. Otherwise its first window line holds the value's
state in place of the windows, and its other window lines stay empty:
`not checked` before the first result, `refreshing`, `stale <age>` in yellow,
`unknown · <reason>`, `no limits reported`, or `Unknown` on a screen that cannot
ask for the value, each dim unless named otherwise. The screen's own lines show
in every state.

## Refresh button

A plan card that its screen can refresh ends its title with `[↻ <age>]`: the age
of the card's value in the short form of a reset time, `[↻ …]` while a refresh
of its source runs, and `[↻]` while it has no value. The age is yellow while the
value is stale.

- An unmoved left release on the button, under the
  [armed press](tui-selection.md#armed-presses) rule, refreshes the card's
  source under the 30 second floor and every other rule of
  [when it runs](live-usage.md#when-it-runs). `r` on a dashboard refreshes the
  sources of every plan card on the screen.
- The refresh buttons and the [filter chips](#filter-chips) are the only click
  targets on a panel border. Every other border cell is inert, apart from the
  drag-resize borders each screen already has.
- A card that its screen cannot refresh has no button. Where the button would
  be, it shows the age of a value it has as dim text, such as `4m ago`, or
  `stale 17m` in yellow while that value is stale.
- A left click on the body of a plan card opens the usage details. The body is
  selectable text, so the click completes on a release without movement and a
  drag selects text, as the
  [gesture contract](tui-selection.md#gesture-and-click) defines. The body of
  the other card is selectable text with no click action.

## Pace tick and marks

A usage bar shows how much of its window has passed, on the cards and in the
usage details: the Claude profile table, the ChatGPT accounts table or pane, and
the Antigravity plan pane. A window has a pace when its length is known and its
reset time is after now.

- `used` is the percent used as the line shows it, with the screen's rounding,
  and `left = 100 − used`. The fill, the tick, and `▲` all come from this one
  value.
- The passed share is `p = (now − (reset − length)) / length`, clamped to 0..1.
  Usage is past the pace when `used > 100 × p`.
- With percent used the bar shows `v = used / 100` and the tick stands for
  `q = p`. With percent left it shows `v = left / 100` and the tick stands for
  `q = 1 − p`.
- A bar of `W` cells, `W` at least 6, with a pace gains one tick cell, `┃` in
  white, after `k = min(floor(q × W), W − 1)` bar cells and before the other
  `W − k`. A bar narrower than 6 cells, such as a compact line's, has no tick:
  one cell cannot show the pace without hiding the fill.
- The fill starts at `f = round(v × W)` cells, halves rounding up. With percent
  used, the fill rises to at least `k + 1` when usage is past the pace and falls
  to at most `k` otherwise. With percent left, it falls to at most `k` when
  usage is past the pace and rises to at least `k + 1` otherwise. The first
  `min(f, k)` cells before the tick are filled, and when `f > k` the first
  `f − k` cells after it.

So with percent used the fill passes the tick exactly when usage is past the
pace, and with percent left exactly when it is not, at any width. Rounding moves
the fill by at most one cell and never across the tick. Without a tick the fill
is `round(v × W)`.

Marks follow the percent, each after a space:

- `!` when the percent used is 80 or more, in either display.
- `▲` on a seven day window with a pace when usage is past the pace, in either
  display.

`!` takes the bar's color and `▲` is yellow. Each is a glyph, so no state
depends on color alone. A window without a pace has no `▲`. A bar too narrow for
a tick, and a line without a bar, still show both marks, because they come from
the values, not the bar.

In the usage details nothing else changes. The profile table's window columns
reserve the tick cell and the cells of both marks on every row, so their width
does not move as values change. The header chips and the account switcher keep
plain bars, without a tick or marks.

## Filter chips

A table title can carry filter chips after its name: the chip in force in
brackets, such as `[All]`, and the others plain. A chip that counts rows shows
its count when it is not zero, such as `Errors 3`. Each screen has one table
with chips, so the chips need no focus.

- `f` on the dashboard, or its footer hint, moves to the next chip and wraps
  from the last to `All`. A left click on a chip chooses it. The footer shows
  the `f` hint whenever the table is visible.
- A chip acts on an unmoved left release on the cell its press started on, under
  the [armed press](tui-selection.md#armed-presses) rule. A drag that starts on
  a chip does nothing: it selects no text and resizes nothing.
- A change of chip keeps the selected row when the row is still shown; otherwise
  the selection moves to the first row and the table scrolls to the top. It
  clears a text selection, as every
  [filter action](tui-selection.md#selection-lifetime) does. Row hit targets
  come from the filtered rows the last frame drew.
- Chips never share a row with a drag-resize border. The monitor's Recent
  requests title is the row just below the Active requests resize border: a
  press on that border row always resizes and never reaches a chip, a press on a
  chip never starts a resize, and the pointer shape over a chip stays `default`.
- When the chips do not fit the title, chips other than the one in force are
  left out from the end. The chip in force always shows, and `f` still moves
  through every chip.

## Drawer

The drawer previews a selected table row, as each screen defines, and sits above
the footer.

- `l` toggles it on the dashboard, and the footer shows the `l` hint.
- It follows the selection as rows change. While a text selection in it is
  active or held, it stops updating, as
  [selection lifetime](tui-selection.md#selection-lifetime) defines.
- Its text is selectable, and it is never a click target: a click on it does
  nothing.
- Each screen sets its content and size: the monitor's
  [detail drawer](monitor.md#drawer) and the bridge's
  [live drawer](agy-screen.md#dashboard).

## Collapse

The full band needs 120 columns and 36 rows. Below either, on both screens, the
cards become one line of text, and the monitor hides its drawer. 120 columns is
also the monitor's expanded table width, so its cards and tables narrow at the
same width. These two numbers live here only.

The line holds, in order:

- For each plan card, its name cut to 18 cells and each window as a short label
  and its percent with its marks, such as `Claude 5h 42% wk 61% ▲`, or
  `wk 39% left ▲` in percent left. The short labels are `5h` and `wk`, and the
  screen's label otherwise. A plan card without numbers shows its state instead,
  such as `Codex refreshing`.
- The short form of the other card, which each screen defines.
- At the right end, a slot 18 cells wide, the width of `SELECTING · frozen`. It
  is never selectable text. It holds the refresh button when the screen can
  refresh a plan card, the frozen selection mark while a text selection in the
  line is active or held, and nothing otherwise. The button refreshes the
  sources of every plan card, shows the age of the oldest plan value, and shows
  `[↻ …]` while any refresh runs.

Segments are separated by `│`. When the line does not fit, segments are left out
from the end, the other card's first, and `+N more` counts the plan cards left
out. The slot always keeps its cells, so the mark never covers selectable text.
A left click on a plan segment opens the usage details, completing on a release
without movement. The rest of the line is selectable text with no action, and
the button follows the [refresh button](#refresh-button) rules.

The screens keep their own tiers. The monitor draws the one-line band at every
width below 120 columns, and its band gives way when an open full detail needs
the rows, as [Overview](monitor.md#overview) defines. The bridge shows its full
dashboard with the one-line band between 100 by 30 and 120 by 36, collapses
below 100 by 30 as [small terminals](agy-screen.md#small-terminals) defines, and
below 60 by 16 shows only the terminal size, with no band. The bridge's live
drawer keeps its own size rule.

## Mouse and safety

Every target here also follows its screen's mouse rules
([monitor](monitor.md#mouse), [bridge](agy-screen.md#mouse)).

- Hit targets come from the last drawn frame. Each holds what that frame drew
  there: the source for a refresh button, the card for a card body, the table
  and chip for a chip. A click acts only when the terminal size still equals the
  frame's and the same target is still there, so it never acts on a target that
  moved or changed. Refresh buttons and chips act on release, as an
  [armed press](tui-selection.md#armed-presses).
- On the monitor, cards, buttons, chips, and hints ignore clicks while help,
  setup, shutdown, a confirmation, the profile switcher, or name entry is open.
- On the bridge, no card, button, chip, or footer target acts while a permission
  request is pending, or while a permission dialog, a prompt, or help is open or
  pending.
- Pointer motion alone never acts. A refresh, a chip change, or opening the
  details never approves, rejects, cancels, or stops anything.
- On the monitor in Ghostty, Kitty, and foot, the pointer shows `ns-resize`
  while it is over the bottom border of Active requests or dragging it, through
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

## Tests

Use each screen's existing test backend with fake snapshots and a fake clock.
Keep one test per rule.

- Pace bar: for `W` of 6, 8, and 16 and both displays, a percent used just
  under, at, and just over `100 × p` fills past the tick exactly as the rule
  says: with percent used only when usage is past the pace, with percent left
  only when it is not. `p = 0` with percent left keeps `k` at `W − 1`. `▲` shows
  exactly when usage is past the pace. A 5-cell bar has no tick and keeps `▲`
  and `!`.
- An armed press on a button or chip acts on an unmoved release on its cell, and
  never after movement, a key, focus loss, a resize, or a layer change.
- Collapse at 119 by 36 and 120 by 35 on both screens, and the bridge between
  100 by 30 and 120 by 36 with its live drawer.
- A press on the Active requests border resizes; a press on a chip followed by
  movement does nothing; a chip change keeps a row that is still shown.
- A button, card, or chip click is ignored under each blocking layer and after a
  resize.
