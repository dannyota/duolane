# Monitor account switcher

The switcher that `n` opens in the in-process monitor, and the header chips.
[Quick switch](#quick-switch) owns them for Claude profiles alone, and
[Switcher](#switcher) what changes with the
[ChatGPT views](monitor-codex-accounts.md#scope) on.
[Monitor Codex accounts](monitor-codex-accounts.md) owns the tables, the
actions, and [key precedence](monitor-codex-accounts.md#keys-and-precedence).

## Quick switch

The in-process monitor shows the saved Claude profile in a chip in the header of
both views, and `n` or a click on the chip opens a profile switcher over the
open view. Like `Enter` in the table, the switcher only saves a selection for
the next launch; it never starts a launch or changes a running session.

- The chip follows the title, and `Usage` while Usage is open: `●`, `Claude`,
  the saved profile, and its fuller fresh window as a label, a bar of 6 cells,
  and the percent in the chosen [display](monitor-accounts.md#profile-table);
  with no fresh window it shows the dot and the name only. The dot is red when
  the profile is limited, yellow when it is near its limit, and teal otherwise.
  The chip is hidden in the attached and demo monitors and when
  `CLAUDE_CONFIG_DIR` overrides the selection; the server information on the
  right gives way to it.
- Opening the switcher reloads the profiles and the saved selection from disk,
  so it never lists what another terminal already changed.
- The switcher lists every profile on one row each under the headers `PROFILE`,
  `ACCOUNT`, `5H`, and `WEEK`, which follow the table's header rule for the
  chosen [display](monitor-accounts.md#profile-table): `✓` for the saved profile
  or `★` for the suggested one, the name, the account in dim text, and the two
  windows as bars with percents. The saved name is teal and bold, a limited one
  red, and one near its limit yellow; colour never stands alone, because the
  windows and marks carry the same meaning. A row shows the same usage labels as
  the profile table: `not checked`, `stale`, `unknown`, and `-`, and
  `no limits reported` in place of both windows. Signed-out profiles follow
  under a `Signed out` heading and show `not signed in`; a profile whose login
  expired keeps its account and stays in the main list with the table's
  `expired` label.
- When the switcher is narrow, the account column drops. The mark, the name, and
  both windows always show. A usage label wider than the two windows, such as
  `unknown · access disabled`, widens their slot only into room left after the
  account column, and is cut with `…` otherwise, so a long label never drops the
  account column. When the rows do not fit, they scroll to keep the focused row
  in view. A terminal narrower than the footer or the single-profile notice with
  its border, or too short for the border, the header, one row, and the footer,
  closes the switcher, so every footer button and both windows are always whole.
- The focus starts on the suggested profile, or on the next
  [target](#targets-and-suggestion) after the saved one in table order. Arrows,
  `j`, and `k` move through the rows; `n` moves to the next target.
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
  [as drawn](#switcher), and a selector failure shows the fixed refusal text of
  the table's `Enter`.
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
  and `A` open Usage and start [sign in](monitor-accounts.md#account-actions)
  for the focused profile or [add](monitor-accounts.md#account-actions); `M`
  opens Usage.
- With one profile, the switcher says so and offers only `A` and `Esc`, in the
  footer and as keys, instead of a list.
- The switcher does not open in the attached and demo monitors, during an
  account command's run or confirmation, or when `CLAUDE_CONFIG_DIR` overrides
  the selection. `n` on the ordinary profile confirmation closes it and opens
  the switcher; on `Switch session` it changes the target as
  [session switching](monitor-accounts.md#switch-a-session-in-place) defines. In
  Usage, `n` under that override shows the override text, keeps an unsaved `%`
  notice, and cancels an open confirmation. In other blocked states `n` does
  nothing. While help or setup is open over the switcher, keys and clicks go to
  them and not to the switcher.
- A result from the switcher stays on the Usage message line until Usage is next
  shown, also when it was saved from Overview.

## Switcher

`n` opens one switcher with a section per provider:

```text
╭ Switch account ───────────────────────────────────────────────╮
│   NAME     ACCOUNT           5H           WEEK                │
│ Claude: next duolane claude you start                         │
│ ✓ default  dev@example.com   ███░░░  58%  ██░░░░  33%         │
│ ★ work     ops@example.com   █░░░░░  12%  ██░░░░  25%         │
│ ChatGPT: next request, open sessions too                      │
│   default  dev@example.com   ███░░░  42%  ████░░  61%         │
│ ★ backup   lab@example.com   ░░░░░░   8%  █░░░░░  12%         │
│   team     dev@team.example  signed in (idle)                 │
│ ✓ work     ops@example.com   █████░  91%  ███░░░  55%         │
├───────────────────────────────────────────────────────────────┤
│ Enter use  Tab provider  L sign in  A add  M manage  Esc close│
╰───────────────────────────────────────────────────────────────╯
```

- Both sections share the columns, and the account column drops for both. A row
  without fresh numbers shows its `STATUS` or label for both windows.
  `not signed in` ChatGPT accounts come last in their section.
- Section lines scroll with the rows, and the focused section's line stays on
  top once it would scroll away. A line too wide ends with `…`.
- Section lines say what a choice changes: the next `duolane claude` you start
  (open sessions and plain `claude` ignore it), and the next request that goes
  to ChatGPT, from open sessions too (running requests keep their account,
  `api-key` ones use none).
- The suggested [target](#targets-and-suggestion) comes first, else the next one
  after the login in use. A section without a target opens on its selected row.
  Arrows and clicks reach every row.
- In Usage, `n` opens the section of the focused table. On Overview the section
  with the worse chip dot opens, red before yellow before the rest, also without
  a target. Equal dots open the section that has a target, then Claude. A
  section under an override is never chosen.
- In Usage, `n` on a table whose provider is under an override opens nothing;
  that table's line shows the override.
- A chip opens its section, as does `n` on `Use this ChatGPT account?` for
  ChatGPT. A section that takes no focus gives way to the other.
- `Enter` or a row click uses the account without a confirmation, as it signs
  nothing out and deletes nothing. On the selected row, when it can be used, it
  closes the switcher, writes nothing, and says `<name> is already selected`.
- What `Enter`, `L`, and a click check is the row as drawn: its binding
  (ChatGPT) or [identity](claude-accounts.md#profile-identity) (Claude), and the
  saved selection. A missing row gives `<name> no longer exists`, a changed one
  `<name> changed; check it and try again`. A Claude identity that is unknown
  when drawn is saved by name, as the table's `Enter` does.
- The once per second roster read updates names, override, identities, and the
  saved selection together, and closes the switcher on such a change before the
  next draw.
- ChatGPT rows take the checks of [use](monitor-codex-accounts.md#use) and the
  [refusals](monitor-codex-accounts.md#refusals). A Claude profile that is
  `not signed in` is refused with `<name> is not signed in; press l on it`.
- A refusal in Usage moves the focus to the refused row. On Overview it ends in
  `press n, move to it, press L` instead of `press l on it`, and a rejected
  login reads `ChatGPT rejected <name>; press n, move to it, press L`.
- The provider's table line shows the result. The
  [Overview footer](#quick-switch) shows it too.
- Keys act as soon as the switcher opens, without the quiet period of a
  [confirmation](monitor-accounts.md#account-actions), so `n` then `Enter` typed
  quickly works. A marked paste presses nothing. No stream of keys closes it, so
  a held arrow keeps moving, as nothing here is destructive.
- `L` and `M` open Usage focused on the switcher's row, `A` on the table of the
  focused section. `L` on a Claude row whose details were not read opens Usage
  on that row with the text of
  [account actions](monitor-accounts.md#account-actions),
  `Checking account details; wait a moment and retry`. `l` opens the
  confirmation once the check ends.
- Under an override of one provider its section holds only
  `! unset CLAUDE_CONFIG_DIR for new launches` or
  `! unset <variable> and restart duolane serve`, and takes no focus. Under
  both, the switcher does not open, and the footer and `?` do not name `n`. With
  a ChatGPT section there is no single-profile notice.
- As the terminal narrows, names are cut, and the switcher footer drops
  `M manage` below 65 columns, `A add` below 55, and `L sign in` below 48. Two
  sections close below 40 columns. `Enter use` and `Esc close` stay, and dropped
  keys still work.

## Targets and suggestion

One rule serves the Claude table, the ChatGPT table, the switcher, the
[session switch](monitor-accounts.md#switch-a-session-in-place), and the
[quota hook](claude-accounts.md#quota-hook). The login in use is the saved or
selected one, and for the session switch and the hook the profile of the launch.

- A **target** is a login that `n` and the opening focus may land on, for either
  provider and also without the ChatGPT views. It is not the one in use or its
  same account, it can sign in (Claude: not signed out or expired; ChatGPT:
  `signed in` or `signed in (idle)` and not rejected), it is not `limited`, and,
  with 80% or more of its fuller window used, it has more room than the one in
  use, unless that one has a red `STATUS` or no fresh usage. Every window a
  provider reports counts, also one without a column.
- `★` marks one login among the targets and the login in use, so it never marks
  another name of the account in use. An unusable login does not hide the mark
  from a usable one of the same account. The mark comes from the first group
  that has one, an earlier row winning a tie within a group:
  1. An `available` login, lowest fuller window first.
  2. A Claude profile with a fresh `no limits reported` result.
  3. A `near limit` login, lowest fuller window first.
- Any other status, such as `limited`, `signed in (idle)`, or `unknown`, which
  covers stale values, gets no mark, nor does the only login of a provider.
- The mark is advice only. It never changes the selection and never starts a
  launch.

## Header chips

- With these views on, the header has a Claude chip and then a ChatGPT chip, and
  each names its provider: `● Claude work  5h ███░░░  58%` and
  `● ChatGPT work  5h █████░  91%`. The window, bar, percent, and dot colors
  follow the [Claude chip](#quick-switch), and the ChatGPT dot is red whenever
  the row's `STATUS` is red.
- The Claude dot is also red when the saved profile is signed out or expired.
- A selection failure shows a red dot and `ChatGPT not usable`. An override
  hides the chip of its own provider only.
- When the header is too narrow, parts give way in this order: the server
  information, both bars, the ChatGPT window and percent, the ChatGPT chip, and
  the Claude chip, so none is clipped. Names cut at 16 cells.
- `?` says `switch Claude or ChatGPT account` for `n`, or names the one provider
  whose section takes the focus, lists `n` again and `m` inside the switcher,
  and lists `Tab` when both sections take the focus. A line too long ends with
  `…`.
