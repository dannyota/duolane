# Monitor Codex accounts

How the in-process monitor shows the [ChatGPT accounts](codex-accounts.md),
reads their live usage, and selects, signs in to, and removes them.
[ADR 0008](../adr/0008-codex-accounts.md) fixes the contract.

Slice 6d adds everything on this page. Until it lands the monitor shows one
ChatGPT pane. Where this page states no difference, the rules of the Claude
views hold: [profile table](monitor-accounts.md#profile-table),
[quick switch](monitor-accounts.md#quick-switch),
[account actions](monitor-accounts.md#account-actions), and
[live usage](live-usage.md#when-it-runs).

## Scope

- The views appear in the in-process monitor on macOS and Linux while the
  `chatgpt` source is enabled. In every other monitor the ChatGPT pane, the
  Codex card, the header, and the switcher stay as they are.
- The **login in use** is the login a new Codex request takes: the override's
  under an [override](codex-accounts.md#selection), otherwise the selected
  account's. A [selection failure](codex-accounts.md#selection) leaves none.
- With a custom Codex base URL no account has live usage. Selection and the
  other actions still work.
- ChatGPT accounts have no [limit notice](monitor-notices.md#limit-notice) and
  no session reminder, and selecting one changes neither for Claude.

## Reading the accounts

One reader serves [`codex accounts list`](codex-accounts.md#list) and the
monitor, so both show the same rows, order, states, and same accounts.

- The monitor reads every home, selected or not, without a lock, and writes
  nothing. It therefore never shows `busy`: an account that is being signed in
  or removed shows `not signed in` once its marker or its login is gone.
- It keeps the name, home identity, email, account ID, token expiry, and
  credential ID in memory. It keeps no token, and none of these values goes to a
  file, the log, or the snapshot.
- It reads at start, when Usage or the switcher opens, on `r`, and after an
  action. At most once per second it also checks `.selected`, the account names,
  and the metadata of each marker and `auth.json`. It parses an `auth.json`
  again only when its device, inode, size, or change time differs. A `use` in
  another terminal therefore shows without a key. These reads run where the
  Claude roster reads run.
- `signed in` becomes `refreshes on use` or `expired` when the token expires,
  without a new read.
- Every shown text passes the
  [terminal text filter](security.md#terminal-output). Emails also have the
  display limit of [Claude account details](claude-accounts.md#account-details).

## Accounts table

The table replaces the ChatGPT pane in Usage. At 120, 80, and 60 columns:

```text
╭ ChatGPT accounts ───────────────────────────────────────────────────────────────────── ● Selected: work  ★ Suggested ╮
│   NAME     ACCOUNT           5H                       WEEK                     STATUS            SEEN                │
│   default  dev@example.com   ███┃░░░  42% 1h54m       ███┃█░░  61% ▲ 3d4h      available         2m ago              │
│●  work     ops@example.com   █████┃█  91% ! 42m       ███░┃░░  55% 2d1h        near limit        2m ago              │
│ ★ backup   lab@example.com   ░┃░░░░░   8% 4h10m       ┃░░░░░░  12% 6d1h        available         2m ago              │
│   team     dev@team.example  -                        -                        refreshes on use  -                   │
│ [Enter Use]  [L Sign in]  [D Remove]  [A Add]  [R Refresh]                                                           │
│ team · dev@team.example                                                                                              │
╰──────────────────────────────────────────────────────────────────────────────────────────────────────────────────────╯
╭ ChatGPT accounts ───────────────────────────── ● Selected: work  ★ Suggested ╮
│   NAME     5H               WEEK             STATUS                          │
│   default   42% 1h54m        61% ▲ 3d4h      available                       │
│●  work      91% ! 42m        55% 2d1h        near limit                      │
│ ★ backup     8% 4h10m        12% 6d1h        available                       │
│   team     -                -                refreshes on use                │
│ [Enter Use]  [L Sign in]  [D Remove]  [A Add]  [R Refresh]                   │
│ team · dev@team.example                                                      │
╰──────────────────────────────────────────────────────────────────────────────╯
╭ ChatGPT accounts ───────── ● Selected: work  ★ Suggested ╮
│   NAME     5H         WEEK       STATUS                  │
│   default   42%        61% ▲     available               │
│●  work      91% !      55%       near limit              │
│ ★ backup     8%        12%       available               │
│   team     -          -          refreshes on use        │
│ [Enter Use]  [L Sign in]  [D Remove]  [A Add]            │
│ team · dev@team.example                                  │
╰──────────────────────────────────────────────────────────╯
```

- The columns are the marks, `NAME`, `ACCOUNT`, `5H`, `WEEK`, `STATUS`, `SEEN`,
  and the note `same as <name>`. There is no `PLAN`, because the reader has
  none, and no `LOGIN`, because `STATUS` carries the login state. The bottom
  border has no total, because the plans can differ unseen.
- Rows keep the order of `list`: `default`, then the names. They are never
  sorted by usage.
- `●` marks the account `.selected` names, also when that account cannot be
  used, and `★` the suggested one.
- Percents are whole numbers rounded down, and bars use the teal of the Codex
  card with the [pace tick and marks](tui-layout.md#pace-tick-and-marks).
- A window of 5 hours goes under `5H` and one of 7 days under `WEEK`. A window
  of another length takes the first free column and names its length in place of
  the reset, such as `12% of 120m`. The message line gives its reset.
- Columns give way in this order: the note, the account beyond 16 cells, `SEEN`,
  the bars, `ACCOUNT`, the name beyond 8 cells, and the reset times. Without
  reset times a window takes 9 cells, and the name takes back the free room. The
  marks, name, both percents, and `STATUS` always show.

`STATUS` is the first match:

| `STATUS`                                        | When                                                                            | Color    |
| ----------------------------------------------- | ------------------------------------------------------------------------------- | -------- |
| `unsafe`, `not signed in`, `expired`            | The [login state](codex-accounts.md#list) of `list`                             | Red      |
| `login rejected`                                | ChatGPT [rejected](#live-usage) this login                                      | Red      |
| `refreshes on use`                              | The login state of `list`                                                       | Dim      |
| `limited`, `near limit`, `available`, `unknown` | The [profile state](monitor-accounts.md#profile-state) rules, over every window | As there |

`5H` shows `not checked` only for a `signed in` account that was never read. For
an account that cannot be read, both windows and `SEEN` show `-`. The
`refreshing`, `stale`, and `unknown · <reason>` labels follow the profile table.

`★` follows the suggestion rules of the
[profile state](monitor-accounts.md#profile-state), without its
`no limits reported` group. Only a `signed in` account with a fresh value can
have it, so `refreshes on use` is never suggested. Under an override no row has
it.

### Message line

The last line of the pane shows the first of these that applies:

1. The result of the last ChatGPT action or selection.
2. The text of a selection failure, in red.
3. The override sentence of [`list`](codex-accounts.md#commands), in yellow.
4. The focused row in full: the name, the account, a check error for an `unsafe`
   account, `same account as <name>`, and `★ suggested: most room`. While the
   focus is in the Claude table, this is the row the pane last focused.

The `%` notice stays on the Claude message line.

### Override and selection failure

- Under an override, the first row is `(override)`, a name no account can have.
  It shows the account and usage of the login in use, never its path. `Enter`,
  `l`, and `d` on it only show the override sentence.
- The other rows stay, all read-only. `●` stays on the selected account, and the
  top border reads `● Selected: <name>, ignored`. An account that is the same as
  the override's shows `same as (override)`.
- When `.selected` holds no usable name, no row has `●` and the top border reads
  `● Selected: none`. `Enter` on a valid account repairs the selection.
- When the store cannot be opened, only `default` shows, with the failure text
  on the message line.

### Layout and focus

- The Claude table and the ChatGPT table stack at every width, Claude first.
  Each has its own button line and message line, and wants its rows plus 5
  lines.
- When the space for both is too short, the pane without the focus gives up
  lines first, down to 4 with its borders, then the pane with the focus. Below 8
  lines only the pane with the focus shows. Inside a pane the header goes first,
  then the message line, and the rows scroll to the focused one.
- The focus is one row in one pane, held by name. `Up` and `Down` move through
  the Claude rows, then the ChatGPT rows, and stop at both ends. Each pane
  remembers its last focused row, at first its selected one, and returns to the
  selected one when that row is gone. Only the pane with the focus highlights a
  row.
- A row click moves the focus and refreshes nothing. A click on a button focuses
  its pane and then acts as its key.
- The rows and the message line are separate
  [selectable regions](tui-selection.md#selectable-panes), as in the profile
  table. A release checks the row's home identity again.

## Live usage

The call, its headers, limits, and parsing stay as
[ChatGPT subscription](live-usage.md#chatgpt-subscription) defines. This section
owns which login a call uses and which row shows the result.

| Account           | How the login is read                                                                       | Token refresh           | Asked                                                       |
| ----------------- | ------------------------------------------------------------------------------------------- | ----------------------- | ----------------------------------------------------------- |
| The login in use  | Through the [resolver](codex-accounts.md#request-binding) and its home's auth manager       | As a request may        | On Overview and in Usage, `signed in` or `refreshes on use` |
| Any other account | One read of `auth.json` with the checks of [`list`](codex-accounts.md#list), without a lock | Never, by any code path | While Usage is open, `signed in`                            |

- **Read-only accounts:** the attempt uses the access token only before its
  expiry and drops it when the call ends. It never calls the auth manager, which
  refreshes a token close to its expiry, and never retries a 401. The attempt
  settles which row of the table above applies when it starts.
- **Binding:** a value belongs to the home identity and account tag of the login
  that was sent. A row shows it only while its current home identity and account
  tag are the same. It is also dropped when the login's
  [user](codex-accounts.md#account-and-user) changes, because members of one
  workspace may share an account ID. This check replaces the comparison with the
  account of the last Codex request. A login without an account ID has no tag
  and shows `unknown · not available`.
- **Same account:** rows that `list` calls the same account share one attempt
  and one 30 second floor, and each stores the result under its own binding. The
  attempt uses the login in use when it is among them, otherwise the first
  `signed in` row.
- **Rejected login:** an HTTP 401, or a refresh that the login server rejected,
  marks that credential ID of that home as rejected, in memory only. The timer
  skips a rejected login. `r` and the card's button ask it again. A success, or
  an `auth.json` with another credential, clears the mark.
- **Timing:** the 5 minute due time, the 30 second floor, the 15 minute
  freshness, and the handoff pause stay. Opening Usage asks every `signed in`
  account that is not within its floor; the exception to the floor is for Claude
  only. At most two ChatGPT calls run at once, the login in use first, then
  table order.
- **Selection change:** the new login in use is asked at once, unless it is
  within its floor. The previous account becomes read-only. An attempt already
  running for it finishes on its own home.
- **Closing Usage** cancels the attempts of every account but the login in use.
- **Before `l` or `d`** runs, the monitor cancels that account's attempt. After
  the command ends, it drops that account's value and rejection.

## Actions

| Key     | Action        | Runs                                                         | Mode       |
| ------- | ------------- | ------------------------------------------------------------ | ---------- |
| `Enter` | Use           | The steps of [`use`](codex-accounts.md#use)                  | In process |
| `a`     | Add           | `codex accounts login <name> --expect-absent`                | Handoff    |
| `l`     | Sign in again | `codex accounts login <name> --expect <identity>`            | Handoff    |
| `d`     | Remove        | `codex accounts remove <name> --yes --expect <identity>`     | Handoff    |
| `r`     | Refresh       | Reads both rosters and asks every source, for both providers | In process |

The keys act on the pane with the focus, so `a` adds a ChatGPT account only from
the ChatGPT table. `s` does nothing there and has no button, because a selection
already applies to running sessions. One action runs at a time across both
providers.

### Use

1. `Enter` on an account that is not selected opens a confirmation. It records
   the account's home identity and the content of `.selected`, or its absence.
2. `Enter` in the confirmation runs the steps of `use` without waiting for a
   lock. Under `.selector.lock`, `.selected` must equal the recorded content and
   the home the recorded identity. `default` has no identity check.
3. On success the message line shows `Codex requests now use <name>.` New
   requests use the account at once, and running requests finish on the previous
   one.

### Sign in, add, and remove

- Before a command runs, the monitor reads the accounts again. `l` and `d` need
  a listed name and `a` an unlisted one. `list` shows a home without its marker,
  so a cancelled sign-in is finished with `l`, not `a`.
- An unknown identity is passed as `unknown`, which the command refuses.
- `l` and `d` also run on an `unsafe` account. The command names the path and
  the fix in the terminal.
- `codex accounts login` and `remove` need a terminal as standard input and
  standard error. When the monitor's own standard error is not a terminal, the
  handoff passes them its terminal for both.
- The message line shows the result as for a Claude handoff. The labels are
  `Add ChatGPT <name>`, `Sign in to ChatGPT <name>`, and
  `Remove ChatGPT <name>`.
- Under an override `a`, `l`, and `d` still run, as the commands do.

### Confirmations

Each uses the overlay of the matching Claude confirmation, with its size rule,
and shows the name and the account under its title.

| Action | Title                               | Other lines                                                                                                                                       |
| ------ | ----------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------- |
| Use    | `Use this ChatGPT account?`         | Its usage; `Running requests finish on <selected>`                                                                                                |
| Name   | `New ChatGPT account name`          | The typed name and any refusal                                                                                                                    |
| Add    | `Add ChatGPT account and sign in?`  | `Opens the Codex sign-in in this terminal`                                                                                                        |
| Login  | `Sign in to ChatGPT again?`         | `Signs this account out first, even if you cancel later`; when this home holds the login in use, `Codex requests fail until the sign-in finishes` |
| Remove | `Sign out and delete this account?` | `Deletes its Codex home`; for the selected account without an override, `Codex requests then use default`                                         |

Under an override, `Add`, `Login`, and `Remove` also show the override sentence.

### Refusals

A refusal changes nothing and shows its text on the message line.

| Key                     | When                                    | Text                                                         |
| ----------------------- | --------------------------------------- | ------------------------------------------------------------ |
| `Enter`                 | An override is set                      | `<variable> is set, so duolane ignores the selected account` |
| `Enter`                 | `not signed in` or `expired`            | `<name> is not signed in; press l on it`                     |
| `Enter`                 | `login rejected`                        | `ChatGPT rejected the login of <name>; press l on it`        |
| `Enter`                 | Either of these two for `default`       | The same text, ending in `; run codex login`                 |
| `Enter`                 | `unsafe`                                | `<name> is unsafe; run duolane codex accounts list`          |
| Confirmed use           | `.selected` changed                     | `Selection not saved; reload and retry`                      |
| Confirmed use           | The home identity changed or is unknown | `account changed or identity unknown; reload and retry`      |
| Confirmed use           | A lock is busy, or a check fails        | The text of [`use`](codex-accounts.md#locks)                 |
| `l`                     | `default`                               | `the default login belongs to Codex CLI; run codex login`    |
| `d`                     | `default`                               | `the default login cannot be removed`                        |
| `a`                     | An invalid or listed name               | The texts of the Claude name entry                           |
| Confirmed `a`           | The name is now listed                  | `<name> already exists; nothing ran`                         |
| Confirmed `l`, `d`      | The name is no longer listed            | `<name> is no longer registered; nothing ran`                |
| Confirmed `a`, `l`, `d` | The accounts cannot be read             | `Could not read the accounts; nothing ran`                   |
| Any action              | Another action runs                     | `Busy: <label>`                                              |

A button is dim when its key would be refused for the focused row, and `Enter`
also on the selected row, where the key does nothing.

## Switcher

`n` opens one switcher with a section per provider:

```text
╭ Switch account ────────────────────────────────────────────╮
│   NAME      ACCOUNT           5H           WEEK            │
│ Claude: next launch                                        │
│ ✓ default   dev@example.com   ███░░░  58%  ██░░░░  33%     │
│ ★ work      ops@example.com   █░░░░░  12%  ██░░░░  25%     │
│ ChatGPT: new Codex requests                                │
│   default   dev@example.com   ███░░░  42%  ████░░  61%     │
│ ✓ work      ops@example.com   █████░  91%  ███░░░  55%     │
│ ★ backup    lab@example.com   ░░░░░░   8%  █░░░░░  12%     │
│   team      dev@team.example  refreshes on use             │
├────────────────────────────────────────────────────────────┤
│ Enter use  L sign in  A add  M manage  Esc close           │
╰────────────────────────────────────────────────────────────╯
```

- Both sections share the columns, and the account column drops for both. The
  section lines scroll with the rows. A row without fresh numbers shows its
  `STATUS` or label in place of both windows. ChatGPT accounts that are
  `not signed in` come last in their section, without a `Signed out` line.
- A **target** in the ChatGPT section is an account that is not selected, is not
  the same account as the selected one, and is `signed in` or
  `refreshes on use`. The first target is the suggested account, otherwise the
  next target after the selected one in table order.
- `n` opens the switcher with the focus on the first Claude target, on the saved
  profile without one, or in the ChatGPT section when `CLAUDE_CONFIG_DIR`
  overrides the Claude one. A click on a chip opens it in that chip's section.
- `Enter` or a click on a row uses that account without a confirmation, with the
  checks and texts of [use](#use) and [refusals](#refusals). The record is the
  state the switcher last showed. The result shows on the ChatGPT message line.
- Under an override of one provider, its section holds only the override text of
  its table and takes no focus. Under both, the switcher does not open.
- With both sections, the notice for a single profile does not apply.

## Keys and precedence

The first open item in this list takes the key. Keys it does not name do
nothing, and `Ctrl-C` keeps its meaning everywhere.

| Open                | Keys                                                                                                                                                                                                                                              |
| ------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Held text selection | `Esc` clears it. Any other key clears it and then acts below                                                                                                                                                                                      |
| Shutdown prompt     | `y` stops; `n`, `Esc`, and `q` cancel                                                                                                                                                                                                             |
| Help or setup       | As today; no account key acts under them                                                                                                                                                                                                          |
| Switcher            | `Up`, `Down`, `j`, `k`: every row of both sections, wrapping. `Tab`: the first target of the other section, or its selected row. `n`: the next target in this section. `Enter`: use. `L`, `A`, `M`, `Esc`, `q`: as today, for the focused section |
| Session reminder    | Its own keys, for Claude only                                                                                                                                                                                                                     |
| Name entry          | Name characters, `Backspace`, `Enter`, `Esc`                                                                                                                                                                                                      |
| Confirmation        | `Enter` confirms, `Esc` cancels, `q`, `?`, and `b` as today. On `Use this ChatGPT account?`, `n` closes it and opens the switcher in the ChatGPT section                                                                                          |
| Usage, nothing else | `Up`, `Down`, `Enter`, `a`, `l`, `d`, `r`, `%`, `n`, `Esc`, and the global keys                                                                                                                                                                   |

`Tab` is listed in help, not in the switcher footer, which would no longer fit
60 columns.

## Header chips

- With these views on, the header has a Claude chip and then a ChatGPT chip, and
  each names its provider: `● Claude work  5h ███░░░  58%` and
  `● ChatGPT work  5h █████░  91%`. The window, bar, percent, and dot colors
  follow the [Claude chip](monitor-accounts.md#quick-switch).
- A selection failure shows a red dot and `ChatGPT not usable`. An override
  hides the chip of its own provider only.
- When the header is too narrow, parts give way in this order: the server
  information, the ChatGPT bar, the Claude bar, the ChatGPT window and percent,
  and the ChatGPT chip. Names are cut at 16 cells.

## Codex card

- The title is `Codex · <name>` for the selected account and
  `Codex · (override)` under an override. The card shows the live usage of the
  login in use, with the refresh button. A red `STATUS` of its row, such as
  `login rejected`, shows in place of the numbers.
- On a selection failure the card reads `account not usable` in red, without
  numbers or a button. The title keeps the name when `.selected` holds one.
- The last line follows the Claude card:
  `N more accounts · fullest week P% <name>`, or `N more accounts · none fresh`.
  N leaves out the login in use, and the named account is never the same account
  as it.
- While the snapshot counts API key requests, the line reads
  `N more accounts · API key requests M`. With no other account it stays
  `API key requests M · outside the plan`.

## Other monitors and the snapshot

HTTP `/monitor`, `duolane monitor`, and `duolane demo` show nothing about
accounts: no name, email, account ID, account tag, identity, path, selection,
override, login state, or live usage. The snapshot gains no field, and the
protocol version stays. Their Codex card and ChatGPT pane keep the
[reported limits](monitor.md#reported-limits).

## Testing

The tests use a temporary config directory and `HOME`, toy tokens, a mock usage
endpoint, and a fake `duolane` for handoffs. Rendering tests cover 120, 80, and
60 columns. An assertion message never holds a token or a response body.

`monitor_snapshot_json_names_no_chatgpt_account` proves the anonymity rule. It
selects a named toy account, sends one mocked Codex request, reads its live
usage, then breaks the selection and sends another request. The body of
`/monitor` must hold none of the account's name, email, account ID, account tag,
home path, or home identity, and its keys must equal a fixed list.
