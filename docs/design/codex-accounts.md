# Codex accounts

`duolane codex accounts` keeps several ChatGPT logins in separate Codex homes
and saves which one the Codex route uses.
[ADR 0008](../adr/0008-codex-accounts.md) records the decision and its reasons.
This design owns the store, the locks, the commands, and request binding. Slices
6a (store, commands), 6b (request binding, refresh), and 6c (model catalog) are
implemented. Slice 6d (monitor) lacks its switcher and chips.

## Store

Slice 6a. macOS and Linux only. Elsewhere every accounts command fails with
`ChatGPT accounts are unavailable on this platform`, and the proxy is unchanged.

| Path under `<duolane config>/codex-accounts/` | Mode   | Content                                              |
| --------------------------------------------- | ------ | ---------------------------------------------------- |
| `.` (the store)                               | `0700` | Created by the first `login`                         |
| `.selected`                                   | `0600` | `<name>` and a newline, at most 64 bytes             |
| `.selector.lock`, `.account-<name>.lock`      | `0600` | Empty, never deleted                                 |
| `<name>/`                                     | `0700` | One Codex home                                       |
| `<name>/.duolane-ready`                       | `0600` | `ready` and a newline; its presence registers a home |
| `<name>/config.toml`                          | `0600` | `cli_auth_credentials_store = "file"` and a newline  |
| `<name>/auth.json`                            | `0600` | Written by Codex CLI and by a duolane refresh        |
| `<name>/auth.json.duolane.lock`               | `0600` | Empty; the home's file lock, created by `login` only |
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
- **Command identity** of a home is its device, inode, and birth time, as in
  [profile identity](claude-accounts.md#profile-identity). `--expect` takes it.

### Account and user

The account ID is `tokens.account_id`, else a ChatGPT account claim of the ID
token, then the access token. A refresh changes this known account ID only to
such a claim. Without one, each read takes the first organization ID, in the
same token order; it is never saved and never makes a refreshed login another
account. With neither, there is no account ID or account header. The user is the
email and the `sub` claim, each from the ID token, then the access token. The
email is `email`, then `email` in `https://api.openai.com/profile`. Users are
equal when their emails match without case, or, if either login has no email,
when their `sub` values match exactly. Comparisons use the unfiltered values.

A saved `tokens.account_id` that a saved token lists as an organization and
neither claims is from an earlier version; the next refresh replaces it with a
ChatGPT account claim, else the `null` that Codex CLI wrote. Codex CLI 0.177.4
sets the field only from the `chatgpt_account_id` claim, at login and workspace
switch. Without it, Codex CLI sends no account header and its automatic refresh
fails. It ignores unknown top-level fields but drops them on rewrite
([login](https://github.com/openai/codex/blob/rust-v0.177.4/codex-rs/login/src/server.rs),
[workspace switch](https://github.com/openai/codex/blob/rust-v0.177.4/codex-rs/login/src/auth/manager/workspace_switching.rs),
[header and refresh](https://github.com/openai/codex/blob/rust-v0.177.4/codex-rs/login/src/auth/manager.rs),
[login file](https://github.com/openai/codex/blob/rust-v0.177.4/codex-rs/login/src/auth/storage.rs)).

## Locks

All locks but the mutex are `flock` locks. The file lock is the home's
`auth.json.duolane.lock`. Slice 6a adds the command locks, 6b the request locks.

| Taken by                                          | Lock                              | Mode      | Wait       |
| ------------------------------------------------- | --------------------------------- | --------- | ---------- |
| `login`, `remove`, first                          | `.account-<name>.lock`            | Exclusive | 10 seconds |
| `login`, `remove`, second                         | The file lock                     | Exclusive | 40 seconds |
| `use`, `list`, for each named home                | `.account-<name>.lock`            | Shared    | None       |
| `use`, `remove`, last, to change `.selected`      | `.selector.lock`                  | Exclusive | 10 seconds |
| Refresh, first                                    | The home's in-process async mutex | Exclusive | 15 seconds |
| Refresh, second                                   | The file lock                     | Exclusive | 10 seconds |
| A request, after a [failed later read](#failures) | `.account-<name>.lock`            | Shared    | None       |

`login` and `remove` hold both locks from before their first change until they
end, so no token exchange overlaps a sign-out. Their 40 seconds outlast an
exchange, which has 30. `default` has no account lock, because no command
changes that login. Other reads for a request take no lock. A busy lock fails a
command with
`account <name> is in use by another duolane process; retry when it finishes`,
or `the account selection is being changed; retry` for the selector.

This order cannot deadlock. Commands wait in the order account, file, selector.
A refresh waits for the mutex, then the file lock, and for no lock after that.
Codex CLI takes no duolane lock. `login` can hold the file lock for as long as a
person signs in, so a refresh stops at its own limit.

## Selection

Slice 6a for the commands, 6b for the proxy. The first match wins:

1. `DUOLANE_CODEX_AUTH_FILE`, when not empty: that file.
2. `CODEX_HOME`, when not empty: `auth.json` in that directory.
3. `.selected`: the named home, or `default`.
4. No store or no `.selected`: `default`, which is `~/.codex`. Without a
   non-empty `HOME`, `default` has no login.

Rules 1 and 2 are the override. Under one, a broken `.selected` cannot fail a
request. Otherwise these states are a selection failure:

| State                                                                                                          | Text the commands print                                                               |
| -------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------- |
| `.selected` holds no valid name or no newline                                                                  | `the saved Codex account selection is invalid; run duolane codex accounts use <name>` |
| The home is missing or has no `.duolane-ready`                                                                 | `Codex account <name> is not signed in; run duolane codex accounts login <name>`      |
| The store, `.selected`, the home, its `auth.json`, or its file lock fails a check, or the file lock is missing | The error, which names the path and any `chmod` fix                                   |

For a request, a registered home without `auth.json` is a missing login. `use`
replaces `.selected` atomically. It does not parse the old content, so it
repairs an invalid name, but it refuses an old file that is not a private file.

## Commands

Slice 6a. `login`, `use`, and `remove` require a name; there is no menu. Success
exits 0, a usage error exits 2, and any other failure exits 1 with its message
on standard error. Under an override, `login` and `use` continue after
`warning: <variable> is set, so duolane ignores the selected account` on
standard error, and `list` prints that sentence after its rows.

`login` and `remove` require standard input and standard error to be terminals,
and otherwise fail before they lock or change anything, so a process without one
cannot sign an account out. Ctrl-C or a signal stops the command and its child
until [`remove` step 6](#remove) holds its lock; running it again recovers,
after a stopped `codex login` once any surviving process has exited.

### Running Codex CLI

- Find `codex` on `PATH` before changing anything, and run that absolute path.
  If it is missing, fail with
  `cannot find codex; install Codex CLI or put it on PATH`.
- Check that every direct entry of the home is a regular file or a directory,
  belongs to the user, and, if a file, has one link. Otherwise refuse and name
  the path. This keeps a stray login link from signing out another account; it
  is no defense against the user's own processes, an
  [accepted risk](security.md#trust-boundaries). Codex CLI keeps
  [its own symlinks](https://github.com/openai/codex/blob/rust-v0.177.4/codex-rs/arg0/src/lib.rs)
  under `tmp/`, so the check does not descend.
- Then replace `config.toml`. Do both immediately before each run.
- Remove every variable whose name starts with `CODEX_`, `OPENAI_`, or
  `DUOLANE_`, except `CODEX_CA_CERTIFICATE`, then set `CODEX_HOME` to the home.
  This drops variables that select another login or state directory.
- Use the home as the working directory and umask `077`.
- Let the child inherit the account and file locks, so they outlive a killed
  duolane until the child and its descendants exit. duolane unlocks explicitly,
  so a browser that inherited a handle keeps no lock. Only when it stops
  `codex login`, or a signal ends that run, it just closes its handles, and the
  account stays busy while a surviving descendant runs.
- `codex login` uses the terminal, untimed; a signal sends it SIGTERM, then
  SIGKILL after 5 seconds. `codex debug models` and `codex logout`, with no I/O,
  are [group-killed](antigravity.md#sessions-and-tasks) at 30 seconds.

### Login

`duolane codex accounts login <name> [--expect <identity> | --expect-absent]`

`login default` fails with
`the default login belongs to Codex CLI; run codex login`. The
[monitor](#monitor) uses the two hidden options.

1. Check the terminal and name, print any override warning, and find `codex`.
2. Open or create the config directory and the store. Take the account lock.
3. Open the home if it exists. `--expect` must equal its identity, which must
   include a birth time, and `--expect-absent` refuses a home with
   `.duolane-ready`. A refusal fails with
   `account changed or identity unknown; reload and retry`. Create a missing
   home and a missing file lock, take the file lock, and run the
   [entry check](#running-codex-cli) on every entry.
4. Delete `.duolane-ready`. If `auth.json` exists, run `codex logout`, as
   `codex login` itself does first, and ignore its result. Running requests on
   that login may then get HTTP 401. Delete `models_cache.json`, `auth.json`,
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
   or without an unknown email. Warn if another row is the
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
only the checks of [request binding](#request-binding), among them a regular
`auth.json` of at most 256 KiB. `LOGIN` is the first match:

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
2. For a named account, take the shared lock. A [selection failure](#selection)
   fails with its text; a home that is missing, unregistered, without a login,
   or expired fails with the `is not signed in` text. Without a store,
   `use default` succeeds and creates nothing.
3. Take `.selector.lock`, replace `.selected`, and only then release all locks.
4. Print `Codex requests now use <name>.`

### Remove

`duolane codex accounts remove <name> [--yes] [--expect <identity>]`

1. Check the terminal, also with `--yes`. Refuse `default` with
   `the default login cannot be removed`, and an absent home with
   `unknown Codex account <name>`. Accept a home without `.duolane-ready`.
2. Open the home without following a symlink, whatever its mode, and compare
   `--expect`. Walk it read-only and refuse, changing nothing, a home with an
   allowing ACL, or a home or directory in it that cannot be read, belongs to
   another user, or lies deeper than 128 levels.
3. Without `--yes`, ask for the answer `yes`. Any other answer prints
   `Kept <name>.` and exits 0. The prompt holds no lock.
4. Take the account lock, then the file lock. Skip a missing or unsafe file
   lock, because no refresh can take it either. Refuse if the path no longer
   names the directory opened in step 2, and repeat the walk. Refuse if
   `.selected` exists and is not a private file; an invalid name there is fine.
5. If `auth.json` exists, run `codex logout`; a failure or timeout stops with
   `Codex logout failed; account kept`. If the home, `auth.json`, or another
   entry fails its check, skip the run and print
   `skipped codex logout because <path> is unsafe`. Such a removal exits 3 with
   `--expect`, which only the monitor passes. Only a run needs `codex`.
6. Take `.selector.lock`. From then on ignore signals, so no home stays half
   deleted. Write `default` if `.selected` names this account, and unlock.
7. Set the home to `0700` if needed. Delete `.duolane-ready`, then the rest of
   the home without following links.
8. Unlock and print `Removed <name>.`, and say so if `default` is now selected.

### Auth status and startup

`duolane codex auth status` describes the login that [selection](#selection)
chooses and never refreshes it. When `.selected` names a home, a first line
reads `ChatGPT account: <name>`, plus `(ignored: <variable> is set)` under an
override; a broken `.selected` under an override adds no line and no error. A
missing login names `duolane codex accounts login <name>` for a named account
and `codex login` otherwise. A selection failure prints its text once in place
of the login lines, keeps the API key lines, and exits 1.
`duolane codex auth login`, `device`, and `logout` still only point to Codex CLI
for the default login or the override, and print the path of that login.
`duolane serve` warns about a selection failure and starts.

## Request binding

Slice 6b. One resolver serves every Codex route, once: before routing if a
catalog may know the model, else at first `chatgpt` use, and only that use
reports a failure. The request keeps its handle through retries and streams:

- the account name, for messages only, and the request identity of the home: its
  canonical path, device, inode, and birth time if known;
- `home_fd`, the open home, and the directory handle and name of `auth.json`;
- the state shared by all requests on that identity: the refresh mutex and the
  exchange record. A process-wide map holds it. Resolving a home drops deleted
  homes and keeps only the 4 most recently used that no request holds.

`count_tokens` resolves `.selected` only when `chatgpt` is first in `authOrder`.
Named homes get every [store](#store) check. If one fails and `.selected` has
changed since it was read, as during `remove`, the resolver starts over once.

`default` and an override keep every setup that works today. They get no new
owner, mode, or link check, and their directory, `auth.json`, and
`models_cache.json` may be symlinks. `auth.json` must be a regular file of at
most 256 KiB. The resolver resolves a file's links once, opens the target's
directory, and opens the final file with `O_NOFOLLOW`. An override file may have
another name, which its lock and temporary files then use. Its home is the
directory in the variable, before links of the file are resolved, and
`models_cache.json` is read there. An absent directory, file, or link target is
a missing login, and nothing is created.

### Failures

A [selection failure](#selection) answers HTTP 500 `api_error` with
`The selected ChatGPT account is not usable. Run duolane codex accounts list.`
Only the log has the cause. The request never moves to another source, and the
500 also replaces an earlier failure of `api-key`. A missing login
[moves on](openai-api-key.md#moving-to-the-next-source). If `auth.json` of a
named home is unsafe or cannot be parsed on a later read, duolane tries the
shared account lock without waiting. If a command holds it exclusively, the
request retries in its recovery budget. If the lock is free or the budget ends,
the selection failure is final. Login errors name the account's login command.
For a named account the monitor records only `ChatGPT login unavailable`,
because HTTP `/monitor` must not show account names.

### Account changes

| Change while requests run | New requests                     | Running requests                                                        |
| ------------------------- | -------------------------------- | ----------------------------------------------------------------------- |
| `use` another account     | Use the new home                 | Finish on their home and may refresh it                                 |
| `login` again, same home  | HTTP 500 until it is registered  | Keep their token until it is revoked, then fail or read the new login   |
| `remove`                  | Use `default` if it was selected | Keep their token until it is revoked, then end with a selection failure |
| `remove`, then `login`    | Bind to the new identity         | Stay on the deleted directory and never see the new one                 |

A request keeps the credential ID, [account ID, and user](#account-and-user) of
the login it was translated for. A later read, on every route and including the
401 refresh of search, images, and transcription, is the same login when its
credential ID is the bound one or descends from it through exchanges in this
process that changed no known account ID. Any other credential changed outside
the process, also when a refresh read it from disk instead of exchanging, and is
the same login only if both account IDs and both users exist and are equal. For
another login the [credential rules](security.md#credentials) apply on the
pinned home: one new translation where the route supports it, then HTTP 409. If
either login has no account ID, the request ends with HTTP 409 at once.

[Codex continuation](continuation.md) owns which account and home may reuse
continuation and compaction state. `PoolKey` and `ContinuationState` hold the
request identity of every home. `CodexSources` keeps one skip mark per source.

## Refresh

Slice 6b. [Credential rules](security.md#credentials) stay. For a named home:

1. Take the home's async mutex, then its existing file lock, and hold both to
   the end. While the lock is busy, stop waiting once `.duolane-ready` is gone.
2. Through `home_fd`, check `.duolane-ready` and read `auth.json`. If the token
   was already replaced, use the one in the file.
3. Exchange the refresh token. If the file no longer holds the spent one, use
   its login. Refuse tokens for another known account ID; the login is then a
   [rejected credential](openai-api-key.md#moving-to-the-next-source). Otherwise
   save the new tokens as today, with a non-empty new ID token.

If step 1 cannot take a lock in time, or the marker, `auth.json`, or the file
lock is gone or unsafe, the token in memory stays in use while it is unexpired
and Codex has not rejected it. Otherwise a timeout is transient, and a gone or
unsafe file is a [selection failure](#failures), so a sign-in or `remove` never
moves a running request to another source. A refresh creates no file lock here.

`default` and overrides skip the marker and create their lock file as today.
Only a request, or live usage of the login in use, refreshes, and only its home.

## Model catalog

Slice 6c. The [catalog rules](codex.md#model-catalog) stay, with one cache slot
in each identity's shared state, read through `home_fd` at most once per second.
The `default` or override home is read also when its login is missing or
unreadable. Without a file only the built-in models apply, never another home's.
A request takes one snapshot when it binds, for every catalog decision.
Selecting another home clears the four ChatGPT entries of the pin fallback log.

On a selection failure, `GET /v1/models` leaves out the subscription's models,
also when `api-key` is not in `authOrder`, and still lists Claude models.
`duolane models` prints the failure and exits 1. `duolane claude` and
`duolane intercept setup` warn, add no Codex models, and continue.

## Monitor

Slice 6d. [Monitor Codex accounts](monitor-codex-accounts.md) owns the views and
live usage. The monitor selects through the steps of [use](#use), and under
`.selector.lock` also requires an unchanged `.selected`, home identity, account
ID, and user. It refuses under an override. It runs `login` and `remove --yes`
with `--expect` or `--expect-absent` as terminal handoffs. It opens unselected
homes only to read, without a lock.

## Unverified behavior

No signed-in check has run. Both answers work; codex-cli 0.177.4 says yes to all
([login file](https://github.com/openai/codex/blob/rust-v0.177.4/codex-rs/login/src/auth/storage.rs),
[logout](https://github.com/openai/codex/blob/rust-v0.177.4/codex-rs/login/src/auth/revoke.rs),
[catalog](https://github.com/openai/codex/blob/rust-v0.177.4/codex-rs/models-manager/src/manager.rs)):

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

Tests use a fake `codex` on `PATH`, toy tokens, and a temporary config directory
and `HOME`, unset any override variable they do not test, and print no token.
