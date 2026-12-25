# Codex accounts

`duolane codex accounts` keeps several ChatGPT logins in separate Codex homes
and saves which one the Codex route uses.
[ADR 0008](../adr/0008-codex-accounts.md) records the decision and its reasons.
This design owns the store, the locks, the commands, and how a request binds to
an account.

No code implements this design yet. Each section names the slice that adds it:
6a the store, selection, and commands; 6b request binding and refresh; 6c the
model catalog; 6d the monitor. Until 6b lands the proxy ignores the saved
selection, so 6a and 6b ship in one release.

## Store

Slice 6a. macOS and Linux only. Elsewhere every accounts command fails with
`ChatGPT accounts are unavailable on this platform`, and the proxy keeps today's
login path.

| Path under `<duolane config>/codex-accounts/` | Mode   | Content                                              |
| --------------------------------------------- | ------ | ---------------------------------------------------- |
| `.` (the store)                               | `0700` | Created by the first `login`                         |
| `.selected`                                   | `0600` | `<name>` and a newline, at most 64 bytes             |
| `.selector.lock`, `.account-<name>.lock`      | `0600` | Empty, never deleted                                 |
| `<name>/`                                     | `0700` | One Codex home                                       |
| `<name>/.duolane-ready`                       | `0600` | `ready` and a newline; its presence registers a home |
| `<name>/config.toml`                          | `0600` | `cli_auth_credentials_store = "file"` and a newline  |
| `<name>/auth.json`                            | `0600` | Written by Codex CLI and by a duolane refresh        |
| `<name>/auth.json.duolane.lock`               | `0600` | Empty; the refresh lock                              |
| `<name>/models_cache.json`                    | Safe   | Written by Codex CLI                                 |

