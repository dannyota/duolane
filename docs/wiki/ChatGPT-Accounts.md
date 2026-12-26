# ChatGPT Accounts

duolane can keep several ChatGPT logins and change which one Codex requests use,
without restarting the proxy or Claude Code. This works on macOS and Linux.
`default` is the Codex CLI's own login in `~/.codex`; you name every other one.

## Add a second account

From the shell:

```sh
duolane codex accounts login work
```

From the monitor of `duolane serve`: press `u` for Usage, move down to the
`ChatGPT accounts` table, press `a`, type a name, press `Enter`, and press
`Enter` again on the confirmation. The sign-in takes over the terminal; then
press `Enter` to return to the monitor.

A name is 1 to 32 characters of `a-z`, `0-9`, `-`, or `_`, starting with a
letter or digit. The Codex CLI must be installed.

The browser signs in whichever ChatGPT account is already open. If both names
end up on the same account, duolane warns you: sign out of chatgpt.com or open
the sign-in link in a private window, then sign in to that same name again (`l`
on its row, or `duolane codex accounts login work`).

Adding an account does not switch to it; see [Switch](#switch).

## See which account has room

The monitor header shows `● Claude <name>` and `● ChatGPT <name>` with each
account's fullest window, when there is room. Open Usage with `u` for every
account: each row shows how much of its five hour (`5H`) and weekly (`WEEK`)
limits is used, and `%` switches between used and left. `●` marks the selected
account, and `★` the suggested one. A white `┃` in a bar marks how much of the
window has passed, `!` means 80% or more is used, and `▲` that a weekly window
is used faster than it passes.

The shell command `duolane codex accounts list` shows accounts and login states,
not limits.

## Switch

- In the monitor, press `n` and, if the focus is in the Claude section, `Tab`;
  or click `● ChatGPT <name>` in the header. Pick an account with `n` or the
  arrows and press `Enter`. You can also press `Enter` on its row in Usage and
  confirm.
- In the shell:

```sh
duolane codex accounts use work
```

Requests already running finish on the old account; the next request to ChatGPT
uses the new one. Press `d` on a named row in Usage, or run
`duolane codex accounts remove work`, to sign `work` out and delete it.
`default` in `~/.codex` cannot be removed.

If `CODEX_HOME` or `DUOLANE_CODEX_AUTH_FILE` is set for `duolane serve`,
switching has no effect: unset it and restart `duolane serve`.

## What `STATUS` means

The `STATUS` column, or `5H` for an account never read, tells the next step. To
sign in again, press `l` on the row or run
`duolane codex accounts login <name>`; for `default`, run `codex login`.

| State                              | Next step                                                      |
| ---------------------------------- | -------------------------------------------------------------- |
| `near limit`, `limited`            | Press `n` and pick an account with room, or wait for the reset |
| `signed in (idle)`                 | Use it to see its usage; its login refreshes on a request      |
| `not signed in`, `expired`         | Sign in again                                                  |
| `login rejected`                   | Sign in again                                                  |
| `file error`                       | Run `duolane codex accounts list` for the path and the fix     |
| `unknown`, `not checked`, or stale | Press `r`                                                      |
