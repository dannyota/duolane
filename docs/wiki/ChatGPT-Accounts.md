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
`ChatGPT accounts` table, press `a`, type a name, and press `Enter` twice. The
sign-in takes over the terminal; then press `Enter` to return to the monitor.

A name is 1 to 32 characters of `a-z`, `0-9`, `-`, or `_`, starting with a
letter or digit. The Codex CLI must be installed.

If the browser is already signed in to your first account, open the sign-in link
in a private window. Otherwise both names hold the same account, and duolane
warns you.

Adding an account does not switch to it; see [Switch](#switch).

## See which account has room

Open Usage with `u`. Each row shows how much of its five hour (`5H`) and weekly
(`WEEK`) limits is used; press `%` to show what is left. `●` marks the account
in use, and `★` the suggested one. A white `┃` in a bar marks how much of the
window has passed, `!` means 80% or more is used, and `▲` that a weekly window
is used faster than it passes.

The shell command `duolane codex accounts list` shows accounts and login states,
not limits.

## Switch

- In the monitor, press `n`, press `Tab` if the focus is in the Claude section,
  pick an account, and press `Enter`. Or press `Enter` on its row in Usage and
  confirm.
- In the shell:

```sh
duolane codex accounts use work
```

Requests already running finish on the old account; the next request to ChatGPT
uses the new one. `duolane codex accounts remove work` signs `work` out and
deletes it.

If `CODEX_HOME` or `DUOLANE_CODEX_AUTH_FILE` is set for `duolane serve`,
switching has no effect: unset it and restart `duolane serve`.

## What `STATUS` means

The `STATUS` column, or `5H` for an account never read, tells the next step:

| State                              | Next step                                                      |
| ---------------------------------- | -------------------------------------------------------------- |
| `near limit`, `limited`            | Press `n` and pick an account with room, or wait for the reset |
| `signed in (idle)`                 | None; its login refreshes when a request uses it               |
| `not signed in`, `expired`         | Press `l` on the row; for `default`, run `codex login`         |
| `login rejected`                   | The same as `not signed in`                                    |
| `file error`                       | Run `duolane codex accounts list` for the path and the fix     |
| `unknown`, `not checked`, or stale | Press `r`                                                      |
