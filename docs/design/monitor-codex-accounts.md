# Monitor Codex accounts

How the in-process monitor shows, selects, signs in to, and removes the
[ChatGPT accounts](codex-accounts.md) of
[ADR 0008](../adr/0008-codex-accounts.md). Slice 6d adds this page; the switcher
section and header chips are missing. Where it states no difference, the Claude
rules hold: [profile table](monitor-accounts.md#profile-table),
[quick switch](monitor-accounts.md#quick-switch),
[account actions](monitor-accounts.md#account-actions),
[live usage](live-usage.md#when-it-runs).

## Scope

- The views appear in the in-process monitor on macOS and Linux while the
  `chatgpt` source is enabled. Otherwise the ChatGPT pane, the Codex card, the
  header, and the switcher stay as they are, apart from the stacked layout.
- The **login in use** is the login a new Codex request takes: the override's
  under an [override](codex-accounts.md#selection), otherwise the selected
  account's. A [selection failure](codex-accounts.md#selection) leaves none.
- ChatGPT accounts have no [limit notice](monitor-notices.md#limit-notice) and
  no session reminder, and selecting one changes neither for Claude.

## Reading the accounts

One reader serves [`codex accounts list`](codex-accounts.md#list) and the
monitor, so both show the same rows, order, states, and same accounts.

- The monitor reads every home, selected or not, without a lock, and writes
  nothing. It therefore never shows `busy`: an account that is being signed in
  or removed shows `not signed in` once its marker or its login is gone.
- It keeps the name, home identity, account ID, email, subject (the `sub`
  claim), token expiry, and credential ID in memory. It keeps no token, and none
  of these values goes to a file, the log, or the snapshot.
- It reads at start, when Usage or the switcher opens, on `r`, and after an
  action. At most once per second it also checks `.selected`, the account names,
  and the metadata of each marker and `auth.json`. It parses an `auth.json`
  again only when its device, inode, size, or change time differs. This check
  runs with the Claude roster reads and never closes or rewrites a confirmation
  or name entry.
- The **binding** of a login is its home identity, account ID, and
  [user](codex-accounts.md#account-and-user). It is unchanged when all three are
  equal, counting unknown on both sides as equal and on one side as not.
- `signed in` becomes `signed in (idle)` or `expired` at the token's expiry.
- Every shown text passes the
  [terminal text filter](security.md#terminal-output). Emails also have the
  display limit of [Claude account details](claude-accounts.md#account-details).

## Accounts table

The table replaces the ChatGPT pane in Usage. It is drawn at 120 and 60 columns;
80 adds the reset times and `[R Refresh]` to 60.

```text
╭ ChatGPT accounts ───────────────────────────────────────────────────────────────────── ● Selected: work  ★ Suggested ╮
│   NAME     ACCOUNT           5H                       WEEK                     STATUS            SEEN                │
│   default  dev@example.com   ███┃░░░  42% 1h54m       ███┃█░░  61% ▲ 3d4h      available         2m ago              │
│●  work     ops@example.com   █████┃█  91% ! 42m       ███░┃░░  55% 2d1h        near limit        2m ago              │
│ ★ backup   lab@example.com   ░┃░░░░░   8% 4h10m       ┃░░░░░░  12% 6d1h        available         2m ago              │
│   team     dev@team.example  -                        -                        signed in (idle)  -                   │
│ [Enter Use]  [L Sign in]  [D Remove]  [A Add]  [R Refresh]                                                           │
│ team · dev@team.example · select it to refresh the login and see its limits                                          │
╰──────────────────────────────────────────────────────────────────────────────────────────────────────────────────────╯
╭ ChatGPT accounts ───────── ● Selected: work  ★ Suggested ╮
│   NAME     5H         WEEK       STATUS                  │
│   default   42%        61% ▲     available               │
│●  work      91% !      55%       near limit              │
│ ★ backup     8%        12%       available               │
│   team     -          -          signed in (idle)        │
│ [Enter Use]  [L Sign in]  [D Remove]  [A Add]            │
│ select it to refresh the login and see its limits        │
╰──────────────────────────────────────────────────────────╯
```

- The columns are the marks, `NAME`, `ACCOUNT`, `5H`, `WEEK`, `STATUS`, `SEEN`,
  and the note `same as <name>`. `STATUS` carries the login state. The reader
  knows no plan, so there is no `PLAN` column and no total on the bottom border.
- Rows keep the order of `list`: `default`, then the names.
- `●` marks the account `.selected` names, even unusable
  ([override](#override-and-selection-failure) apart); `★` the suggested one.
- Percents are whole numbers rounded down, and bars use the teal of the Codex
  card with the [pace tick and marks](tui-layout.md#pace-tick-and-marks).
- A window of 5 hours goes under `5H` and one of 7 days under `WEEK`. A window
  of another length has no column: the message line of the focused row names it,
  such as `120m 12% used`, and `STATUS` still counts it.
- Columns give way in this order: the note, the account beyond 16 cells, the
  bars, `ACCOUNT`, `SEEN`, the name beyond 8 cells, and the reset times; none
  leaves as the table widens, so `SEEN` stays gone. Without reset times a window
  takes 9 cells, or 11 when a row reads `not checked` and it fits; the name
  takes the free room. Marks, name, percents, `STATUS` stay.

`STATUS` is the first match:

| `STATUS`                                        | When                                                                            | Color    |
| ----------------------------------------------- | ------------------------------------------------------------------------------- | -------- |
| `file error`, `not signed in`, `expired`        | The [login state](codex-accounts.md#list) of `list`                             | Red      |
| `login rejected`                                | ChatGPT [rejected](#live-usage) this login                                      | Red      |
| `signed in (idle)`                              | The login state of `list`                                                       | Dim      |
| `limited`, `near limit`, `available`, `unknown` | The [profile state](monitor-accounts.md#profile-state) rules, over every window | As there |

`5H` shows `not checked` only for a `signed in` account that was never read. For
an account the monitor does not ask, and for every account under a custom Codex
base URL, which has no live usage, both windows and `SEEN` show `-`. The
`refreshing`, `stale`, and `unknown · <reason>` labels follow the profile table.

`★` follows the [profile state](monitor-accounts.md#profile-state) suggestion
rules without `no limits reported`: `signed in`, fresh, no override. Only such a
login, not rejected, covers a later row of its account. The top border shows
`★ Suggested` only with such a row.

### Message line

The last line shows the first that applies: the last ChatGPT refusal or failure;
a selection failure's text, in red; the last success; under an override, name,
account, and in yellow `! unset <variable> and restart duolane serve`; otherwise
the focused row (the `%` notice stays on Claude's), which reads: name, account,
other windows, the reset times the columns lack
(`5H resets in <time>, WEEK <time>`, or `WEEK resets in <time>` alone),
`seen <age>` without that column, `same account as <name>`,
`★ suggested: most room`, and the next step: `press l to sign in` when
`not signed in`, `press l to sign in again` when `expired` or `login rejected`,
for `default` in these `run codex login in a terminal`, and
`select it to refresh the login and see its limits` when idle and not in use. A
line too long drops the name, `seen <age>`, the account, then ends with `…`. A
`file error` row reads name, account, the error, and always ends with
`run duolane codex accounts list`. When it does not fit without name and
account, or a selection failure does not fit, the line is the reason, the path,
cut with `…`, and that whole command.

### Override and selection failure

- Under an override, the first row is `(override)`, a name no account can have,
  with the account and usage of the login in use, never its path; `Enter`, `l`,
  and `d` on it only show the [override sentence](codex-accounts.md#commands).
- The other rows stay, none the login in use. The green `●` is on `(override)`,
  a dim `○` on the selected account, and the top border reads
  `○ Selected: <name>, ignored`. The override's twin shows `same as (override)`.
- `.selected` has **no usable name** when it cannot be read as a valid name, or
  names an unlisted account. Then no listed account has `●` and the top border
  reads `● Selected: none`. `Enter` on a valid account repairs it.
- When the store cannot be opened, only `default` and the failure text show.

### Layout and focus

- The in-process monitor stacks the Claude table above the ChatGPT table, or the
  plain ChatGPT pane, at every width. Each table wants its rows plus 5 lines.
- Only the table with the focus highlights a row and draws its buttons. The
  other keeps the button line empty, so no row moves with the focus, and its
  message line describes its selected row, or under an override the login in
  use.
- When the space for both is too short, the table without the focus gives up
  lines first, down to 4 with its borders, then the table with the focus. Below
  8 lines only the table with the focus shows. Inside a table an empty button
  line goes first, then the header, then the message line. The rows scroll to
  the focused one, or without the focus to the selected one.
- The focus is one row, held by provider and name. `Up` and `Down` move through
  the Claude rows, then the ChatGPT rows, and stop at both ends. When the
  focused row is gone, the focus moves to the selected row of its table, or to
  the first row when none is selected.
- With the focus in a table, the footer and `?` show only its keys; `n` shows
  for the Claude table alone until the switcher has both sections.
- A row click moves the focus and refreshes nothing. Any other click in the
  table without the focus moves it to that table's selected row likewise.
- The rows and the message line are separate
  [selectable regions](tui-selection.md#selectable-panes), as in the profile
  table. A release checks the row's binding again.

## Live usage

The call, its headers, limits, and parsing stay as
[ChatGPT subscription](live-usage.md#chatgpt-subscription) defines. This section
owns which login a call uses and which row shows the result.

| Account           | How the login is read                                                                          | Token refresh           | Asked                                                       |
| ----------------- | ---------------------------------------------------------------------------------------------- | ----------------------- | ----------------------------------------------------------- |
| The login in use  | Through the [resolver](codex-accounts-requests.md#request-binding) and its home's auth manager | As a request may        | On Overview and in Usage, `signed in` or `signed in (idle)` |
| Any other account | One read of `auth.json` with the checks of [`list`](codex-accounts.md#list), without a lock    | Never, by any code path | While Usage is open, `signed in`                            |

- **Login in use:** on an HTTP 401 the attempt forces one refresh and sends once
  more, as a request does, within the same 10 seconds. A login that changed
  meanwhile ends the attempt without a result.
- **Read-only accounts:** the attempt uses the access token only before its
  expiry, drops it when the call ends, and never retries or calls the auth
  manager. Which row of the table applies is settled when the attempt starts.
- **Value:** a value has the binding of the login that was sent, the account tag
  standing for the account ID, and is filed under that login. A row shows it
  only while its binding is unchanged, and `unknown · not available` without an
  account ID. An attempt that read no login files nothing. After it, or a reply
  for another login, the asked row waits 30 seconds or for the roster.
- **Rejected login:** for the login in use a second 401, a rejected refresh, or
  a 401 without a refresh token, and for another account any 401, marks that
  credential rejected, in memory only. The mark belongs to the credential, not a
  home. A rejected login counts as `not signed in` for the suggestion, switcher
  targets, the same-account sender, and every call the monitor starts itself
  (timer, opening Usage, selection change). Only `r` and the card's button ask
  it again. Its success clears the mark, as does a failure-free roster read
  where every row has a credential and none has it.
- **Same account:** rows that `list` calls the same account share one attempt
  and one 30 second floor, each storing the result under its own binding. The
  sender is the login in use if among them, else the first `signed in` row.
- **Timing:** the 5 minute due time, 30 second floor, 15 minute freshness, and
  handoff pause stay. Opening Usage asks every `signed in` account outside its
  floor; only Claude has an exception to the floor. At most two ChatGPT calls
  run at once: the login in use, then table order.
- **Selection change:** the new login in use is asked at once, unless within its
  floor. A running attempt finishes on its own home.
- **Closing Usage** cancels the attempts of every account but the login in use.
- **After `l` or `d`** the monitor drops that account's value and rejection.

## Actions

| Key     | Action        | Runs                                                                    | Mode       |
| ------- | ------------- | ----------------------------------------------------------------------- | ---------- |
| `Enter` | Use           | The steps of [`use`](codex-accounts.md#use)                             | In process |
| `a`     | Add           | `codex accounts login <name> --expect-absent`                           | Handoff    |
| `l`     | Sign in again | `codex accounts login <name>` with the [recorded login](#account-check) | Handoff    |
| `d`     | Remove        | `codex accounts remove <name> --yes` with the recorded login            | Handoff    |
| `r`     | Refresh       | Reads both rosters and asks every source, for both providers            | In process |

The keys act on the focused table only. Both providers share one running action.
`s` runs nothing and has no button: it shows the refusal of `Enter`,
`<name> is already selected`, or
`Press Enter to use <name>; running sessions switch on their next Codex request`.

### Use

1. `Enter` on an account that is not selected opens a confirmation. It records
   the content of `.selected`, or its absence. On the selected account it only
   shows a [refusal](#refusals), if one applies.
2. `Enter` in the confirmation runs the steps of `use` without waiting for a
   lock. Under `.selector.lock`, `.selected` must equal the recorded content,
   and `Enter` must not refuse the login state, also for `default`.
3. On success the message line shows `Codex requests now use <name>.` Running
   requests finish on the previous account.

### Account check

- Every overlay for a listed account records the binding and the
  [login digest](codex-accounts.md#login-digest) of its row when it opens.
  Before the action runs, for `use` under `.selector.lock`, the monitor reads
  them again and refuses a change or an unknown home identity. `use` on
  `default`, its only action, compares the account ID and user alone.
- `--expect` and `--expect-login` carry the recorded values, never those of the
  second read, and the command compares them again once it holds its locks.

### Sign in, add, and remove

- `l` and `d` need a listed name and `a` an unlisted one. `list` shows a home
  without its marker, so a cancelled sign-in is finished with `l`, not `a`.
- `l` and `d` also run on a `file error` account whose home identity is known.
  The command names the path and the fix in the terminal.
- `codex accounts login` and `remove` need a terminal as standard input and
  standard error. The handoff passes its own when the monitor's is not one.
- The message line shows the result as for a Claude handoff, labeled
  `Add ChatGPT <name>`, `Sign in to ChatGPT <name>`, or `Remove ChatGPT <name>`.
  The monitor waits for `Enter` after a failure, every `login`, whose warnings
  only the terminal shows, and a `remove` that
  [skipped its sign-out](codex-accounts.md#remove), which reads
  `removed, but its sign-out was skipped`. Any other `remove` returns at once.

### Confirmations

Each uses the overlay of the matching Claude confirmation, with its size rule,
and shows the name and the account under its title. `r` cancels it and reloads.
Under an override, `Add`, `Login`, and `Remove` run and show its sentence.

| Action                 | Title                               | Other lines                                                                                                                                       |
| ---------------------- | ----------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------- |
| Use                    | `Use this ChatGPT account?`         | Its usage; `Running requests finish on <selected>`, if a name is selected                                                                         |
| Name                   | `New ChatGPT account name`          | The typed name and any refusal, with the Claude texts                                                                                             |
| Add                    | `Add ChatGPT account and sign in?`  | `Opens the Codex sign-in in this terminal`                                                                                                        |
| Login, `not signed in` | `Sign in to ChatGPT account?`       | `Opens the Codex sign-in in this terminal`, and the `Codex requests fail` line below                                                              |
| Login                  | `Sign in to ChatGPT again?`         | `Signs this account out first, even if you cancel later`; when this home holds the login in use, `Codex requests fail until the sign-in finishes` |
| Remove                 | `Sign out and delete this account?` | `~/.codex stays in place`; for the selected account without an override, `Codex requests then use default`                                        |

### Refusals

A refusal changes nothing and shows its text on the message line. A button is
dim when its key is refused, and `Enter` also on the selected row.

| Key                     | When                                      | Text                                                             |
| ----------------------- | ----------------------------------------- | ---------------------------------------------------------------- |
| `Enter`                 | An override is set                        | `<variable> is set, so duolane ignores the selected account`     |
| `Enter`                 | `not signed in`                           | `<name> is not signed in; press l on it`                         |
| `Enter`                 | `expired`                                 | `<name> login expired; press l on it`                            |
| `Enter`                 | `login rejected`                          | `ChatGPT rejected the login of <name>; press l on it`            |
| `Enter`                 | Any of these three for `default`          | The same text, ending in `; run codex login`                     |
| `Enter`                 | `file error`                              | `<name>: file error; run duolane codex accounts list`            |
| `Enter`, `l`, `d`       | The home identity is unknown              | `<name>: home identity unknown; run duolane codex accounts list` |
| Confirmed use           | `.selected` changed                       | `Selection not saved; reload and retry`                          |
| Confirmed use           | A lock is busy, or a check fails          | The text of [`use`](codex-accounts.md#locks)                     |
| `l`                     | `default`                                 | `the default login belongs to Codex CLI; run codex login`        |
| `d`                     | `default`                                 | `default (~/.codex) belongs to Codex CLI and cannot be removed`  |
| Any confirmed action    | The [account check](#account-check) fails | `account changed or identity unknown; reload and retry`          |
| Confirmed `a`           | The name is now listed                    | `<name> already exists; nothing ran`                             |
| Confirmed `l`, `d`      | The name is no longer listed              | `<name> is no longer registered; nothing ran`                    |
| Confirmed `a`, `l`, `d` | The accounts cannot be read               | `Could not read the accounts; nothing ran`                       |
| Any action              | Another action runs                       | `Busy: <label>`                                                  |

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
│   team      dev@team.example  signed in (idle)             │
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
  `signed in (idle)`. The first target is the suggested account, otherwise the
  next target after the selected one in table order.
- `n` opens the switcher with the focus on the first Claude target, on the saved
  profile without one, or in the ChatGPT section when `CLAUDE_CONFIG_DIR`
  overrides the Claude one. A click on a chip opens it in that chip's section.
- `Enter` or a click on a row uses that account without a confirmation, with the
  checks of [use](#use), the [account check](#account-check) against the row as
  last drawn, and the [refusals](#refusals). The ChatGPT line shows the result.
- When the binding of the focused ChatGPT row changes, the switcher closes and
  the message line shows `<name> changed; check it and try again`.
- `L` and `M` from the ChatGPT section open Usage with the focus on the row the
  switcher had, and `A` by the rule of [layout](#layout-and-focus).
- Under an override of one provider, its section holds only the override text of
  its table and takes no focus. Under both, the switcher does not open.
- The single-profile notice never shows next to a ChatGPT section, also under a
  Codex override with one Claude profile.

## Keys and precedence

The first open item in this list takes the key. Keys it does not name do
nothing, and `Ctrl-C` keeps its meaning everywhere.

| Open                              | Keys                                                                                                                                                                                                                                                                                                                                                             |
| --------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Held text selection               | `Esc` clears it. Any other key clears it and then acts below                                                                                                                                                                                                                                                                                                     |
| Shutdown prompt, help, or setup   | As today. No account key acts under them                                                                                                                                                                                                                                                                                                                         |
| Switcher                          | `Up`, `Down`, `j`, `k`: every row of both sections, wrapping. `Tab`: the first target of the other section, or its selected row; nothing when that section takes no focus. Only help lists `Tab`, because the footer has no room at 60 columns. `n`: the next target in this section. `Enter`: use. `L`, `A`, `M`, `Esc`, `q`: as today, for the focused section |
| Session reminder                  | Its own keys, for Claude only                                                                                                                                                                                                                                                                                                                                    |
| Name entry                        | Name characters, `Backspace`, `Enter`, `Esc`                                                                                                                                                                                                                                                                                                                     |
| Confirmation                      | `Enter` confirms, `Esc` and `r` cancel, `q`, `?`, and `b` as today. On `Use this ChatGPT account?`, `n` closes it and opens the switcher in the ChatGPT section                                                                                                                                                                                                  |
| Usage, focus in the ChatGPT table | `Up`, `Down`, `Enter`, `a`, `l`, `d`, `r`, `%`, `n`, `Esc`, and the global keys                                                                                                                                                                                                                                                                                  |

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

## Codex card

- The title is `Codex · <name>` for the selected account and
  `Codex · <variable>` under an override. The card shows the live usage of the
  login in use, with the refresh button. `file error`, `not signed in`,
  `expired`, or `login rejected` shows in place of the numbers.
- On a selection failure the card reads `account not usable` in red, without
  numbers or a button. With no usable name the title is `Codex`.
- The last line follows the Claude card: `N more · fullest week P% <name>`
  (`lowest week P% left`). N leaves out the login in use, and `<name>` is never
  the same account as it. Without a fresh value it reads
  `N more accounts · press u to check` while Usage would ask any such account,
  else `N more accounts · none fresh`; a custom Codex base URL asks none.
- While the snapshot counts API key requests, the line is
  `N more accounts · API key requests M`; with no other account,
  `API key requests M · outside the plan`.

## Other monitors and the snapshot

HTTP `/monitor`, `duolane monitor`, and `duolane demo` show nothing about
accounts, selection, override, login state, or live usage. The snapshot gains no
field and the protocol version stays. Their Codex card and ChatGPT pane keep the
[reported limits](monitor.md#reported-limits).

## Testing

Table, switcher, and header render at 120, 80, and 60 columns, the override
table and confirmations at 80. A hostile email goes through table, confirmation,
and switcher. `monitor_snapshot_json_names_no_chatgpt_account` proves anonymity
after a mocked request, a rejected login, and a broken selection: no name,
email, account ID, account tag, home path, or home identity, and fixed keys.