- **Names** follow the [Claude profile rule](claude-accounts.md#commands), and
  `default` is never a named home.
- **Directories:** the config directory opens through the checked traversal,
  which allows a symlink there. The store and the home open relative to their
  parent's handle without following symlinks, and must be owned by the user,
  exactly `0700`, and pass the ACL check.
- **Private files** open relative to that handle with `O_NOFOLLOW` and must be
  regular, owned by the user, single-link, and exactly `0600`. duolane reads at
  most 256 KiB of `auth.json`.
- **`models_cache.json`** must be a regular single-link file owned by the user
  that has a [safe mode](security.md#local-paths), passes the ACL check, and is
  at most 8 MiB, as today. Otherwise it counts as missing.
- **`config.toml`** is replaced by renaming a new file over any file or symlink
  with that name, unread, because Codex CLI may have rewritten it.
- **Identity** of a home is its device, inode, and birth time, as in
  [profile identity](claude-accounts.md#profile-identity).

### Account and user

The account ID comes from `tokens.account_id`, then the ID token, then the
access token, as today. The user is the `email` claim of the ID token, then of
the access token, or the `sub` claim when either login has no email. Comparisons
use the full values, emails without case, before any display filter. A refresh
saves a non-empty new ID token, which duolane drops today.

## Locks

All locks are `flock` locks. Slice 6a adds the command locks, 6b the refresh
locks.

| Taken by                               | Lock                              | Mode      | Wait                                |
| -------------------------------------- | --------------------------------- | --------- | ----------------------------------- |
| `login`, `remove`                      | `.account-<name>.lock`            | Exclusive | 10 seconds                          |
| `use`, `list`, for each named home     | `.account-<name>.lock`            | Shared    | None                                |
| `use`, `remove`, to change `.selected` | `.selector.lock`                  | Exclusive | 10 seconds                          |
| Refresh, first                         | The home's in-process async mutex | Exclusive | 15 seconds                          |
| Refresh, starting                      | `.account-<name>.lock`            | Shared    | None                                |
| Refresh, starting                      | `auth.json.duolane.lock`          | Exclusive | 10 seconds                          |
| Refresh, saving                        | `.account-<name>.lock`            | Shared    | 40 seconds, [with a stop](#refresh) |

`default` has no account lock, because no command changes that login. Reading
`.selected`, `auth.json`, or `models_cache.json` for a request takes no lock. A
busy lock fails a command with
`account <name> is in use by another duolane command; retry when it finishes`,
or `the account selection is being changed; retry` for the selector.

This order cannot deadlock. The holder of `.selector.lock` waits for no lock. An
exclusive account holder waits only for `.selector.lock` and for Codex CLI,
which takes no duolane lock. A refresh takes the mutex first, and while it holds
`auth.json.duolane.lock` it waits only for a shared account lock, which only an
exclusive holder blocks.

## Selection

Slice 6a for the commands, 6b for the proxy. The first match wins:

1. `DUOLANE_CODEX_AUTH_FILE`, when not empty: that file.
2. `CODEX_HOME`, when not empty: `auth.json` in that directory.
3. `.selected`: the named home, or `default`.
4. No store or no `.selected`: `default`, which is `~/.codex`. Without a
   non-empty `HOME`, `default` has no login.

Rules 1 and 2 are the override. Under an override duolane does not use
`.selected` to choose a login, so a broken selection cannot fail a request.
Otherwise these states are a selection failure:

| State                                                                                  | Text the commands print                                                               |
| -------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------- |
| `.selected` holds no valid name or no newline                                          | `the saved Codex account selection is invalid; run duolane codex accounts use <name>` |
| The home is missing or has no `.duolane-ready`                                         | `Codex account <name> is not signed in; run duolane codex accounts login <name>`      |
| The store, `.selected`, the home, or its `auth.json` fails a check or cannot be parsed | The error, which names the path and any `chmod` fix                                   |

A registered home without `auth.json` is a missing login instead.

`use` writes `.selected` through the store's atomic replace. It does not parse
the old content, so it repairs an invalid name, but it refuses an old file that
is not a private file.

## Commands

Slice 6a. `login`, `use`, and `remove` require a name; there is no menu. Success
exits 0, a usage error exits 2, and any other failure exits 1 with its message
on standard error. Under an override, `login` and `use` continue after
`warning: <variable> is set, so duolane ignores the selected account` on
standard error, and `list` prints that sentence after its rows.

`login` and `remove` require standard input and standard error to be terminals,
and otherwise fail before they take a lock or change a file, so a process
without a terminal cannot sign an account out. Ctrl-C or a signal stops the
command and its child at any step. Running the same command again continues from
any state an interruption leaves.

### Running Codex CLI

- Find `codex` on `PATH` before changing anything, and run that absolute path.
  If it is missing, fail with
  `cannot find codex; install Codex CLI or put it on PATH`.
- Check that every direct entry of the home is a regular file or a directory,
  belongs to the user, and, if a file, has one link. Otherwise refuse and name
  the path, because Codex CLI could change another account's login through a
  link. The check does not descend: Codex CLI keeps
  [its own symlinks](https://github.com/openai/codex/blob/rust-v0.177.4/codex-rs/arg0/src/lib.rs)
  under `tmp/`.
- Then replace `config.toml`. Do both immediately before each run.
- Remove every variable whose name starts with `CODEX_`, `OPENAI_`, or
  `DUOLANE_`, except `CODEX_CA_CERTIFICATE`, then set `CODEX_HOME` to the home.
  This drops the
  [variables](https://learn.chatgpt.com/docs/config-file/environment-variables)
  that select another login or state directory.
- Use the home as the working directory and umask `077`.
- Let the child inherit the account lock, so the lock outlives a killed duolane
  until the child and its descendants exit. On normal completion duolane unlocks
  explicitly, so a browser that inherited the handle does not keep the lock.
- `codex login` uses the terminal and has no time limit. `codex debug models`
  and `codex logout` get no input and 30 seconds, and their output is discarded.

### Login

`duolane codex accounts login <name> [--expect <identity> | --expect-absent]`

`login default` fails with
`the default login belongs to Codex CLI; run codex login`. The two options are
hidden and serve the [monitor](#monitor).

1. Check the terminal and the name, print any override warning, and find
   `codex`.
2. Open or create the config directory and the store. Take the exclusive lock.
3. Open the home if it exists. `--expect` must equal its identity, which must
   include a birth time, and `--expect-absent` refuses a home with
   `.duolane-ready`. A refusal fails with
   `account changed or identity unknown; reload and retry`. Run the
   [entry check](#running-codex-cli) on everything that step 4 does not delete.
4. Create the home, or in an existing one delete `.duolane-ready`, run
   `codex logout` if every entry passes the check, so OpenAI can revoke the old
   login, and whatever its result delete `models_cache.json`, `auth.json`,
   `auth.json.lock`, and `auth.lock`, and `fsync`. From here until step 8 the
   account is signed out, also when the sign-in is cancelled or fails. If it is
   selected, warn that Codex requests fail until the sign-in finishes.
5. Run `codex login`. If it fails, stop with `Codex login failed`.
6. Check that the path still names the same `0700` directory, and that
   `auth.json` passes the private file check and holds an access token and a
   refresh token. Otherwise stop with
   `Codex CLI did not save a private ChatGPT login in <path>; the account was not registered`.
7. Run `codex debug models`. Its failure or timeout does not stop `login`.
8. Write `.duolane-ready` and unlock. Print `Signed in to <name> as <email>.`,
   without the email if it is unknown. Warn if another row is the
   [same account](#list); otherwise print the `use` command if `<name>` is not
   selected. Without a usable `models_cache.json`, say that the account uses the
   built-in models until Codex CLI writes one.

### List

`duolane codex accounts list` prints the columns `NAME`, `ACCOUNT`, and `LOGIN`:
`default` first, then every named home in name order, with `●` on the selected
account. It ignores store entries without a valid name. It runs no Codex CLI,
sends nothing, and writes nothing but a missing lock file. `ACCOUNT` is the
[email](#account-and-user) or `unknown`, filtered and cut like
[Claude account details](claude-accounts.md#account-details). `default` gets
only the checks of [request binding](#request-binding). `LOGIN` is the first
match:

| `LOGIN`            | Meaning                                                   |
| ------------------ | --------------------------------------------------------- |
| `busy`             | A `login` or `remove` holds the account lock              |
| `unsafe`           | The home or `auth.json` fails a check or cannot be parsed |
| `not signed in`    | A named home without `.duolane-ready`, or no access token |
| `signed in`        | The access token has not expired                          |
| `refreshes on use` | It has expired and a refresh token exists                 |
| `expired`          | It has expired and no refresh token exists                |

Two rows are the same account when their account IDs and emails both exist and
match; the later row ends with `same as <name>`. A selection failure prints its
text after the rows, and `list` still exits 0.

### Use

`duolane codex accounts use <name>`

1. Check the name and print any override warning.
2. For a named account, take the shared lock and require a home without a
   [selection failure](#selection). `use default` takes no account lock; without
   a store it succeeds and creates nothing.
3. Take `.selector.lock`, replace `.selected`, and unlock.
4. Print `Codex requests now use <name>.`

### Remove

`duolane codex accounts remove <name> [--yes] [--expect <identity>]`

1. Check the terminal, also with `--yes`. Refuse `default` with
   `the default login cannot be removed`, and an absent home with
   `unknown Codex account <name>`. Accept a home without `.duolane-ready`.
2. Open the home without following a symlink, whatever its mode, and compare
   `--expect`. Walk it read-only and refuse, changing nothing, when a directory
   cannot be read, belongs to another user, or lies deeper than 128 levels.
3. Without `--yes`, ask for the answer `yes`. Any other answer prints
   `Kept <name>.` and exits 0. The prompt holds no lock.
4. Take the exclusive lock. Refuse if the path no longer names the directory
   opened in step 2, and repeat the walk. Refuse if `.selected` exists and is
   not a private file; an invalid name in it does not matter.
5. If `auth.json` exists, run `codex logout`; a failure or timeout stops with
   `Codex logout failed; account kept`. If the home, `auth.json`, or another
   entry fails its check, skip the run and print
   `skipped codex logout because <path> is unsafe`. Only a run needs `codex`.
6. Take `.selector.lock`, write `default` if `.selected` names this account, and
   unlock.
7. Delete `.duolane-ready`, then the rest of the home without following links.
8. Unlock and print `Removed <name>.`, and say so if `default` is now selected.

### Auth status and startup

`duolane codex auth status` describes the login that [selection](#selection)
chooses and never refreshes it. When `.selected` names a home, a first line
reads `ChatGPT account: <name>`, plus `(ignored: <variable> is set)` under an
override; a broken `.selected` under an override adds no line and no error.
Otherwise the output is unchanged. A missing login names
`duolane codex accounts login <name>` for a named account and `codex login`
otherwise. A selection failure prints its text once in place of the login lines,
keeps the API key lines, and exits 1.

From slice 6b, `duolane serve` prints a selection failure as a warning and
starts, because the Claude route still works and `use` needs no restart.

## Request binding

Slice 6b. One resolver serves every Codex route. It runs when a request first
uses the `chatgpt` source and returns an immutable handle that the request keeps
through retries, refreshes, and streaming:

- the account name, for messages only;
- the home identity: canonical path, device, inode, and birth time if known;
- `home_fd`, the open home, and the directory handle and name of `auth.json`;
- the state shared by all requests on that identity: the refresh mutex and the
  catalog slot. A process-wide map holds it, and resolving another home drops
  the entries that no request holds.

`count_tokens` resolves `.selected` only when `chatgpt` is first in `authOrder`.

A named home must pass every [store](#store) check. If one fails and `.selected`
has changed since it was read, the resolver starts over once, because `remove`
changes the selection before it deletes the home.

`default` and an override keep every setup that works today. They get no new
owner, mode, or link check, and their directory, `auth.json`, and
`models_cache.json` may be symlinks. The resolver resolves a file's links once,
opens the target's directory, and opens the final file with `O_NOFOLLOW`. An
override file may have another name, which its lock and temporary files then
use. Its home is the directory in the variable, before links of the file are
resolved, and `models_cache.json` is read there. An absent directory, file, or
link target is a missing login, and nothing is created. Without the directory
there is no handle.

### Failures

A [selection failure](#selection) answers HTTP 500 `api_error` with
`The selected ChatGPT account is not usable. Run duolane codex accounts list.`
Only the log has the cause. The request never moves to another source, and the
500 also replaces an earlier failure of `api-key`. A missing login
[moves on](openai-api-key.md#moving-to-the-next-source) as today.

If `auth.json` of a named home fails its check or cannot be parsed, at bind time
or on a later read, duolane tries the shared account lock without waiting. If a
command holds it exclusively, the error is transient and the request retries
within its recovery budget. If the lock is free or the retries end, the error is
a selection failure.

Login errors sent to the client name the account's login command. The monitor
records `ChatGPT login unavailable`, because HTTP `/monitor` must not show
account names.

### Account changes

| Change while requests run | New requests                     | Running requests                                        |
| ------------------------- | -------------------------------- | ------------------------------------------------------- |
| `use` another account     | Use the new home                 | Finish on their home and may refresh it                 |
| `login` again, same home  | HTTP 500 until it is registered  | Keep their token; a later read sees the new login       |
| `remove`                  | Use `default` if it was selected | Keep their token; a refresh reports a missing login     |
| `remove`, then `login`    | Bind to the new identity         | Stay on the deleted directory and never see the new one |

A request keeps the [account ID and user](#account-and-user) of the login it was
translated for. Every later credential read compares both, on every route,
including the 401 refresh of search, images, and transcription, which compare
nothing today. An unknown user never matches. On a mismatch the
[credential rules](security.md#credentials) apply on the pinned home: one new
translation where the route supports it, then HTTP 409. If either login has no
account ID, the request does not switch logins and ends with HTTP 409. Tokens
from the request's own refresh are the same login and need no comparison.

[Codex continuation](continuation.md) owns which account may reuse continuation
and compaction state. Named homes add the home identity to `PoolKey` and
`ContinuationState`. The skip marks of `CodexSources` stay one per source and
clear when the credential changes.

## Refresh

Slice 6b. The [credential rules](security.md#credentials) stay. For a named
home:

1. Take the home's async mutex.
2. In one blocking step, take the shared account lock and
   `auth.json.duolane.lock`, read `auth.json` again, and release the account
   lock. Stop if the token was already replaced.
3. Exchange the refresh token. `auth.json.duolane.lock` stays held, so no other
   process spends the same token. The account lock is never held across an
   `.await`.
4. In one blocking step, poll for the shared account lock while `home_fd` still
   has `.duolane-ready` and `auth.json`. Under the lock check both again, read
   `auth.json`, and save the new tokens if it still holds the spent one. One
   hold covers all three save attempts.
5. Release `auth.json.duolane.lock` and the mutex.

If step 1 or 2 cannot take a lock in time, an unexpired token stays in use
unless Codex rejected it; otherwise the failure is transient. Step 4 may wait
longer than `codex logout` runs, so a `remove` whose logout fails does not leave
a spent token in a kept home. If the marker or `auth.json` disappears, a `login`
or `remove` has ended that login, and the refresh stops at once and reports a
missing login.

duolane never creates the home for a save. `default` and overrides skip the
account lock and the marker. Only a request refreshes, and only its own home.

## Model catalog

Slice 6c. The [catalog rules](codex.md#model-catalog) stay, with one cache slot
per home identity, read through `home_fd` at most once per second. A missing
file means the built-in models only, never another home's catalog. A request
takes one snapshot when it binds and uses it for every catalog decision.
Selecting a different home clears the four ChatGPT entries of the pin fallback
log.

On a selection failure, `GET /v1/models` leaves out the subscription's models,
also when `api-key` is not in `authOrder`, and still lists Claude models.
`duolane models` prints the failure and exits 1. `duolane claude` and
`duolane intercept setup` warn, add no Codex models, and continue.

## Monitor

Slice 6d. [Monitor accounts](monitor-accounts.md) will own the views. The
monitor selects through the steps of [use](#use), and under `.selector.lock`
also requires an unchanged `.selected` and the expected identity. It refuses
under an override. It runs `login` and `remove --yes` with `--expect` or
`--expect-absent` as [terminal handoffs](monitor-accounts.md#account-actions).
It opens unselected homes only to read, without a lock.

## Unverified behavior

No signed-in check has run yet. The source of codex-cli 0.177.4 answers yes to
every question
([login file](https://github.com/openai/codex/blob/rust-v0.177.4/codex-rs/login/src/auth/storage.rs),
[logout](https://github.com/openai/codex/blob/rust-v0.177.4/codex-rs/login/src/auth/revoke.rs),
[catalog](https://github.com/openai/codex/blob/rust-v0.177.4/codex-rs/models-manager/src/manager.rs)),
and the design works for both answers:

| Question                                      | If yes                                   | If no                                                                   |
| --------------------------------------------- | ---------------------------------------- | ----------------------------------------------------------------------- |
| Does `codex debug models` write the catalog?  | The account has its catalog after login  | Login succeeds and says the account uses the built-in models            |
| Does Codex CLI create `auth.json` as `0600`?  | Step 6 of login passes                   | Umask `077` removes the extra bits; if Codex CLI adds them, login fails |
| Does Codex CLI replace `auth.json` by rename? | A read sees the old or the new login     | A partial read during a command is [transient](#failures)               |
| Does `codex logout` revoke tokens at OpenAI?  | Running requests on that login get a 401 | They continue until the token expires; only the local copy is deleted   |

`remove` never says that tokens were revoked, because `codex logout` also
succeeds when that fails. Also unverified: whether the ID token has the `email`
claim, and whether members of one workspace share an account ID.

## Testing

Hermetic tests use a fake `codex` on `PATH`, toy tokens, and a temporary config
directory and `HOME`. They unset both override variables unless they test the
override, and no test output contains a token. The
[plan](../plans/account-switcher.md) lists the cases of slice 6a.
