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
│ ChatGPT: open sessions, next request                          │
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
  (open sessions and plain `claude` ignore it), and for open sessions the next
  request that goes to ChatGPT (running requests keep their account, `api-key`
  ones use none).
- A ChatGPT **target** is not the selected account or the same account, and is
  `signed in` or `signed in (idle)`; the suggested one is first, else the next
  after the selected one. A section opens on its first target, else its selected
  row.
- In Usage, `n` opens the section of the focused table. On Overview it opens the
  ChatGPT section when its chip dot is worse than Claude's, red before yellow
  before the rest, and it has a target, else the Claude section, and the other
  one when only that has a target.
- A chip opens its section, as does `n` on `Use this ChatGPT account?` for
  ChatGPT. A section that takes no focus gives way to the other.
- `Enter` or a row click uses the account without a confirmation, as it signs
  nothing out and deletes nothing, with the checks of
  [use](monitor-codex-accounts.md#use), the
  [account check](monitor-codex-accounts.md#account-check) against the row and
  `.selected` as last drawn, and the
  [refusals](monitor-codex-accounts.md#refusals). A Claude profile that is
  `not signed in` is refused with `<name> is not signed in; press l on it`.
- A refusal in Usage moves the focus to the refused row. On Overview it ends in
  `press n, select it, press L` instead of `press l on it`.
- The ChatGPT line shows a ChatGPT result. The Overview footer shows a refusal
  until the switcher opens again or the view changes, and a ChatGPT success
  until the next key.
- Keys act as soon as the switcher opens, without the quiet period of a
  [confirmation](monitor-accounts.md#account-actions), so `n` then `Enter` typed
  quickly works. A marked paste presses nothing. Keys that arrive for 1 second
  without a 150 ms gap close it with
  `Switcher closed: keys kept arriving; nothing ran`, and no key acts until the
  input was quiet once.
- When the focused row's binding (Claude: identity) changes, the switcher closes
  with `<name> changed; check it and try again`; a row that is gone, also for
  `L`, gives `<name> no longer exists`. A switcher that closes by itself shows
  why on the table's message line and in the Overview footer.
- `L` and `M` open Usage focused on the switcher's row, `A` on the table of the
  focused section.
- Under an override of one provider its section holds only
  `! CLAUDE_CONFIG_DIR overrides selection` or
  `! unset <variable> and restart duolane serve`, and takes no focus. Under
  both, the switcher does not open. With a ChatGPT section there is no
  single-profile notice.
- As the terminal narrows, the switcher footer drops `M manage` below 65
  columns, `A add` below 55, `L sign in` below 48, and `Tab provider` below 37,
  which two sections never reach: the switcher closes below 40. `Enter use` and
  `Esc close` stay, and dropped keys still work.

## Header chips

- With these views on, the header has a Claude chip and then a ChatGPT chip, and
  each names its provider: `● Claude work  5h ███░░░  58%` and
  `● ChatGPT work  5h █████░  91%`. The window, bar, percent, and dot colors
  follow the [Claude chip](monitor-accounts.md#quick-switch), and the ChatGPT
  dot is red whenever the row's `STATUS` is red.
- A selection failure shows a red dot and `ChatGPT not usable`. An override
  hides the chip of its own provider only.
- When the header is too narrow, parts give way in this order: the server
  information, both bars, the ChatGPT window and percent, and the ChatGPT chip.
  Names cut at 16 cells.
- `?` says `switch Claude or ChatGPT account` for `n`, or names the one provider
  whose section takes the focus, and lists `Tab` when both do.
