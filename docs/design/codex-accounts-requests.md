# Codex account requests

How a Codex request binds to a [ChatGPT account](codex-accounts.md), refreshes
its login, and reads its model catalog.
[ADR 0008](../adr/0008-codex-accounts.md) records the decision and its reasons.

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
Named homes get every [store](codex-accounts.md#store) check. If one fails and
`.selected` has changed since it was read, as during `remove`, the resolver
starts over once.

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

A [selection failure](codex-accounts.md#selection) answers HTTP 500 `api_error`
with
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

A request keeps the credential ID,
[account ID, and user](codex-accounts.md#account-and-user) of the login it was
translated for. A later read, on every route and including the 401 refresh of
search, images, and transcription, is the same login when its credential ID is
the bound one or descends from it through exchanges in this process that changed
no known account ID. Any other credential changed outside the process, also when
a refresh read it from disk instead of exchanging, and is the same login only if
both account IDs and both users exist and are equal. For another login the
[credential rules](security.md#credentials) apply on the pinned home: one new
translation where the route supports it, then HTTP 409. If either login has no
account ID, the request ends with HTTP 409 at once.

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
