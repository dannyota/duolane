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
│ Claude: next duolane claude                                   │
│ ✓ default  dev@example.com   ███░░░  58%  ██░░░░  33%         │
│ ★ work     ops@example.com   █░░░░░  12%  ██░░░░  25%         │
│ ChatGPT: next request to ChatGPT                              │
│   default  dev@example.com   ███░░░  42%  ████░░  61%         │
│ ★ backup   lab@example.com   ░░░░░░   8%  █░░░░░  12%         │
│   team     dev@team.example  signed in (idle)                 │
│ ✓ work     ops@example.com   █████░  91%  ███░░░  55%         │
├───────────────────────────────────────────────────────────────┤
│ Enter use  Tab provider  L sign in  A add  M manage  Esc close│
╰───────────────────────────────────────────────────────────────╯
```

- Both sections share the columns, and the account column drops for both.
  Section lines scroll with the rows. A row without fresh numbers shows its
  `STATUS` or label for both windows. `not signed in` ChatGPT accounts come last
  in their section.
- Section lines say what a choice changes: the next `duolane claude` (open
  sessions and plain `claude` ignore it), and the next request that goes to
  ChatGPT (running requests keep their account, `api-key` ones use none).
- A ChatGPT **target** is not the selected account or the same account, and is
  `signed in` or `signed in (idle)`; the suggested one is first, else the next
  after the selected one. A section opens on its first target, else its selected
  row.
- `n` opens the ChatGPT section when its table has the focus in Usage, or when
  the ChatGPT login in use has a red `STATUS`, `limited` included, or the
  selection fails, and the saved Claude profile has no red `STATUS`. Otherwise
  the Claude section opens, so `n` then `Enter` changes the provider in view. A
  chip opens its section, as does `n` on `Use this ChatGPT account?` for
  ChatGPT. A section without focus gives way to the other.
- `Enter` or a row click uses the account without a confirmation, as it signs
  nothing out and deletes nothing, with the checks of
  [use](monitor-codex-accounts.md#use), the
  [account check](monitor-codex-accounts.md#account-check) against the row and
  `.selected` as last drawn, and the
  [refusals](monitor-codex-accounts.md#refusals). The ChatGPT line shows the
  result; a refusal from Overview also shows in its footer.
- Keys after the first draw are dropped as on a
  [confirmation](monitor-accounts.md#account-actions), and a marked paste
  presses nothing. Unending input closes it with
  `Switcher closed: keys kept arriving; nothing ran`.
- When the focused row's binding (Claude: identity) changes, the switcher closes
  and that table shows `<name> changed; check it and try again`, or
  `<name> no longer exists`.
- `L` and `M` from the ChatGPT section open Usage focused on that row, `A` on
  the ChatGPT table.
- Under an override of one provider its section holds only
  `! CLAUDE_CONFIG_DIR overrides selection` or
  `! unset <variable> and restart duolane serve`, and takes no focus. Under
  both, the switcher does not open. With a ChatGPT section there is no
  single-profile notice.
- As the terminal narrows, the footer drops `M manage` below 65 columns, `A add`
  below 55, `L sign in` below 48, and `Tab provider` below 37, which two
  sections never reach: the switcher closes below 39. `Enter use` and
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
