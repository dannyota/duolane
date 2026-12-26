# Monitor accounts

The Claude profiles in the [Usage view](monitor.md#usage) of the in-process
monitor: their table, state, account details, and actions.
[Monitor notices](monitor-notices.md) owns the limit notice and the
previous-profile session reminder. Slice 6d adds the ChatGPT accounts:
[Monitor Codex accounts](monitor-codex-accounts.md) owns their table, their
actions, and the change to this table's button and message lines while it has no
focus, and [Monitor account switcher](monitor-switcher.md) the changes to the
switcher and the header chip described here.

## Profile table

The in-process monitor lists the Claude profiles in a table with a header, so
every value has a labeled column and nothing needs a key to appear.

The profile rows and message line support
[text selection](tui-selection.md#selectable-panes), including account emails.
Buttons remain separate controls. On overlapping text, the
[gesture contract](tui-selection.md#gesture-and-click) preserves row clicks and
revalidates their profile identity on release.

- The columns are the saved and suggested marks, `PROFILE`, `ACCOUNT`, `PLAN`,
  `5H`, `WEEK`, `LOGIN`, `STATUS`, `SEEN`, and a note for a shared account. A
  window is a bar of 6 cells, the percent used, and the time until its reset,
  with the [pace tick and marks](tui-layout.md#pace-tick-and-marks).
- `%` switches every plan usage number in the monitor between percent used and
  percent left: the profile table, whose window headers then read `5H LEFT` and
  `WEEK LEFT`, the total on the pane's bottom border, the profile confirmation,
  the header chip, the switcher, the ChatGPT pane, and the
  [usage cards](tui-layout.md#usage-cards). The total and the confirmation name
  the word `used` or `left`. With percent left, every percent outside a column
  headed `LEFT` carries the word `left`, with or without a bar, including the
  cards, the one-line band, the chip, and the ChatGPT pane; with percent used
  every percent stays bare. Bars fill with the shown value, and their colour
  still follows the percent used. With percent used the table headers stay `5H`
  and `WEEK`. A card line too narrow for its text gives way as
  [usage cards](tui-layout.md#usage-cards) defines.
- The choice is saved as `used` or `left` in the owner-only file
  `monitor-usage-display` in the state directory. Each monitor run reads it when
  it starts and holds its own choice until it stops. When the choice cannot be
  saved, the Usage message line says so in every monitor, in place of an earlier
  result, until an account action or a selection, from the table or the
  switcher, produces a new result or `%` is pressed again, and the choice lasts
  until the monitor stops. A key that does nothing, a confirmation that is
  cancelled, and a switcher that is closed without saving leave the notice in
  place. Percent used is the default, and a file that cannot be read safely or
  holds anything else counts as the default.
- `%` does nothing while help, setup, the switcher, a confirmation, or a prompt
  is open, or while a name is typed.
- A profile the monitor has never read shows a dim `not checked` in its `5H`
  cell, which is distinct from `stale`, from `unknown` after a failed refresh,
  and from `-` for a window the provider did not report.
- `●` marks the profile saved for the next launch and `★` the suggested one. The
  top border names the saved profile, and `★ Suggested` only when a row has the
  mark.
- When the pane is too narrow, columns give way in this order: the note, the
  account beyond 16 cells, `LOGIN`, the bars, `PLAN`, `ACCOUNT`, `SEEN`, and the
  profile name beyond 8 cells, so a column never leaves as the pane widens. When
  a row reads `unknown · <reason>`, `SEEN` gives way first. The name, both
  windows, and the status always show.
- Below the rows, a button line shows every action for the focused profile:
  `[Enter Use]`, `[L Sign in]`, `[D Remove]`, `[S Switch]`, `[A Add]`, and
  `[R Refresh]`. A button that does not apply to the focused profile is dim. A
  left click on a button acts as its key, and the keys work in either case.
- `Enter` on another profile asks `Select profile?`. Confirming saves it only
  while the profile keeps the [identity](claude-accounts.md#profile-identity)
  the question was asked for, and otherwise says
  `<name> changed; check it and try again`, or `<name> no longer exists`.
- The last line is the message line. It shows, first of those that apply: the
  running action, the notice that the `%` choice was not saved, the result of
  the last action in green or red, the result of a selection, any active
  [limit notice](monitor-notices.md#limit-notice) or
  [previous-profile session reminder](monitor-notices.md#sessions-on-the-previous-profile)
  under their
  [priority and clearing rules](monitor-notices.md#placement-and-priority), the
  `CLAUDE_CONFIG_DIR` override, and otherwise the focused profile in full with
  its account, login time, and the age of the details.
- When the pane is too short, the header goes first, then the message line. The
  rows scroll to keep the focused profile in view above the buttons.

## Quick switch

The in-process monitor shows the saved Claude profile in a chip in the header of
both views, and `n` or a click on the chip opens a profile switcher over the
open view. Like `Enter` in the table, the switcher only saves a selection for
the next launch; it never starts a launch or changes a running session.

- The chip follows the title, and `Usage` while Usage is open: `●`, `Claude`,
  the saved profile, and its fuller fresh window as a label, a bar of 6 cells,
  and the percent in the chosen [display](#profile-table); with no fresh window
  it shows the dot and the name only. The dot is red when the profile is
  limited, yellow when it is near its limit, and teal otherwise. The chip is
  hidden in the attached and demo monitors and when `CLAUDE_CONFIG_DIR`
  overrides the selection; the server information on the right gives way to it.
- Opening the switcher reloads the profiles and the saved selection from disk,
  so it never lists what another terminal already changed.
- The switcher lists every profile on one row each under the headers `PROFILE`,
  `ACCOUNT`, `5H`, and `WEEK`, which follow the table's header rule for the
  chosen [display](#profile-table): `✓` for the saved profile or `★` for the
  suggested one, the name, the account in dim text, and the two windows as bars
  with percents. The saved name is teal and bold, a limited one red, and one
  near its limit yellow; colour never stands alone, because the windows and
  marks carry the same meaning. A row shows the same usage labels as the profile
  table: `not checked`, `stale`, `unknown`, and `-`, and `no limits reported` in
  place of both windows. Signed-out profiles follow under a `Signed out` heading
  and show `not signed in`; a profile whose login expired keeps its account and
  stays in the main list with the table's `expired` label.
- When the switcher is narrow, the account column drops. The mark, the name, and
  both windows always show. A usage label wider than the two windows, such as
  `unknown · access disabled`, widens their slot only into room left after the
  account column, and is cut with `…` otherwise, so a long label never drops the
  account column. When the rows do not fit, they scroll to keep the focused row
  in view. A terminal narrower than the footer or the single-profile notice with
  its border, or too short for the border, the header, one row, and the footer,
  closes the switcher, so every footer button and both windows are always whole.
- The focus starts on the suggested profile, or on the next
  [target](monitor-switcher.md#switcher) after the saved one in table order.
  Arrows, `j`, and `k` move through the rows; `n` moves to the next target.
- The focus is a profile name, never a row number. When no target exists and the
  saved profile is not listed, the focus starts on the first row. An action
  result that arrives while the switcher closes is still reported. When the
  profiles are reloaded while the switcher is open and the focused profile is
  gone, the switcher closes and the message line says that profile no longer
  exists. `Enter`, `L`, and a click act on the named profile or not at all.
- `Enter` or a click on a row saves that profile through the checked selector,
  closes the switcher, and reports the result on the Usage message line. On the
  saved profile it writes nothing and says `<name> is already selected`. A
  `not signed in` profile is refused with
  `<name> is not signed in; press l on it`. The row is checked
  [as drawn](monitor-switcher.md#switcher), and a selector failure shows the
  fixed refusal text of the table's `Enter`.
- On Overview the footer shows the result too, also for a switcher that closes
  by itself, on every platform and mode that opens it: a refusal until the
  switcher opens again or the view changes, a success until the next key. A
  refusal there ends in `press n, move to it, press L`, and a text too wide ends
  with `…`.
- Saving a different profile dismisses active
  [limit notices](monitor-notices.md#limit-notice) for other accounts and
  triggers the
  [previous-profile session reminder](monitor-notices.md#sessions-on-the-previous-profile);
  choosing the saved profile again dismisses its own limit notice. `Esc` or `q`
  closes without saving and never asks to stop the monitor. A click outside the
  switcher does nothing.
- The footer buttons `Enter`, `L`, `A`, `M`, and `Esc` act as their keys. `L`
  and `A` open Usage and start [sign in](#account-actions) for the focused
  profile or [add](#account-actions); `M` opens Usage.
- With one profile, the switcher says so and offers only `A` and `Esc`, in the
  footer and as keys, instead of a list.
- The switcher does not open in the attached and demo monitors, during an
  account command's run or confirmation, or when `CLAUDE_CONFIG_DIR` overrides
  the selection. `n` on the ordinary profile confirmation closes it and opens
  the switcher; on `Switch session` it changes the target as
  [session switching](#switch-a-session-in-place) defines. In Usage, `n` under
  that override shows the override text, keeps an unsaved `%` notice, and
  cancels an open confirmation. In other blocked states `n` does nothing. While
  help or setup is open over the switcher, keys and clicks go to them and not to
  the switcher.
- A result from the switcher stays on the Usage message line until Usage is next
  shown, also when it was saved from Overview.

## Switch a session in place

The [Overview shortcut](monitor.md#views) asks the selected session's launch to
[switch in place](switch-in-place.md). This is separate from the Usage table's
[switch and resume action](#account-actions).

- Parse the selected row's session UUID and canonicalize it to the form in
  [session recording](switch-in-place.md#launch-identity-and-session) before
  matching the `session` file. Refuse an invalid UUID or zero or multiple live
  launch matches. Read the launch's `profile` and reload the local roster. Apply
  the [control channel](switch-in-place.md#control-channel) checks to every
  file.
- Candidates are the [targets](monitor-switcher.md#switcher) with the launch's
  profile as the one in use: the suggested one if it is one, otherwise the next
  after the launch's profile in table order. `s` has no list to pick from, so
  without a target the candidates are the other signed-in profiles of another
  account that are not `limited`, the one with the most room first. From the
  [previous-profile session reminder](monitor-notices.md#reminder-lifecycle-overlay-and-keys),
  verify the launch still uses that previous profile (refusing and re-probing if
  it moved), and prefer the newly saved selection, which the user chose by hand,
  even at its limit.
- `n` advances through the candidates, updating the shown target and its
  recorded name and identity for the Enter check, which accepts any registered,
  signed-in profile of another account. The saved next-launch selection never
  determines which profile is skipped.
- With no candidate, refuse before opening a confirmation, or close it, with the
  first that applies, from Overview and from Usage:
  - `Other profiles are at their limit; press u for Usage`, or
    `press r to refresh`;
  - `Other profiles need sign-in; press u, then l`, or `press l on one`;
  - `No other account configured; press u, then a to add one`, or
    `press a to add one`.
- During lookup, or on a refusal before confirmation, use a one-line banner at
  the bottom of Overview in place of the footer. A refusal opens no view or
  overlay. It stays until another session action or view change; a connection
  error takes priority. Terminal-safe text and the monitor field limit apply.
- With a target, open Usage and a confirmation titled `Switch session`, naming
  the project folder, session UUID, and target profile. Record the launch id,
  UUID, and target [profile identity](claude-accounts.md#profile-identity).
  `Esc` cancels. `Enter` requires the confirmation's terminal size to still
  match, then rechecks that the launch is live, still records that UUID, and is
  its unique live launch. Reload the roster, require the target to remain
  registered or `default`, eligible, and unchanged in identity. A failed recheck
  sends nothing and reports the refusal on the Usage message line.
- Publish a request carrying the confirmed session and identity as correlation
  metadata. The supervisor rechecks both before stopping. The monitor never
  saves the selection; the supervisor owns the
  [switch order](switch-in-place.md#switch-order).
- Lookup, rechecks, publication, and the result wait run on a cancellable worker
  as one active account action. They never block drawing. Other account actions
  report busy until it finishes. On monitor exit, cancel and join the worker;
  cancellation follows the
  [request protocol](switch-in-place.md#one-active-request) and cannot undo a
  switch already acknowledged.
- While waiting, the Usage message line shows
  `Switching <project> to <profile>…`, then a refusal, acceptance, liveness
  failure, or missing answer within 10 seconds. Acceptance means the supervisor
  will stop the child and continue checks in its terminal; it does not claim the
  session resumed. Later failures appear in that terminal with the recovery
  command.

## Profile state

The table shows the state of each Claude profile from its
[live usage](live-usage.md).

- The status follows the `STATUS` rules of
  [plan usage](claude-accounts.md#plan-usage) applied to the fresh live values:
  `available` in green, `limited` in red with the time until the reset when
  known, and `unknown` in dim text.
- An available profile whose fuller fresh window is at 80% or more reads
  `near limit` in yellow instead, so the user can switch before the limit. A
  stale value never reads `near limit`. `accounts list` keeps the plain `STATUS`
  rules.
- A profile whose fresh result is
  [no limits reported](live-usage.md#no-limits-reported) reads
  `no limits reported` in dim text in `STATUS`, and `-` in `5H` and `WEEK`,
  because the provider reported neither window. It is never `limited` or
  `near limit`.
- `SEEN` gives the age of the live value, or `refreshing`. A value older than 15
  minutes or past a reset reads `stale` with its age, in yellow, and the row
  shows no percent or bar, by the
  [live usage](live-usage.md#what-the-view-shows) rules.
- The bottom border of the pane gives the total over the accounts with a fresh
  value that reports a window, each counted once, in the form of the
  `accounts list` total but counting accounts with a fresh live value instead of
  accounts seen by the proxy, and in percent used or left as `%` chose. An
  account whose fresh result reports no limits is left out of both percents and
  of the count with fresh usage, and still counts among all accounts.
- One profile is marked `★` as suggested, taken from the first group that has
  one, an earlier row winning a tie within a group:
  1. An `available` profile that is not `near limit`, lowest fuller window
     first.
  2. A profile with a fresh `no limits reported` result.
  3. A `near limit` profile, lowest fuller window first.

  A profile is skipped when its status is `limited` or `unknown`, which covers
  stale values, or when it is neither the saved one nor a
  [target](monitor-switcher.md#switcher). A roster of one profile has no mark.
  The [switcher](#quick-switch) and the
  [session switch](#switch-a-session-in-place) use this order, the latter over
  its own candidates. The mark is advice only. It never changes the selection
  and never starts a launch.

## Account details

The in-process monitor on Unix shows what `accounts list` shows for each
profile: the account email, the plan, the time left on the stored login, and a
note when a profile holds the same account as an earlier row. Profiles that hold
the same account share the newest plan usage, as in `accounts list`.

- The details come from the
  [account details](claude-accounts.md#account-details) reader, with its limits
  on time, output, and displayed text. Each check runs `claude auth status` once
  per profile, so it runs on a background thread and never blocks drawing.
- A check of every profile starts when Usage opens and the last such check is
  older than 5 minutes, and on `r` in Usage.
- Overview keeps what the [Claude card](monitor.md#usage-cards) needs: `r` on
  Overview and the card's refresh button reload the local roster and saved
  selection and check the card's profile only. So do, at most once every 30
  seconds, a new [use time](claude-accounts.md#plan-usage) for a profile the
  roster does not hold, and a card profile whose details are missing, belong to
  another directory, report it signed out, or report an account other than the
  one its live value was verified for. The monitor also checks the card's
  profile when it starts. A check of one profile updates only that profile's
  details and keeps the others. These reads keep the existing limits on time,
  output, and displayed text.
- Only one check runs at a time. An `r` or a finished action during a check
  starts one more check when it ends. A check of every profile that is asked for
  while a check of one profile runs, as when Usage opens, starts when that check
  ends. The last result stays on screen while a check runs.
- The message line states the age of the details, such as
  `Accounts checked 2m05s ago`, or `Accounts checking`, apart from the
  [live usage](live-usage.md#when-it-runs), which refreshes on its own schedule.
  A profile with no details shows `-`.
- The login time is yellow under 3 days and red when the login expired. A
  signed-out profile shows `not signed in` as its account.
- The check installs no signal handler. Leaving the monitor cancels it, stops
  its status process groups, and waits for the thread.
- The details stay in the memory of the monitor that read them. They are never
  written to a file, the log, or the monitor snapshot. The attached and demo
  monitors never run the check and never show an account email.

## Account actions

The in-process monitor on Unix can run the account commands for the focused
profile. Each action runs the `duolane` program itself as a child process with
fixed arguments, so it keeps the checks, locks, and prompts of the
[command](claude-accounts.md#commands). The monitor builds no shell command. The
only text taken from the keyboard is a new profile name, accepted only when it
passes the profile name rule.

| Key | Action            | Command                        | Mode     |
| --- | ----------------- | ------------------------------ | -------- |
| `a` | Add a profile     | `accounts login <name>`        | handoff  |
| `l` | Sign in again     | `accounts login <name>`        | handoff  |
| `d` | Remove a profile  | `accounts remove <name> --yes` | captured |
| `s` | Switch and resume | `accounts switch <name>`       | handoff  |

- Every action asks for confirmation in an overlay that names the action, the
  profile, and the account last seen for it. `Enter` confirms under the size
  rule of the profile confirmation and `Esc` cancels. `a` first asks for the new
  name and refuses a name that is already registered.
- A key answers only a confirmation that was on screen when it was pressed.
  After the frame that first shows a confirmation, the monitor drops keys and
  pastes until none has come for 150 ms, so a burst in parts cannot confirm.
  `Esc` and `Ctrl-C` act at once. Input that does not stop within 1 second
  closes the confirmation with
  `Confirmation closed: keys kept arriving; nothing ran` on the message line of
  its table, and no key acts until the input was quiet once. This holds for the
  quit prompt and for every profile, account, and session confirmation, also
  when its name changes. Every action that signs out or deletes has one, so keys
  typed ahead can at most open it.
- The monitor turns bracketed paste on while it owns the terminal, and off for
  each handoff and on exit. A marked paste only fills an open name entry, with
  the characters a key could type there, and never submits it.
- On confirmation the monitor reads the roster again. It runs the action only
  when the profile is still registered, or still absent for `a`. The overlay
  records the profile's [identity](claude-accounts.md#profile-identity) when it
  opens and passes it to the command, which refuses under its profile lock if a
  profile of that name was removed and created again meanwhile. Account details
  are cached by name and identity, so a recreated profile never shows the old
  account.
- `d` is refused for `default`, which Claude Code manages. `l` on `default` runs
  `accounts login default` with its recorded identity (`absent` when `~/.claude`
  does not exist yet), signing in to the default login in `~/.claude` without
  creating a profile. `s` is refused for the saved profile and when
  `CLAUDE_CONFIG_DIR` overrides the selection. `s` resumes in the directory
  where `duolane serve` started, and the confirmation names that directory.
- Only one action runs at a time. Another action key during a run reports that
  the monitor is busy.
- A captured action runs on a background thread with standard input closed, in
  its own process group. Its output is kept up to 64 KiB with control characters
  and escape sequences removed. One loop watches the deadline, the exit, and the
  output, so a process that keeps the pipe open cannot delay the result. After
  60 seconds or 64 KiB the monitor [kills](antigravity.md#sessions-and-tasks)
  the process group and reports a failure; success needs exit status 0 within
  both limits. The message line shows the action while it runs, then the result
  with the last line of output.
- When the monitor stops, by a key, a shutdown, or `SIGTERM`, `SIGINT`, or
  `SIGHUP`, it kills a running captured action's process group and waits for it
  before the proxy exits. A signal that arrives during a handoff is handled when
  the handoff returns, because the child owns the terminal until then.
- A handoff action needs the terminal for a browser sign-in or for Claude Code.
  It uses the controlling terminal, `/dev/tty`, and is refused with a message,
  leaving the dashboard as it is, when that terminal cannot be opened. The
  child's input is the monitor's own readable standard input, output, or error
  when that descriptor is the same controlling terminal and is not itself opened
  through `/dev/tty`, and `/dev/tty` only when none is. macOS kqueue rejects a
  descriptor opened through `/dev/tty` with `EINVAL`, and Claude Code, which
  runs on Bun, watches its input with kqueue, so a sign-in given `/dev/tty`
  crashes before it starts. The monitor saves the terminal attributes, leaves
  the alternate screen, turns off raw mode and mouse capture, and runs the child
  in its own process group as the foreground group of the terminal. `Ctrl-C`
  therefore reaches only the child, never the proxy. A child stopped with
  `Ctrl-Z` is continued at once. When the child exits, the monitor takes the
  terminal back, restores the saved attributes, drops input until it was quiet
  for 150 ms, shows the result, waits for a new `Enter`, and redraws. A `Ctrl-C`
  or a shutdown signal there stops the proxy instead. If it cannot take the
  terminal back, it restores the attributes and stops without drawing. The proxy
  serves throughout.
- Before an action takes the profile's lock, the monitor stops its live usage
  attempt on that profile, and during a handoff it pauses live usage, as
  [when it runs](live-usage.md#when-it-runs) defines. The
  [session switch](#switch-a-session-in-place) does the same before it publishes
  its request.
- After an action ends, however it ends, the monitor reloads the roster and the
  plan usage and starts an account details check. A failed action changes no
  monitor state besides the message line.
- A click on a button only opens the confirmation or the name entry, as its key
  does. While the new name is typed, every key goes to the name, so `q` and `r`
  do not act on the monitor, and clicks are ignored.
- The attached and demo monitors show no table, no buttons, and run nothing. On
  `SIGTERM`, `SIGINT`, or `SIGHUP` they restore the terminal and exit 0.
