# Monitor account switcher

The switcher that `n` opens in the in-process monitor, and the header chips,
with the [ChatGPT views](monitor-codex-accounts.md#scope) on. Where it states no
difference, the Claude [quick switch](monitor-accounts.md#quick-switch) holds.
[Monitor Codex accounts](monitor-codex-accounts.md) owns the tables, the
actions, and [key precedence](monitor-codex-accounts.md#keys-and-precedence).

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
- A **target** is a login that `n` and the opening focus may land on, for either
  provider and also without the ChatGPT views. It is not the one in use or its
  same account, it can sign in (Claude: not signed out or expired; ChatGPT:
  `signed in` or `signed in (idle)` and not rejected), it is not `limited`, and,
  with 80% or more of its fuller window used, it has more room than the one in
  use, unless that one has a red `STATUS` or no fresh usage. Every window a
  provider reports counts, also one without a column.
- `★` is the emptiest among the targets and the login in use, in the tables too,
  by the [suggestion order](monitor-accounts.md#profile-state). So it never
  marks another name of the account in use.
- The suggested target comes first, else the next one after the login in use. A
  section without a target opens on its selected row. Arrows and clicks reach
  every row.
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
  [Overview footer](monitor-accounts.md#quick-switch) shows it too.
- Keys act as soon as the switcher opens, without the quiet period of a
  [confirmation](monitor-accounts.md#account-actions), so `n` then `Enter` typed
  quickly works. A marked paste presses nothing. No stream of keys closes it, so
  a held arrow keeps moving, as nothing here is destructive.
- `L` and `M` open Usage focused on the switcher's row, `A` on the table of the
  focused section.
- Under an override of one provider its section holds only
  `! unset CLAUDE_CONFIG_DIR for new launches` or
  `! unset <variable> and restart duolane serve`, and takes no focus. Under
  both, the switcher does not open, and the footer and `?` do not name `n`. With
  a ChatGPT section there is no single-profile notice.
- As the terminal narrows, names are cut, and the switcher footer drops
  `M manage` below 65 columns, `A add` below 55, and `L sign in` below 48. Two
  sections close below 40 columns. `Enter use` and `Esc close` stay, and dropped
  keys still work.

## Header chips

- With these views on, the header has a Claude chip and then a ChatGPT chip, and
  each names its provider: `● Claude work  5h ███░░░  58%` and
  `● ChatGPT work  5h █████░  91%`. The window, bar, percent, and dot colors
  follow the [Claude chip](monitor-accounts.md#quick-switch), and the ChatGPT
  dot is red whenever the row's `STATUS` is red.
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
